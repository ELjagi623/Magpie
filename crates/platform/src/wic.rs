//! 用 Windows Imaging Component 解一张图（选片里内嵌预览不够大的 RAW 用）。
//!
//! - 只读被解码的文件。
//! - 能解哪些 RAW 取决于系统装没装「RAW 图像扩展」；没有解码器时返回错误。
//! - 每次调用开一个独立线程初始化 COM；解码器卡住时调用方最多等 [`TIMEOUT`]。

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat24bppBGR, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::PCWSTR;

use crate::ShellImage;

const TIMEOUT: Duration = Duration::from_secs(60);
/// 超过这么多像素的图不解（内存会吃不消）。
const MAX_PIXELS: u64 = 160_000_000;

pub(crate) fn decode(path: &Path) -> io::Result<ShellImage> {
    // WIC 不认 `\\?\` 前缀的路径写法时会失败，这里统一用普通写法。
    let text = path.to_string_lossy().replace('/', "\\");
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
    };
    let wide: Vec<u16> = std::ffi::OsString::from(text)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let (reply, result) = sync_channel(1);
    thread::Builder::new()
        .name("wic-decode".into())
        .spawn(move || {
            // SAFETY: 新线程上初始化 COM，所有接口在反初始化之前释放（`run` 返回时）。
            let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let out = if init.is_ok() {
                let out = run(&wide);
                // SAFETY: 与上面成功的初始化配对。
                unsafe { CoUninitialize() };
                out
            } else {
                Err(io::Error::other("CoInitializeEx failed"))
            };
            let _ = reply.send(out);
        })?;
    result
        .recv_timeout(TIMEOUT)
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

fn to_io(e: windows::core::Error) -> io::Error {
    io::Error::other(e.to_string())
}

fn run(wide: &[u16]) -> io::Result<ShellImage> {
    // SAFETY: `wide` 以 0 结尾且在调用期间有效；缓冲区大小按行距乘行数分配。
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(to_io)?;
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(to_io)?;
        let frame = decoder.GetFrame(0).map_err(to_io)?;
        let converter = factory.CreateFormatConverter().map_err(to_io)?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat24bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(to_io)?;
        let (mut width, mut height) = (0u32, 0u32);
        converter.GetSize(&mut width, &mut height).map_err(to_io)?;
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(io::Error::other("unusable image size"));
        }
        let stride = width * 3;
        let mut data = vec![0u8; stride as usize * height as usize];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut data)
            .map_err(to_io)?;
        for pixel in data.as_chunks_mut::<3>().0 {
            pixel.swap(0, 2);
        }
        Ok(ShellImage {
            width,
            height,
            rgb: data,
        })
    }
}
