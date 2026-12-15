//! Decode only embedded clipboard bytes. Only an explicit file drop may read a path.
use crate::model::{Clip, Format, Kind};
use anyhow::{Context, Result, anyhow, ensure};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageReader, Limits, RgbaImage,
    codecs::{bmp::BmpDecoder, gif::GifDecoder},
    imageops,
};
use std::io::Cursor;

mod import;
pub use import::dropped;

#[cfg(test)]
mod tests;

const MAX_INPUT: usize = 128 * 1024 * 1024;
const MAX_EDGE: u32 = 16_384;
const MAX_PIXELS: u32 = 16 * 1024 * 1024;
const MAX_GIF_FRAMES: usize = 120;
const MAX_GIF_BYTES: usize = 64 * 1024 * 1024;
// A tiny thumbnail still requires decoding each full GIF canvas.
const MAX_GIF_PIXELS: usize = 128 * 1024 * 1024;

/// Opaque, tightly packed top-down BGRA. Pass a negative biHeight to StretchDIBits.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub delay_ms: u32,
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits
}

fn check_dimensions((width, height): (u32, u32)) -> Result<()> {
    ensure!(
        (1..=MAX_EDGE).contains(&width)
            && (1..=MAX_EDGE).contains(&height)
            && width * height <= MAX_PIXELS,
        "图片尺寸无效或过大：{width} × {height}"
    );
    Ok(())
}

fn pixels(decoder: impl ImageDecoder) -> Result<RgbaImage> {
    check_dimensions(decoder.dimensions())?;
    limits().reserve(decoder.total_bytes())?;
    Ok(DynamicImage::from_decoder(decoder)?.into_rgba8())
}

fn dib_pixels(data: &[u8]) -> Result<RgbaImage> {
    ensure!(data.len() >= 40, "DIB 头不完整");
    let field = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let header = field(0) as usize;
    ensure!(
        matches!(header, 40 | 52 | 56 | 108 | 124) && header <= data.len(),
        "无效的 DIB 头"
    );
    let width = field(4);
    let height = (field(8) as i32).unsigned_abs();
    check_dimensions((width, height))?;
    let bpp = u16::from_le_bytes([data[14], data[15]]);
    let compression = field(16);
    let masks = match compression {
        0 if matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) => 0,
        3 if matches!(bpp, 16 | 32) => 12,
        6 if matches!(bpp, 16 | 32) && header != 52 => 16,
        _ => return Err(anyhow!("不支持的 DIB 位深或压缩方式")),
    };
    let colors = match field(32) {
        0 if bpp <= 8 => 1 << bpp,
        count => count,
    };
    let offset = header.max(40 + masks) as u64 + u64::from(colors) * 4;
    let stride = (width * u32::from(bpp)).div_ceil(32) * 4;
    ensure!(
        offset + u64::from(stride) * u64::from(height) <= data.len() as u64,
        "DIB 像素数据不完整"
    );

    // image 0.25.10 skips 12 extra bytes after V4/V5 BI_BITFIELDS even
    // though a packed clipboard DIB already contains its masks in the header.
    // Normalize those and BI_ALPHABITFIELDS to V3 BI_BITFIELDS. Strip optional
    // true-color palettes, since BmpDecoder only consumes indexed palettes.
    let v3 = compression == 6 || (compression == 3 && header >= 108);
    let mut packed;
    let dib = if v3 || (bpp > 8 && colors != 0) {
        let size = if v3 { 56 } else { header.max(40 + masks) };
        packed = Vec::with_capacity(size + (stride * height) as usize);
        packed.extend_from_slice(&data[..size]);
        if v3 {
            packed[..4].copy_from_slice(&56_u32.to_le_bytes());
            packed[16..20].copy_from_slice(&3_u32.to_le_bytes());
        }
        packed[32..36].fill(0);
        packed.extend_from_slice(&data[offset as usize..][..(stride * height) as usize]);
        &packed[..]
    } else {
        data
    };
    pixels(BmpDecoder::new_without_file_header(Cursor::new(dib))?)
}

