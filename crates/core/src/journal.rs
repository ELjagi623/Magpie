//! 续传日志：数据目录 `journals\<键>.jsonl`，每行一条记录，只追加。
//!
//! 键由目标项目文件夹和卡指纹算出（见 [`journal_path`]），所以「同一张卡拷到同一个项目」
//! 才会续传；项目文件夹里不放任何软件文件。旧版本留在项目文件夹里的 `.cardcopy\` 不读不改。
//!
//! 每个文件拷贝完成（已刷盘并重命名为正式文件名）后追加一条 `copied`，校验后追加
//! `verified` 或 `invalid`。中断后再次拷贝同一张卡时，据此跳过已完成的文件。
//! 进程被杀时最后一行可能只写了一半，读取时忽略无法解析的行即可：
//! 那个文件会因为找不到记录而走「目标已存在 → 比对哈希」的路径，结果同样正确。
//!
//! # 哪些文件是「这次任务」写的
//!
//! 取消拷贝要删掉这次任务写进电脑的文件，只能靠这里的记录认（见 [`crate::discard`]）：
//! - `copied` 带 `written`：文件是本软件新建的，记着写完那一刻的样子。「内容相同跳过」的
//!   不带（那是原来就有的文件）。旧版本写的日志也没有，一律不认。
//! - `dir`：为这个任务新建的文件夹。`run`：任务的一次运行（中断后续传会有好几次）。
//! - `finished`：任务做完了（或已经取消并清理完）。它之前的文件和文件夹从此归用户，再也
//!   不会因为取消而被删。
//! - `discarded`：取消时要删的文件，删之前写。
//!
//! 日志在项目文件夹之外，项目文件夹删掉重建后日志仍然在，所以只凭日志不能认定目标文件
//! 没变过：「此前已校验、这次不重读」还要求目标文件的修改时间与校验时记录的一致。

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::fs_util::comparable_path;
use crate::{CoreError, Result};

const DIR_NAME: &str = "journals";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum JournalRecord {
    Copied {
        src: String,
        dest: String,
        size: u64,
        mtime_ns: u64,
        alg: String,
        hash: String,
        /// 目标文件名用的后缀序号（0 表示没加）。续传时同一套文件的其余成员沿用它。
        #[serde(default)]
        suffix: u32,
        /// 文件是本软件新建的：写完并转正后的样子。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        written: Option<WrittenAs>,
    },
    Verified {
        src: String,
        dest: String,
        hash: String,
        /// 校验通过时目标文件的修改时间。
        #[serde(default)]
        dest_mtime_ns: Option<u64>,
    },
    Invalid {
        src: String,
        dest: String,
        reason: String,
    },
    /// 任务的一次运行开始了。
    Run { session: String },
    /// 为这个任务新建的文件夹（相对项目文件夹；项目文件夹自己是空串）。
    Dir { rel: String },
    /// 取消：这个文件要删掉，不再算拷过。
    Discarded { src: String, dest: String },
    /// 任务结束，前面的文件和文件夹从此不属于任何任务。
    Finished { session: String },
}

/// 本软件写完一个文件那一刻它的样子。取消时对不上就说明后来有人动过，不能删。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrittenAs {
    pub mtime_ns: u64,
    /// 文件系统记录的元数据最后变化时间；取不到为 0。
    pub change_time: i64,
    /// `卷序列号:文件索引`。
    pub file_id: String,
}

/// 某个源文件在日志中的最新状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryState {
    pub dest: String,
    pub size: u64,
    pub mtime_ns: u64,
    pub alg: String,
    pub hash: String,
    pub suffix: u32,
    pub verified: bool,
    pub dest_mtime_ns: Option<u64>,
    /// 校验失败过：目标文件是坏的，需要隔离后重拷。
    pub invalid: bool,
    /// 还没做完的这个任务自己写的文件。
    pub written: Option<WrittenAs>,
}

#[derive(Debug, Default)]
pub struct JournalState {
    pub by_src: HashMap<String, EntryState>,
    /// 还没做完的这个任务新建的文件夹。
    pub dirs: BTreeSet<String>,
    /// 还没做完的这个任务的各次运行。
    pub sessions: Vec<String>,
    /// 无法解析而被忽略的行数。
    pub ignored_lines: usize,
}

