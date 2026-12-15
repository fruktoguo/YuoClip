use super::MAX_CLIP;
use crate::model::{Format, utf16};
use anyhow::{Result, ensure};
use flate2::{Decompress, FlushDecompress, Status};
use rusqlite::Statement;
use std::borrow::Cow;

pub(super) fn read(
    query: &mut Statement<'_>,
    rowids: &[i64],
    inflate_budget: &mut u64,
) -> Result<Vec<Format>> {
    let mut formats: Vec<Format> = Vec::new();
    let mut fallback = None;
    let mut remaining = MAX_CLIP;
    for &rowid in rowids {
        let mut rows = query.query([rowid])?;
        let Some(row) = rows.next()? else { continue };
        let raw = row.get_ref(2)?.as_bytes_or_null()?.unwrap_or_default();
        // Ditto stores empty placeholders.
        if raw.is_empty() {
            continue;
        }
        ensure!(raw.len() <= remaining, "剪贴板条目过大");
        let kind = row.get::<_, Option<i64>>(0)?.unwrap_or_default();
        let mime = row.get_ref(1)?.as_str_or_null()?.unwrap_or_default();
        if mime.contains('\0') || mime.encode_utf16().take(256).count() > 255 {
            continue;
        }
        let data = match row.get::<_, Option<i64>>(3)? {
            Some(size) => {
                ensure!(
                    size > 0 && size as u64 <= *inflate_budget,
                    "Ditto 格式解压总量超限或大小异常"
                );
                *inflate_budget -= size as u64;
                Cow::Owned(unpack(raw, size, remaining)?)
            }
            None => Cow::Borrowed(raw),
        };
        let bytes = raw.len().max(data.len());
        let name = format_name(kind, mime, &data);
        let format = match name {
            "CF_UNICODETEXT" | "CF_TEXT" => text(&data, name == "CF_UNICODETEXT")?,
            "CF_HDROP" => files(&data, kind == 5)?,
            _ if name.trim().is_empty() => None,
            _ => Some(Format::new(name, data.into_owned())),
        };
        let cost = format.as_ref().map_or(bytes, |f| bytes.max(f.data.len()));
        ensure!(cost <= remaining, "剪贴板条目过大");
        remaining -= cost;
        let Some(format) = format else { continue };
        if name == "CF_TEXT" {
            fallback = Some(format);
        } else if !formats
            .iter()
            .any(|f| f.name.eq_ignore_ascii_case(&format.name))
        {
            formats.push(format);
        }
    }
    if let Some(ansi) = fallback.filter(|_| !formats.iter().any(|f| f.name == "CF_UNICODETEXT")) {
        formats.push(ansi);
    }
    Ok(formats)
}

// Unlike a full Ditto DB, a v1 export compresses each Data.ooData with zlib.
// This is independent of the optional outer .zdb gzip wrapper.
fn unpack(raw: &[u8], size: i64, remaining: usize) -> Result<Vec<u8>> {
    ensure!(
        (1..=remaining as i64).contains(&size),
        "Ditto 格式解压大小异常"
    );
    let mut data = vec![0; size as usize];
    let mut decoder = Decompress::new(true);
    let status = decoder.decompress(raw, &mut data, FlushDecompress::Finish)?;
    ensure!(
        status == Status::StreamEnd
            && decoder.total_out() == size as u64
            && decoder.total_in() == raw.len() as u64,
        "Ditto 格式数据不完整或长度不符"
    );
    Ok(data)
}

// These are YuoClip.Core's ClipFormatKind values, not crate::model::Kind.
fn format_name<'a>(kind: i64, mime: &'a str, bytes: &[u8]) -> &'a str {
    match kind {
        1 => return "CF_UNICODETEXT",
        2 => return "Rich Text Format",
        3 => return "HTML Format",
        // File imports stored the original encoded stream, not always PNG.
        4 => match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => return "PNG",
            Ok(codec) => return codec.to_mime_type(),
            Err(_) if mime.is_empty() => return "PNG",
            Err(_) => {}
        },
        5 => return "CF_HDROP",
        _ => {}
    }
    match mime.to_ascii_lowercase().as_str() {
        "cf_unicodetext" => "CF_UNICODETEXT",
        "cf_text" => "CF_TEXT",
        "cf_hdrop" => "CF_HDROP",
        "cf_dib" | "deviceindependentbitmap" => "CF_DIB",
        "cf_dibv5" | "deviceindependentbitmapv5" => "CF_DIBV5",
        "png" | "png format" | "image/png" => "PNG",
        "gif" | "gif format" | "image/gif" => "image/gif",
        "html format" | "text/html" => "HTML Format",
        "rich text format" | "text/rtf" => "Rich Text Format",
        // YuoClip's file importer also used audio/wav for a UTF-8 file path.
        // Only actual audio bytes belong in the native CF_WAVE slot.
        "audio/wav" if kind == 6 && (bytes.get(1) == Some(&b':') || bytes.starts_with(br"\\")) => {
            mime
        }
        "cf_wave" | "waveaudio" | "audio/wav" | "audio/x-wav" => "CF_WAVE",
        _ => mime,
    }
}

fn text(data: &[u8], wide: bool) -> Result<Option<Format>> {
    ensure!(data.len() <= 32 * 1024 * 1024, "文本过大");
    // Native HGLOBAL may include padding; .NET stores UTF-16LE without a terminator.
    let value = if wide {
        let n = data
            .chunks_exact(2)
            .position(|w| w == [0, 0])
            .unwrap_or(data.len() / 2);
        utf16(&data[..2 * n])
    } else {
        ansi(data.split(|&b| b == 0).next().unwrap_or_default())
    };
    Ok((!value.is_empty()).then(|| Format::text(&value)))
}

fn files(data: &[u8], managed: bool) -> Result<Option<Format>> {
    ensure!(data.len() <= 8 * 1024 * 1024, "文件列表过大");
    let list = if managed {
        // ClipFormat.Files is a NUL-delimited UTF-8 list, not a DROPFILES struct.
        let Ok(list) = std::str::from_utf8(data) else {
            return Ok(None);
        };
        Cow::Borrowed(list)
    } else {
        if data.len() < 20 {
            return Ok(None);
        }
        let offset = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
        let wide = data[16..20] != [0; 4];
        if !(20..data.len()).contains(&offset) || (wide && !offset.is_multiple_of(2)) {
            return Ok(None);
        }
        let paths = if wide {
            utf16(&data[offset..])
        } else {
            ansi(&data[offset..])
        };
        if !paths.contains("\0\0") {
            return Ok(None);
        }
        Cow::Owned(paths)
    };
    let mut paths = Vec::new();
    for path in list.split('\0').take_while(|s| !s.is_empty()) {
        ensure!(paths.len() < 4096, "文件列表条数过多");
        paths.push(path.to_owned());
    }
    Ok((!paths.is_empty()).then(|| Format::files(&paths)))
}

fn ansi(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_owned();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
        let mut words = vec![0u16; bytes.len()];
        // Both buffers have the indicated lengths and are capped by text()/files().
        let written = unsafe {
            MultiByteToWideChar(
                CP_ACP,
                0,
                bytes.as_ptr(),
                bytes.len() as i32,
                words.as_mut_ptr(),
                words.len() as i32,
            )
        };
        if written > 0 {
            return String::from_utf16_lossy(&words[..written as usize]);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}
