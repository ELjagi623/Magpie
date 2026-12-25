//! 目标项目文件夹：路径预览、同名检查与创建。
//!
//! 只建项目文件夹这一层：**存储根目录不存在时绝不创建**（R9.9、R9.10）。否则备份盘没
//! 接好或盘符换给了别的盘时，会在别的盘上造出一条同样的路径并写进去。

use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::naming::folder_name;
use crate::{CoreError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPlan {
    pub folder_name: String,
    pub path: PathBuf,
    /// 同名文件夹是否已存在（界面据此询问「追加」还是「换个名字」）。
    pub exists: bool,
}

/// 计算目标路径（用于预览），不创建任何东西。
pub fn plan_target(root: &Path, date: NaiveDate, project: &str) -> Result<TargetPlan> {
    let name = folder_name(date, project)?;
    let path = root.join(&name);
    if path.exists() && !path.is_dir() {
        return Err(CoreError::InvalidName(crate::t!(
            "target.error.file_in_the_way",
            path = path.display()
        )));
    }
    Ok(TargetPlan {
        exists: path.is_dir(),
        folder_name: name,
        path,
    })
}

/// 创建目标文件夹（只建这一层，上级必须已经存在）。已存在且未选择追加时拒绝
/// （默认不碰已有文件夹）。
pub fn create_target(plan: &TargetPlan, append: bool) -> Result<()> {
    if plan.path.is_dir() {
        if !append {
            return Err(CoreError::TargetExists(plan.path.clone()));
        }
        tracing::info!(
            "{}",
            crate::t!("target.log.append", path = plan.path.display())
        );
        return Ok(());
    }
    let root = plan.path.parent().unwrap_or(&plan.path);
    let missing =
        || CoreError::RootMissing(crate::t!("target.root_missing", path = root.display()));
    if !root.is_dir() {
        return Err(missing());
    }
    std::fs::create_dir(&plan.path).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            CoreError::DestinationNotWritable(plan.path.clone())
        }
        std::io::ErrorKind::NotFound => missing(),
        _ => CoreError::io(&plan.path, e),
    })?;
    tracing::info!(
        "{}",
        crate::t!("target.log.created", path = plan.path.display())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_folder_requires_append() {
        let root = tempfile::tempdir().unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let plan = plan_target(root.path(), date, "Dt.Walk").unwrap();
        assert_eq!(plan.path, root.path().join("2026.10.1 - Dt.Walk"));
        assert!(!plan.exists);
        create_target(&plan, false).unwrap();

        let plan = plan_target(root.path(), date, "Dt.Walk").unwrap();
        assert!(plan.exists);
        std::fs::write(plan.path.join("keep.txt"), "x").unwrap();
        assert!(matches!(
            create_target(&plan, false),
            Err(CoreError::TargetExists(_))
        ));
        create_target(&plan, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(plan.path.join("keep.txt")).unwrap(),
            "x"
        );
    }

    #[test]
    fn a_missing_storage_root_is_never_created() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("gone").join("Photos");
        let date = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let plan = plan_target(&root, date, "A").unwrap();
        let err = create_target(&plan, false).unwrap_err();
        assert_eq!(err.code(), "target.root_missing");
        assert!(!dir.path().join("gone").exists());
    }

    #[test]
    fn file_with_same_name_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        std::fs::write(root.path().join("2026.10.1 - A"), "x").unwrap();
        assert!(plan_target(root.path(), date, "A").is_err());
    }
}
