//! Clipboard policy and byte-level checks. No window or clipboard calls.
use crate::model::{CaptureOptions, Format, Kind, utf16};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, CF_WAVE};

pub(super) const MARKER: &str = "YuoClip.InternalCopy.v1";
pub(super) const MAX_BYTES: usize = 128 * 1024 * 1024;
pub(super) const MAX_FORMATS: usize = 256;

// Only these predefined formats hold transferable HGLOBAL bytes. In particular
// CF_BITMAP, CF_PALETTE, metafiles and private handle ranges are not byte arrays.
pub(super) const NATIVE: &[(u16, &str)] = &[
    (CF_UNICODETEXT, "CF_UNICODETEXT"),
    (CF_HDROP, "CF_HDROP"),
    (CF_DIBV5, "CF_DIBV5"),
    (CF_DIB, "CF_DIB"),
    (CF_WAVE, "CF_WAVE"),
];

pub(super) fn native_id(name: &str) -> Option<u32> {
    NATIVE
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|&(id, _)| id.into())
}

pub(super) fn process_name(path: &str) -> &str {
    let file = path.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    match file.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => stem,
        _ => file,
    }
}

pub(super) fn excluded(source: &str, list: &[String]) -> bool {
    let source = source.to_lowercase();
    // When a deny list is configured, an unreadable owner cannot be cleared.
    list.iter().any(|s| {
        !s.trim().is_empty() && (source.is_empty() || process_name(s).to_lowercase() == source)
    })
}

fn private(name: &str) -> bool {
    name.eq_ignore_ascii_case(MARKER)
        || matches!(
            name,
            "excludeclipboardcontentfrommonitorprocessing"
                | "clipboard viewer ignore"
                | "clipboardviewerignore"
                | "application/x-kde-passwordmanagerhint"
                | "org.nspasteboard.concealedtype"
                | "org.nspasteboard.transienttype"
        )
}

fn policy(name: &str) -> bool {
    matches!(
        name,
        "canincludeinclipboardhistory" | "canuploadtocloudclipboard"
    )
}

pub(super) fn metadata(name: &str) -> bool {
    private(name)
        || policy(name)
        || transfer_status(name)
        || matches!(
            name,
            "ole private data"
                | "dataobject"
                | "dataobjectattributes"
                | "dataobjectattributesrebasemarker"
        )
}

// Legacy databases can contain transient OLE metadata and explicit privacy
// flags. Keep the latter on publication so the original restrictions survive.
pub(super) fn publishable(format: &Format) -> bool {
    let name = format.name.to_ascii_lowercase();
    !metadata(&name)
        || (private(&name) && !name.eq_ignore_ascii_case(MARKER))
        || (policy(&name) && format.data.len() == 4)
}

// Drop effects belong to the original Explorer operation, not to history.
pub(super) fn transfer_status(name: &str) -> bool {
    matches!(
        name,
        "preferred dropeffect"
            | "performed dropeffect"
            | "logical performed dropeffect"
            | "paste succeeded"
    )
}

pub(super) fn encoded_image(name: &str) -> bool {
    matches!(
        name,
        "png"
            | "png format"
            | "image/png"
            | "gif"
            | "gif format"
            | "image/gif"
            | "image/jpeg"
            | "jfif"
            | "image/bmp"
            | "image/webp"
            | "image/x-icon"
            | "image/vnd.microsoft.icon"
    )
}

/// Process privacy controls before requesting any content (possibly delayed-rendered).
pub(super) fn select(
    options: &CaptureOptions,
    available: Vec<(u32, String)>,
    mut read: impl FnMut(u32, usize) -> Option<Vec<u8>>,
) -> Vec<Format> {
    let mut candidates = Vec::new();
    for (id, name) in available {
        let key = name.to_ascii_lowercase();
        if private(&key) {
            return vec![];
        }
        if policy(&key) {
            // Fail closed on malformed/unreadable DWORDs. Do not recopy a
            // cloud opt-out as normal data without its original restriction.
            if !read(id, 64).is_some_and(|data| data.starts_with(&1u32.to_le_bytes())) {
                return vec![];
            }
            continue;
        }
        if metadata(&key) {
            continue;
        }
        let format = Format {
            name,
            data: Vec::new(),
        };
        let kind = format.kind();
        let rank = match kind {
            Kind::Text if options.text => 0,
            Kind::File if options.files => 1,
            Kind::Image if options.image => match key.as_str() {
                "png" | "png format" | "image/png" => 2,
                "gif" | "gif format" | "image/gif" => 3,
                "cf_dibv5" => 4,
                "cf_dib" => 5,
                _ => 6,
            },
            Kind::Html if options.html => 7,
            Kind::Rtf if options.rtf => 8,
            Kind::Audio if options.custom => 9,
            Kind::Custom if options.custom => 10,
            _ => continue,
        };
        candidates.push((rank, id, kind, format));
    }

    candidates.sort_by_key(|c| c.0);
    let mut remaining = options.max_bytes.min(MAX_BYTES);
    let mut have_image = false;
    let mut formats = Vec::new();
    for (_, id, kind, mut format) in candidates {
        if remaining == 0 {
            break;
        }
        if have_image && kind == Kind::Image {
            continue;
        }
        let Some(data) = read(id, remaining) else {
            continue;
        };
        if kind == Kind::Text {
            let Some(text) = text_bytes(&data) else {
                continue;
            };
            format = Format::text(&utf16(text));
        } else {
            format.data = data;
        }
        if format.data.len() > remaining || !valid(&format) {
            continue;
        }
        remaining -= format.data.len();
        have_image |= kind == Kind::Image;
        formats.push(format);
    }
    formats
}

