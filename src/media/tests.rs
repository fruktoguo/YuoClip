use super::*;
use image::{Delay, ImageFormat, Rgba, codecs::gif::GifEncoder};
use std::fs;

fn clip(format: Format) -> Clip {
    Clip {
        formats: vec![format],
        ..Clip::default()
    }
}

fn dib_header(size: u32, width: i32, height: i32, bits: u16, compression: u32) -> Vec<u8> {
    let mut bytes = vec![0; size as usize];
    bytes[..4].copy_from_slice(&size.to_le_bytes());
    bytes[4..8].copy_from_slice(&width.to_le_bytes());
    bytes[8..12].copy_from_slice(&height.to_le_bytes());
    bytes[12] = 1;
    bytes[14..16].copy_from_slice(&bits.to_le_bytes());
    bytes[16..20].copy_from_slice(&compression.to_le_bytes());
    bytes
}

fn encode(image: RgbaImage, codec: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image)
        .write_to(&mut out, codec)
        .unwrap();
    out.into_inner()
}

fn gif(count: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        for i in 0..count {
            let color = if i == 0 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 255])
            };
            let delay = Delay::from_numer_denom_ms(if i == 0 { 10 } else { 70 }, 1);
            let frame = image::Frame::from_parts(RgbaImage::from_pixel(2, 1, color), 0, 0, delay);
            encoder.encode_frame(frame).unwrap();
        }
    }
    bytes
}

#[test]
fn dib_handles_bottom_up_padding_bitfields_and_palettes() -> Result<()> {
    let mut dib = dib_header(40, 1, 2, 24, 0);
    dib.extend([10, 20, 30, 0, 40, 50, 60, 0]);
    let frames = preview(&clip(Format::new("CF_DIB", dib)), 8, false)?;
    assert_eq!(frames[0].bgra, [40, 50, 60, 255, 10, 20, 30, 255]);

    let mut dib = dib_header(40, 1, 1, 16, 3);
    for mask in [0xf800_u32, 0x07e0, 0x001f] {
        dib.extend(mask.to_le_bytes());
    }
    dib.extend([0xe0, 0x07, 0, 0]);
    let frames = preview(&clip(Format::new("CF_DIB", dib)), 8, false)?;
    assert_eq!(frames[0].bgra, [0, 255, 0, 255]);

    for (bits, packed) in [(1, 0x80), (4, 0x10), (8, 1)] {
        let mut dib = dib_header(40, 2, 1, bits, 0);
        dib[32] = 2;
        dib.extend([1, 2, 3, 0, 4, 5, 6, 0, packed, 0, 0, 0]);
        let frames = preview(&clip(Format::new("CF_DIB", dib)), 8, false)?;
        assert_eq!(frames[0].bgra, [4, 5, 6, 255, 1, 2, 3, 255]);
    }
    Ok(())
}

#[test]
fn dibv5_top_down_masks_are_inside_the_header() -> Result<()> {
    let mut dib = dib_header(124, 1, -2, 32, 3);
    let masks = [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 255];
    let rows = [9, 8, 7, 255, 0, 0, 255, 128];
    dib[40..56].copy_from_slice(&masks);
    dib.extend(rows);
    let frames = preview(&clip(Format::new("CF_DIBV5", dib)), 8, false)?;
    assert_eq!(frames[0].bgra, [9, 8, 7, 255, 127, 127, 255, 255]);

    let mut external = dib_header(40, 1, -2, 32, 6);
    external.extend(masks);
    external.extend(rows);
    let equivalent = preview(&clip(Format::new("CF_DIB", external)), 8, false)?;
    assert_eq!(equivalent[0].bgra, frames[0].bgra);
    Ok(())
}

#[test]
fn png_scales_without_upscaling_and_round_trips_as_native_dib() -> Result<()> {
    let image = RgbaImage::from_fn(4, 2, |_, y| {
        if y == 0 {
            Rgba([1, 2, 3, 255])
        } else {
            Rgba([56, 0, 0, 0])
        }
    });
    let png = Format::new("PNG", encode(image, ImageFormat::Png));
    let dib = to_dib(&png)?;
    assert_eq!(&dib[..4], &40u32.to_le_bytes());
    assert_eq!(&dib[8..16], &[2, 0, 0, 0, 1, 0, 32, 0]);
    assert_eq!(&dib[40..44], &[255; 4]);
    assert_eq!(&dib[56..60], &[3, 2, 1, 255]);
    let original = clip(png);
    let full = preview(&original, u32::MAX, false)?;
    assert_eq!((full[0].width, full[0].height), (4, 2));
    let copy = preview(&clip(Format::new("CF_DIB", dib)), 4, false)?;
    assert_eq!(copy[0].bgra, full[0].bgra);
    let small = preview(&original, 2, true)?;
    assert_eq!((small[0].width, small[0].height), (2, 1));
    assert_eq!(small[0].bgra, [129, 129, 128, 255, 129, 129, 128, 255]);
    Ok(())
}

#[test]
fn encoded_images_support_copy_and_corrupt_alternative_fallback() -> Result<()> {
    for codec in [
        ImageFormat::Jpeg,
        ImageFormat::Bmp,
        ImageFormat::WebP,
        ImageFormat::Ico,
    ] {
        let data = encode(RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255])), codec);
        let format = Format::new(codec.to_mime_type(), data);
        assert_eq!(to_dib(&format)?.len(), 40 + 4 * 4 * 4);
        let mut item = clip(Format::new("PNG", b"\x89PNG".to_vec()));
        item.formats.push(format);
        let frame = &preview(&item, 4, false)?[0];
        assert!(frame.bgra[0] < 5 && frame.bgra[2] > 250);
    }
    Ok(())
}