impl JournalState {
    fn apply(&mut self, rec: JournalRecord) {
        match rec {
            JournalRecord::Copied {
                src,
                dest,
                size,
                mtime_ns,
                alg,
                hash,
                suffix,
                written,
            } => {
                self.by_src.insert(
                    src,
                    EntryState {
                        dest,
                        size,
                        mtime_ns,
                        alg,
                        hash,
                        suffix,
                        verified: false,
                        dest_mtime_ns: None,
                        invalid: false,
                        written,
                    },
                );
            }
            JournalRecord::Verified {
                src,
                dest,
                hash,
                dest_mtime_ns,
            } => {
                if let Some(e) = self.by_src.get_mut(&src)
                    && e.dest == dest
                    && e.hash == hash
                {
                    e.verified = true;
                    e.dest_mtime_ns = dest_mtime_ns;
                    e.invalid = false;
                }
            }
            JournalRecord::Invalid { src, dest, .. } => {
                if let Some(e) = self.by_src.get_mut(&src)
                    && e.dest == dest
                {
                    e.invalid = true;
                    e.verified = false;
                }
            }
            JournalRecord::Run { session } => self.sessions.push(session),
            JournalRecord::Dir { rel } => {
                self.dirs.insert(rel);
            }
            JournalRecord::Discarded { src, dest } => {
                if self.by_src.get(&src).is_some_and(|e| e.dest == dest) {
                    self.by_src.remove(&src);
                }
            }
            JournalRecord::Finished { .. } => {
                for e in self.by_src.values_mut() {
                    e.written = None;
                }
                self.dirs.clear();
                self.sessions.clear();
            }
        }
    }
}

pub struct Journal {
    path: PathBuf,
    file: File,
}

/// 某张卡拷到某个项目文件夹时用的日志文件：
/// `<数据目录>\journals\<BLAKE3(规范化项目路径 + 卡指纹) 前 32 位十六进制>.jsonl`。
pub fn journal_path(data_dir: &Path, project_dir: &Path, card_fingerprint: &str) -> PathBuf {
    let project = comparable_path(project_dir);
    let key = format!("{}\n{card_fingerprint}", project.to_string_lossy());
    let hex = blake3::hash(key.as_bytes()).to_hex();
    data_dir
        .join(DIR_NAME)
        .join(format!("{}.jsonl", &hex[..32]))
}

impl Journal {
    /// 打开（或创建）日志，并读出已有状态。
    pub fn open(path: PathBuf) -> Result<(Journal, JournalState)> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(|e| CoreError::io(&path, e))?;

        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|e| CoreError::io(&path, e))?;
        let mut state = JournalState::default();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<JournalRecord>(line) {
                Ok(rec) => state.apply(rec),
                Err(_) => state.ignored_lines += 1,
            }
        }
        if state.ignored_lines > 0 {
            tracing::warn!(
                "{}",
                crate::t!(
                    "import.log.journal_torn",
                    count = state.ignored_lines,
                    path = path.display(),
                )
            );
        }
        // 上次写到一半的行没有换行符，先补一个，避免新记录接在残行后面。
        if !text.is_empty() && !text.ends_with('\n') {
            file.seek(SeekFrom::End(0))
                .and_then(|_| file.write_all(b"\n"))
                .map_err(|e| CoreError::io(&path, e))?;
        }
        Ok((Journal { path, file }, state))
    }

    pub fn append(&mut self, rec: &JournalRecord) -> Result<()> {
        let mut line = serde_json::to_string(rec).expect("record is serializable");
        line.push('\n');
        self.file
            .write_all(line.as_bytes())
            .map_err(|e| CoreError::io(&self.path, e))
    }

    pub fn sync(&mut self) -> Result<()> {
        self.file
            .sync_all()
            .map_err(|e| CoreError::io(&self.path, e))
    }
}