// GlobalSize can include padding or stale bytes. Only an aligned UTF-16
// terminator ends the value; a zero high byte alone does not.
fn text_bytes(data: &[u8]) -> Option<&[u8]> {
    let n = data.chunks_exact(2).position(|w| w == [0, 0])?;
    (n > 0).then(|| &data[..2 * n])
}

pub(super) fn valid(format: &Format) -> bool {
    let data = &format.data;
    if data.is_empty() || data.len() > MAX_BYTES {
        return false;
    }
    match format.name.to_ascii_lowercase().as_str() {
        "cf_unicodetext" => text_bytes(data).is_some_and(|text| text.len() + 2 == data.len()),
        "cf_hdrop" => valid_drop(data),
        "cf_dib" => valid_dib(data, false),
        "cf_dibv5" => valid_dib(data, true),
        "cf_wave" => valid_wave(data),
        "png" | "png format" | "image/png" => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        "gif" | "gif format" | "image/gif" => {
            data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")
        }
        _ => true,
    }
}

// Callers check the enclosing fixed-size header before reading a field.
fn dword(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn valid_drop(data: &[u8]) -> bool {
    if data.len() < 20 {
        return false;
    }
    let offset = dword(data, 0) as usize;
    let width = if dword(data, 16) != 0 { 2 } else { 1 };
    if offset < 20 || offset >= data.len() || !offset.is_multiple_of(width) {
        return false;
    }
    let mut units = data[offset..].chunks_exact(width);
    if !units
        .next()
        .is_some_and(|unit| unit.iter().any(|&b| b != 0))
    {
        return false;
    }
    let mut previous_nul = false;
    for unit in units {
        let nul = unit.iter().all(|&b| b == 0);
        if previous_nul && nul {
            return true;
        }
        previous_nul = nul;
    }
    false
}

// Accept packed RGB and bitfield DIBs only. Account for masks, palette and
// DWORD-aligned scanlines before passing imported bytes to the system.
fn valid_dib(data: &[u8], v5: bool) -> bool {
    if data.len() < 40 {
        return false;
    }
    let header = dword(data, 0) as usize;
    if !matches!(header, 40 | 52 | 56 | 108 | 124) || header > data.len() || (v5 && header != 124) {
        return false;
    }
    let width = dword(data, 4) as i32;
    let height = (dword(data, 8) as i32).unsigned_abs();
    let bits = u16::from_le_bytes([data[14], data[15]]);
    if width <= 0
        || height == 0
        || data[12..14] != [1, 0]
        || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32)
    {
        return false;
    }
    let masks = match dword(data, 16) {
        0 => 0,
        3 if matches!(bits, 16 | 32) => 12,
        6 if matches!(bits, 16 | 32) && header != 52 => 16,
        _ => return false,
    };
    let mut colors = dword(data, 32);
    if bits <= 8 {
        if colors > 1 << bits {
            return false;
        }
        if colors == 0 {
            colors = 1 << bits;
        }
    }
    let start = header as u64 + if header == 40 { masks } else { 0 } + 4 * u64::from(colors);
    let stride = (width as u64 * u64::from(bits)).div_ceil(32) * 4;
    let pixels = stride * u64::from(height);
    let declared = u64::from(dword(data, 20));
    let available = (data.len() as u64).saturating_sub(start);
    if pixels > available || (declared != 0 && !(pixels..=available).contains(&declared)) {
        return false;
    }
    if header == 124 && dword(data, 116) != 0 {
        let profile = u64::from(dword(data, 112));
        return profile >= start + pixels
            && profile + u64::from(dword(data, 116)) <= data.len() as u64;
    }
    true
}

fn valid_wave(data: &[u8]) -> bool {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return false;
    }
    let size = dword(data, 4) as usize;
    if !(4..=data.len() - 8).contains(&size) {
        return false;
    }
    let mut chunks = &data[12..8 + size];
    let (mut fmt, mut samples) = (false, false);
    while chunks.len() >= 8 {
        let len = dword(chunks, 4) as usize;
        if len > chunks.len() - 8 {
            return false;
        }
        match &chunks[..4] {
            b"fmt " => fmt = len >= 16,
            b"data" => samples = len > 0,
            _ => {}
        }
        chunks = &chunks[(8 + len + len % 2).min(chunks.len())..];
    }
    chunks.is_empty() && fmt && samples
}
