//! 视频缩略图：先问 Windows 资源管理器的缩略图接口；拿不到而 `PATH` 里有 ffmpeg 时
//! 让它抽一帧。ffmpeg 只是可选回退，没装不算错误。两条路都只读视频文件。

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use cardcopy_platform::Platform;

use super::raster::{self, Rgb};

const FFMPEG_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_FRAME_BYTES: u64 = 32 * 1024 * 1024;

/// 取一帧画面。两条路都失败时返回两边的原因。
pub fn frame(
    path: &Path,
    platform: &dyn Platform,
    edge: u32,
    allow_ffmpeg: bool,
) -> Result<(Rgb, super::Origin), String> {
    let shell = match platform.shell_thumbnail(path, edge) {
        Ok(image) => {
            let rgb = Rgb {
                width: image.width,
                height: image.height,
                data: image.rgb,
            };
            return Ok((rgb, super::Origin::Shell));
        }
        Err(e) => e.to_string(),
    };
    if !allow_ffmpeg {
        return Err(format!("shell: {shell}"));
    }
    // 先取第 1 秒处（开头常是黑场）；比 1 秒短的视频取开头。
    let mut last = String::new();
    for at in ["1", "0"] {
        match ffmpeg_frame(path, at, edge) {
            Ok(jpeg) => match raster::decode_scaled(&jpeg, edge) {
                Ok(rgb) => return Ok((rgb, super::Origin::Ffmpeg)),
                Err(e) => last = e,
            },
            Err(e) => last = e,
        }
    }
    Err(format!("shell: {shell}; ffmpeg: {last}"))
}

fn ffmpeg_frame(path: &Path, at: &str, edge: u32) -> Result<Vec<u8>, String> {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-v", "error", "-nostdin", "-ss", at, "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-vf"])
        .arg(format!("scale={edge}:-2"))
        .args(["-f", "mjpeg", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：界面版不能闪出控制台窗口。
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    // 另起线程读输出，免得管道写满时两边互相等。
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        stdout
            .take(MAX_FRAME_BYTES)
            .read_to_end(&mut out)
            .map(|_| out)
    });
    let deadline = Instant::now() + FFMPEG_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => break None,
        }
    };
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let out = reader
        .join()
        .map_err(|_| "reader thread failed".to_string())?
        .map_err(|e| e.to_string())?;
    match status {
        Some(s) if s.success() && !out.is_empty() => Ok(out),
        Some(s) => Err(format!("exit {s}")),
        None => Err("timeout".into()),
    }
}