#[test]
fn gif_is_lazy_for_stills_and_bounded_for_animation() -> Result<()> {
    let mut item = clip(Format::new("image/gif", gif(MAX_GIF_FRAMES + 1)));
    let still = preview(&item, 2, false)?;
    assert_eq!(still.len(), 1);
    assert_eq!(&to_dib(&item.formats[0])?[40..44], &[0, 0, 255, 255]);
    item.formats.insert(
        0,
        Format::new("PNG", encode(RgbaImage::new(1, 1), ImageFormat::Png)),
    );
    let frames = preview(&item, 2, true)?;
    assert_eq!(frames.len(), MAX_GIF_FRAMES);
    assert_eq!(frames[0].bgra, still[0].bgra);
    assert_eq!(&frames[1].bgra[..4], &[255, 0, 0, 255]);
    assert_eq!((frames[0].delay_ms, frames[1].delay_ms), (100, 70));

    // A broken second image descriptor must not prevent first-frame copying.
    let mut partial = gif(1);
    assert_eq!(partial.pop(), Some(0x3b));
    partial.push(0x2c);
    let broken = clip(Format::new("GIF", partial));
    assert_eq!(preview(&broken, 2, false)?[0].bgra, still[0].bgra);
    assert!(preview(&broken, 2, true).is_err());
    Ok(())
}

#[test]
fn malformed_and_oversized_images_fail_without_panicking() {
    let mut bad_palette = dib_header(40, 1, 1, 8, 0);
    bad_palette[32..36].fill(255);
    let mut large_gif = gif(1);
    large_gif[6..10].fill(255);
    for format in [
        Format::new("CF_DIB", vec![0; 39]),
        Format::new("CF_DIB", dib_header(40, 1, i32::MIN, 24, 0)),
        Format::new("CF_DIB", dib_header(40, 8192, 8192, 32, 0)),
        Format::new("CF_DIB", bad_palette),
        Format::new("CF_DIBV5", dib_header(124, 2, 1, 32, 3)),
        Format::new("image/gif", large_gif),
        Format::new("GIF", b"GIF89a".to_vec()),
        Format::new("PNG", b"\x89PNG\r\n\x1a\n".to_vec()),
    ] {
        assert!(to_dib(&format).is_err());
        assert!(preview(&clip(format), 64, true).is_err());
    }
}

#[test]
fn dropping_text_audio_and_directories_preserves_paths_and_budget() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let text = dir.path().join("剪贴.MD");
    fs::write(&text, "\u{feff}你好\r\n🌗")?;
    let item = dropped(&text, 4096)?;
    assert_eq!(item.paths(), [text.to_str().unwrap()]);
    assert_eq!(item.plain().as_deref(), Some("你好\r\n🌗"));
    assert_eq!(item.title, "剪贴.MD (你好 🌗)");
    assert_eq!(item.source, "文件导入");
    assert_eq!(item.formats[0].kind(), Kind::Text);
    assert_eq!(dropped(&text, item.size())?.size(), item.size());
    assert!(dropped(&text, item.size() - 1).is_err());
    fs::write(&text, [0xfe, 0xff, 0x4e, 0x2d])?;
    assert_eq!(dropped(&text, 4096)?.plain().as_deref(), Some("中"));
    fs::write(&text, [])?;
    assert_eq!(dropped(&text, 4096)?.kind(), Kind::File);

    let audio = dir.path().join("音乐.MP3");
    fs::write(&audio, vec![123; 8192])?;
    let item = dropped(&audio, 4096)?;
    assert_eq!(item.kind(), Kind::Audio);
    assert_eq!(item.paths(), [audio.to_str().unwrap()]);
    assert!(item.formats.contains(&Format::new(
        "audio/mp3",
        audio.to_str().unwrap().as_bytes().to_vec()
    )));

    let folder = dir.path().join("folder.png");
    fs::create_dir(&folder)?;
    let file = folder.join("file.bin");
    fs::write(&file, vec![123; 8192])?;
    for path in [&folder, &file] {
        let item = dropped(path, 4096)?;
        assert_eq!(item.kind(), Kind::File);
        assert_eq!(
            item.formats,
            [Format::files(&[path.to_str().unwrap().into()])]
        );
    }
    Ok(())
}

#[test]
fn dropped_images_are_embedded_and_history_does_not_open_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("图.PNG");
    let png = encode(RgbaImage::new(2, 3), ImageFormat::Png);
    fs::write(&path, &png)?;
    let files = Format::files(&[path.to_str().unwrap().into()]);
    assert!(preview(&clip(files.clone()), 64, true).is_err());
    let path_only = Format::new("image/png", path.to_str().unwrap().as_bytes().to_vec());
    assert!(preview(&clip(path_only), 64, true).is_err());
    assert!(dropped(&path, files.data.len() + png.len() - 1).is_err());
    let image = dropped(&path, 4096)?;
    assert!(image.formats.contains(&Format::new("PNG", png)));
    assert!(image.formats.contains(&files));
    fs::write(&path, b"bad data")?;
    assert!(dropped(&path, 4096).is_err());
    assert_eq!(preview(&image, 64, true)?[0].height, 3);
    let path = dir.path().join("动图.gif");
    let bytes = gif(2);
    fs::write(&path, &bytes)?;
    let animation = dropped(&path, 4096)?;
    assert!(animation.formats.contains(&Format::new("image/gif", bytes)));
    assert_eq!(preview(&animation, 64, true)?.len(), 2);
    Ok(())
}