fn render(mut image: RgbaImage, max_edge: u32, delay_ms: u32) -> Frame {
    // Flatten onto white before averaging pixels so hidden RGB in transparent
    // pixels cannot introduce dark or colored outlines in the thumbnail.
    for p in image.chunks_exact_mut(4) {
        let a = u16::from(p[3]);
        if a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            p[3] = 255;
        }
        p.swap(0, 2);
    }
    let long = image.width().max(image.height());
    if long > max_edge {
        let scale = |side: u32| ((side * max_edge + long / 2) / long).max(1);
        image = imageops::thumbnail(&image, scale(image.width()), scale(image.height()));
    }
    Frame {
        width: image.width(),
        height: image.height(),
        bgra: image.into_raw(),
        delay_ms,
    }
}

fn decode(format: &Format, max_edge: u32, animate: bool) -> Result<Vec<Frame>> {
    let data = format.data.as_slice();
    ensure!(data.len() <= MAX_INPUT, "图片数据过大");
    if data.starts_with(b"GIF8") {
        let mut decoder = GifDecoder::new(Cursor::new(data))?;
        decoder.set_limits(limits())?;
        let (w, h) = decoder.dimensions();
        check_dimensions((w, h))?;
        let count = if animate {
            MAX_GIF_FRAMES.min(MAX_GIF_PIXELS / (w * h) as usize)
        } else {
            1
        };
        let mut frames = Vec::new();
        for frame in decoder.into_frames().take(count) {
            let frame = frame?;
            let (num, den) = frame.delay().numer_denom_ms();
            let ms = num / den;
            let delay = if ms <= 10 { 100 } else { ms };
            let rendered = render(frame.into_buffer(), max_edge, delay);
            let bytes = rendered.bgra.len();
            frames.push(rendered);
            // GIF decoder returns full, composited canvases of identical size.
            if (frames.len() + 1) * bytes > MAX_GIF_BYTES {
                break;
            }
        }
        ensure!(!frames.is_empty(), "GIF 没有可显示的帧");
        return Ok(frames);
    }

    let image = if format.name.eq_ignore_ascii_case("CF_DIB")
        || format.name.eq_ignore_ascii_case("CF_DIBV5")
    {
        dib_pixels(data)?
    } else {
        let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
        reader.limits(limits());
        pixels(reader.into_decoder()?)?
    };
    Ok(vec![render(image, max_edge, 0)])
}

/// Prefer embedded animation over a static clipboard fallback. Never resolve
/// CF_HDROP, audio paths, HTML references or URLs from history.
pub fn preview(clip: &Clip, max_edge: u32, animate: bool) -> Result<Vec<Frame>> {
    ensure!(max_edge > 0, "无效的预览尺寸");
    let mut images: Vec<_> = clip
        .formats
        .iter()
        .filter(|f| f.kind() == Kind::Image)
        .collect();
    images.sort_by_key(|f| {
        if animate && f.data.starts_with(b"GIF8") {
            0
        } else if f.data.starts_with(b"\x89PNG") {
            1
        } else if f.name.eq_ignore_ascii_case("CF_DIBV5") {
            2
        } else {
            3
        }
    });
    let mut error = anyhow!("没有内嵌图片");
    for format in images {
        match decode(format, max_edge, animate) {
            Ok(frames) => return Ok(frames),
            Err(err) => error = err,
        }
    }
    Err(error)
}

/// Native CF_DIB: BITMAPINFOHEADER (not a BMP file header), BI_RGB, 32 bpp,
/// bottom-up. Preserve the original encoded format separately for alpha/animation.
pub fn to_dib(format: &Format) -> Result<Vec<u8>> {
    let frame = decode(format, MAX_EDGE, false)?
        .into_iter()
        .next()
        .context("没有可复制的图片")?;
    let mut dib = Vec::with_capacity(40 + frame.bgra.len());
    dib.extend_from_slice(&40_u32.to_le_bytes());
    dib.extend_from_slice(&frame.width.to_le_bytes());
    dib.extend_from_slice(&frame.height.to_le_bytes());
    dib.extend_from_slice(&1_u16.to_le_bytes());
    dib.extend_from_slice(&32_u16.to_le_bytes());
    dib.extend_from_slice(&0_u32.to_le_bytes());
    dib.extend_from_slice(&(frame.bgra.len() as u32).to_le_bytes());
    dib.resize(40, 0);
    for row in frame.bgra.rchunks_exact(frame.width as usize * 4) {
        dib.extend_from_slice(row);
    }
    Ok(dib)
}
