//! 向 Windows 资源管理器的缩略图接口（`IShellItemImageFactory`）要缩略图。
//!
//! - 只读被查询的文件；缩略图缓存由系统放在用户目录里，不往文件所在的盘写东西。
//! - Shell 的缩略图处理器要求单线程单元（STA），所以全部请求交给一个专门的线程。
//! - 个别处理器可能卡住：调用方最多等 [`TIMEOUT`]，超时按失败处理。那个线程还卡着时，
//!   后面的请求也会超时，不会无限堆积线程。

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, SyncSender, channel, sync_channel};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY,
};
use windows::core::PCWSTR;

use crate::ShellImage;

const TIMEOUT: Duration = Duration::from_secs(20);

struct Request {
    path: PathBuf,
    edge: u32,
    reply: SyncSender<io::Result<ShellImage>>,
}

fn worker() -> &'static Mutex<Sender<Request>> {
    static WORKER: OnceLock<Mutex<Sender<Request>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = channel::<Request>();
        // 起不来时 rx 被丢弃，之后的发送失败，调用方拿到错误。
        let _ = thread::Builder::new()
            .name("shell-thumbnail".into())
            .spawn(move || {
                // SAFETY: 本线程只做 Shell 调用，进程存续期间一直在用 COM。
                let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                for req in rx {
                    let result = if init.is_ok() {
                        query(&req.path, req.edge)
                    } else {
                        Err(io::Error::other("CoInitializeEx failed"))
                    };
                    let _ = req.reply.send(result);
                }
            });
        Mutex::new(tx)
    })
}

pub(crate) fn thumbnail(path: &Path, edge: u32) -> io::Result<ShellImage> {
    let (reply, result) = sync_channel(1);
    worker()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .send(Request {
            path: path.to_path_buf(),
            edge,
            reply,
        })
        .map_err(|_| io::Error::other("shell thumbnail thread is gone"))?;
    result
        .recv_timeout(TIMEOUT)
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

fn to_io(e: windows::core::Error) -> io::Error {
    io::Error::other(e.to_string())
}

fn query(path: &Path, edge: u32) -> io::Result<ShellImage> {
    // Shell 不认 `\\?\` 前缀。
    let text = path.as_os_str().encode_wide().collect::<Vec<u16>>();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
    let mut wide: Vec<u16> = if text.starts_with(&unc) {
        r"\\"
            .encode_utf16()
            .chain(text[unc.len()..].iter().copied())
            .collect()
    } else if text.starts_with(&verbatim) {
        text[verbatim.len()..].to_vec()
    } else {
        text
    };
    for unit in &mut wide {
        if *unit == u16::from(b'/') {
            *unit = u16::from(b'\\');
        }
    }
    wide.push(0);
    // SAFETY: `wide` 以 0 结尾，在调用期间有效。
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.map_err(to_io)?;
    let size = SIZE {
        cx: edge as i32,
        cy: edge as i32,
    };
    // SAFETY: COM 接口调用；返回的位图归调用方释放。
    let bitmap = unsafe { factory.GetImage(size, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK) }
        .map_err(to_io)?;
    let image = read_bitmap(bitmap);
    // SAFETY: 位图只在上面用过，这里释放一次。
    unsafe {
        let _ = DeleteObject(bitmap.into());
    }
    image
}

fn read_bitmap(bitmap: HBITMAP) -> io::Result<ShellImage> {
    let mut info = BITMAP::default();
    // SAFETY: 缓冲区大小就是结构体大小。
    let got = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        )
    };
    let (width, height) = (info.bmWidth, info.bmHeight.abs());
    if got == 0 || width <= 0 || height <= 0 || width > 8192 || height > 8192 {
        return Err(io::Error::other("unusable thumbnail bitmap"));
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // 负数：要自上而下的数据。
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: `bgra` 正好容纳 `height` 行 32 位像素；DC 用完即还。
    let lines = unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        lines
    };
    if lines != height {
        return Err(io::Error::other("GetDIBits failed"));
    }
    let rgb = bgra
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect();
    Ok(ShellImage {
        width: width as u32,
        height: height as u32,
        rgb,
    })
}
