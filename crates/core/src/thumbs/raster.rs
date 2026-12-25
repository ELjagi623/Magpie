//! 缩略图用到的图像操作：JPEG 缩放解码、缩小、按 EXIF 方向转正、编码。

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use jpeg_decoder::{Decoder, PixelFormat};

/// 解码缓冲上限：约 1.7 亿像素。再大的图按失败处理，免得一张坏图吃光内存。
const MAX_DECODE_BYTES: usize = 512 * 1024 * 1024;

/// 逐像素 R G B、自上而下。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Rgb {
    pub fn long_edge(&self) -> u32 {
        self.width.max(self.height)
    }
}

/// 用 DCT 缩放解码一张 JPEG：取长边仍不小于 `long_edge` 的最小档（1/8、1/4、1/2、1）。
pub fn decode_scaled(jpeg: &[u8], long_edge: u32) -> Result<Rgb, String> {
    let mut decoder = Decoder::new(jpeg);
    decoder.set_max_decoding_buffer_size(MAX_DECODE_BYTES);
    decoder.read_info().map_err(|e| e.to_string())?;
    let info = decoder.info().ok_or("no image info")?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let long = w.max(h).max(1);
    if long > long_edge {
        // 按原比例给出目标尺寸（缩放档保证至少一条边不小于它）。
        let scaled = |side: u32| {
            u16::try_from((u64::from(side) * u64::from(long_edge)).div_ceil(u64::from(long)))
                .unwrap_or(u16::MAX)
                .max(1)
        };
        decoder
            .scale(scaled(w), scaled(h))
            .map_err(|e| e.to_string())?;
    }
    let pixels = decoder.decode().map_err(|e| e.to_string())?;
    let info = decoder.info().ok_or("no image info")?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let count = width as usize * height as usize;
    let data = match info.pixel_format {
        PixelFormat::RGB24 => pixels,
        PixelFormat::L8 => pixels.iter().flat_map(|&v| [v, v, v]).collect(),
        PixelFormat::L16 => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|v| [v[0], v[0], v[0]])
            .collect(),
        // Adobe 写法的 CMYK 是反相存的：直接相乘就得到 RGB。
        PixelFormat::CMYK32 => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let k = u16::from(p[3]);
                [0, 1, 2].map(|i| (u16::from(p[i]) * k / 255) as u8)
            })
            .collect(),
    };
    if data.len() != count * 3 {
        return Err("unexpected pixel buffer size".into());
    }
    Ok(Rgb {
        width,
        height,
        data,
    })
}

/// 缩小到长边不超过 `long_edge`（不放大）。
pub fn fit(image: Rgb, long_edge: u32) -> Result<Rgb, String> {
    let long = image.long_edge();
    if long <= long_edge {
        return Ok(image);
    }
    let scaled = |side: u32| {
        ((u64::from(side) * u64::from(long_edge) + u64::from(long) / 2) / u64::from(long)).max(1)
            as u32
    };
    let (width, height) = (scaled(image.width), scaled(image.height));
    let src = ImageRef::new(image.width, image.height, &image.data, PixelType::U8x3)
        .map_err(|e| e.to_string())?;
    let mut dst = Image::new(width, height, PixelType::U8x3);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
    Resizer::new()
        .resize(&src, &mut dst, &options)
        .map_err(|e| e.to_string())?;
    Ok(Rgb {
        width,
        height,
        data: dst.into_vec(),
    })
}

/// 按 EXIF 方向（1–8）转成正着看的图。其它值原样返回。
pub fn orient(image: Rgb, orientation: u16) -> Rgb {
    if !(2..=8).contains(&orientation) {
        return image;
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let swap = orientation >= 5;
    let (out_w, out_h) = if swap { (h, w) } else { (w, h) };
    let mut data = vec![0u8; image.data.len()];
    for y in 0..out_h {
        for x in 0..out_w {
            // 输出 (x, y) 取自原图的哪个像素。
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                // 6：原图顺时针转 90 度。
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                // 8：原图逆时针转 90 度。
                _ => (w - 1 - y, x),
            };
            let from = (sy * w + sx) * 3;
            let to = (y * out_w + x) * 3;
            data[to..to + 3].copy_from_slice(&image.data[from..from + 3]);
        }
    }
    Rgb {
        width: out_w as u32,
        height: out_h as u32,
        data,
    }
}

pub fn encode(image: &Rgb, quality: u8) -> Result<Vec<u8>, String> {
    let (Ok(width), Ok(height)) = (u16::try_from(image.width), u16::try_from(image.height)) else {
        return Err("image too large to encode".into());
    };
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality)
        .encode(&image.data, width, height, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3×2 的图，每个像素的红色分量是它的编号。
    fn numbered() -> Rgb {
        Rgb {
            width: 3,
            height: 2,
            data: (0..6u8).flat_map(|i| [i, 0, 0]).collect(),
        }
    }

    fn reds(image: &Rgb) -> Vec<u8> {
        image.data.iter().step_by(3).copied().collect()
    }

    #[test]
    fn all_eight_orientations() {
        // 原图：0 1 2 / 3 4 5。期望值按 EXIF 规范逐个手工推出。
        for (orientation, size, expected) in [
            (1, (3, 2), [0, 1, 2, 3, 4, 5]),
            (2, (3, 2), [2, 1, 0, 5, 4, 3]),
            (3, (3, 2), [5, 4, 3, 2, 1, 0]),
            (4, (3, 2), [3, 4, 5, 0, 1, 2]),
            (5, (2, 3), [0, 3, 1, 4, 2, 5]),
            (6, (2, 3), [3, 0, 4, 1, 5, 2]),
            (7, (2, 3), [5, 2, 4, 1, 3, 0]),
            (8, (2, 3), [2, 5, 1, 4, 0, 3]),
        ] {
            let out = orient(numbered(), orientation);
            assert_eq!((out.width, out.height), size, "orientation {orientation}");
            assert_eq!(reds(&out), expected, "orientation {orientation}");
        }
        assert_eq!(orient(numbered(), 0), numbered());
        assert_eq!(orient(numbered(), 9), numbered());
    }

    #[test]
    fn scaled_decode_stays_large_enough() {
        let source = Rgb {
            width: 2000,
            height: 1200,
            data: vec![128; 2000 * 1200 * 3],
        };
        let jpeg = encode(&source, 80).unwrap();
        for target in [256, 512] {
            let decoded = decode_scaled(&jpeg, target).unwrap();
            assert!(decoded.long_edge() >= target, "{}", decoded.long_edge());
            assert!(decoded.long_edge() < target * 2, "{}", decoded.long_edge());
            let fitted = fit(decoded, target).unwrap();
            assert_eq!(fitted.long_edge(), target);
        }
        // 小图不放大。
        let small = decode_scaled(&jpeg, 4000).unwrap();
        assert_eq!((small.width, small.height), (2000, 1200));
        assert_eq!(fit(small, 4000).unwrap().width, 2000);
        assert!(decode_scaled(b"\xFF\xD8\xFF\xE0 broken", 256).is_err());
    }
}