/// 修改时间转为自 1970 年起的纳秒数（更早的时间记为 0）。
pub fn mtime_ns(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copied(src: &str, hash: &str) -> JournalRecord {
        JournalRecord::Copied {
            src: src.into(),
            dest: src.into(),
            size: 1,
            mtime_ns: 2,
            alg: "blake3".into(),
            hash: hash.into(),
            suffix: 0,
            written: None,
        }
    }

    #[test]
    fn only_the_unfinished_task_owns_what_it_wrote() {
        let written = |src: &str| JournalRecord::Copied {
            src: src.into(),
            dest: src.into(),
            size: 1,
            mtime_ns: 2,
            alg: "blake3".into(),
            hash: "h".into(),
            suffix: 0,
            written: Some(WrittenAs {
                mtime_ns: 2,
                change_time: 3,
                file_id: "1:2".into(),
            }),
        };
        let run = |s: &str| JournalRecord::Run { session: s.into() };
        let mut st = JournalState::default();
        st.apply(run("s1"));
        st.apply(JournalRecord::Dir { rel: "".into() });
        st.apply(written("old"));
        st.apply(JournalRecord::Finished {
            session: "s1".into(),
        });
        st.apply(run("s2"));
        st.apply(JournalRecord::Dir { rel: "100A".into() });
        st.apply(written("mine"));
        st.apply(written("gone"));
        st.apply(copied("same", "h"));
        st.apply(JournalRecord::Discarded {
            src: "gone".into(),
            dest: "gone".into(),
        });
        assert!(st.by_src["old"].written.is_none(), "做完的任务的文件归用户");
        assert!(st.by_src["mine"].written.is_some());
        assert!(st.by_src["same"].written.is_none());
        assert!(!st.by_src.contains_key("gone"));
        assert_eq!(st.sessions, ["s2"]);
        assert_eq!(st.dirs, BTreeSet::from(["100A".to_string()]));
    }

    #[test]
    fn replays_latest_state() {
        let d = tempfile::tempdir().unwrap();
        let project = d.path().join("p");
        let path = journal_path(d.path(), &project, "vol-1");
        {
            let (mut j, st) = Journal::open(path.clone()).unwrap();
            assert!(st.by_src.is_empty());
            j.append(&copied("a", "h1")).unwrap();
            j.append(&copied("b", "h2")).unwrap();
            j.append(&JournalRecord::Verified {
                src: "a".into(),
                dest: "a".into(),
                hash: "h1".into(),
                dest_mtime_ns: Some(7),
            })
            .unwrap();
            j.append(&JournalRecord::Invalid {
                src: "b".into(),
                dest: "b".into(),
                reason: "x".into(),
            })
            .unwrap();
        }
        let (_, st) = Journal::open(path).unwrap();
        assert!(st.by_src["a"].verified);
        assert_eq!(st.by_src["a"].dest_mtime_ns, Some(7));
        assert!(st.by_src["b"].invalid && !st.by_src["b"].verified);
        // 不同卡、不同项目的日志互不影响。
        for other in [
            journal_path(d.path(), &project, "vol-2"),
            journal_path(d.path(), &d.path().join("q"), "vol-1"),
        ] {
            assert!(Journal::open(other).unwrap().1.by_src.is_empty());
        }
    }

    #[test]
    fn path_is_inside_data_dir_and_ignores_case() {
        let d = tempfile::tempdir().unwrap();
        let project = d.path().join("Photos").join("Trip");
        fs::create_dir_all(&project).unwrap();
        let path = journal_path(d.path(), &project, "vol-1");
        assert!(path.starts_with(d.path().join("journals")));
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(name.len(), 32);
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
        let upper = PathBuf::from(project.to_string_lossy().to_uppercase());
        assert_eq!(journal_path(d.path(), &upper, "vol-1"), path);
    }

    #[test]
    fn torn_last_line_is_ignored_and_next_append_is_clean() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("j.jsonl");
        {
            let (mut j, _) = Journal::open(path.clone()).unwrap();
            j.append(&copied("a", "h1")).unwrap();
        }
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(br#"{"t":"copied","src":"b","de"#).unwrap();
        drop(f);

        {
            let (mut j, st) = Journal::open(path.clone()).unwrap();
            assert_eq!(st.ignored_lines, 1);
            assert!(st.by_src.contains_key("a") && !st.by_src.contains_key("b"));
            j.append(&copied("c", "h3")).unwrap();
        }
        let (_, st) = Journal::open(path).unwrap();
        assert!(st.by_src.contains_key("c"), "残行之后追加的记录必须可读");
        assert_eq!(st.ignored_lines, 1);
    }
}
