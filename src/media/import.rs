use super::{MAX_EDGE, MAX_INPUT, decode};
use crate::model::{Clip, Format, utf16};
use anyhow::{Context, Result, ensure};
use image::ImageFormat;
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

const TEXT_LIMIT: usize = 2 * 1024 * 1024;
const TEXT: &[&str] = &[
    "txt", "md", "json", "xml", "cs", "py", "js", "ts", "html", "css", "log", "ini", "yaml", "yml",
    "sql", "sh", "bat", "ps1",
];
const AUDIO: &[&str] = &["mp3", "wav", "ogg", "flac", "m4a", "aac", "wma"];

#[cfg(windows)]
fn check_drive(path: &Path) -> Result<()> {
    use std::path::Prefix;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    let drive = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some(d),
            _ => None,
        },
        _ => None,
    }
    .context("只支持本地磁盘路径")?;
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: root is a NUL-terminated UTF-16 drive root valid for the call.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    // Removable, fixed, optical or RAM disk; exclude mapped network drives.
    ensure!(matches!(kind, 2 | 3 | 5 | 6), "只支持本地磁盘路径");
    Ok(())
}

fn local_metadata(path: &Path) -> Result<fs::Metadata> {
    #[cfg(windows)]
    check_drive(path)?;
    // Inspect parents first: even a local drive may contain a link to a share.
    let mut current = PathBuf::new();
    let mut metadata = None;
    for part in path.components() {
        current.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let item = fs::symlink_metadata(&current)?;
        ensure!(!item.is_symlink(), "不导入链接路径");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
                FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
            };
            let excluded = FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
            ensure!(
                item.file_attributes() & excluded == 0,
                "不导入重解析点或脱机文件"
            );
        }
        metadata = Some(item);
    }
    metadata.context("无效的文件路径")
}

fn read_limited(path: &Path, len: u64, limit: usize) -> Result<Vec<u8>> {
    ensure!(len <= limit as u64, "文件超过导入大小限制");
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    // The file may have grown since the metadata check.
    let mut data = Vec::with_capacity(len as usize);
    options
        .open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= limit, "文件超过导入大小限制");
    Ok(data)
}

fn text_contents(mut data: Vec<u8>) -> Result<String> {
    let value = if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        ensure!(data.len().is_multiple_of(2), "UTF-16 文本不完整");
        if data[0] == 0xfe {
            for word in data[2..].chunks_exact_mut(2) {
                word.swap(0, 1);
            }
        }
        utf16(&data[2..])
    } else {
        let text = std::str::from_utf8(&data).context("文件不是 UTF-8 或带 BOM 的 UTF-16 文本")?;
        text.strip_prefix('\u{feff}').unwrap_or(text).to_owned()
    };
    ensure!(!value.contains('\0'), "文本中含有空字符");
    Ok(value)
}

/// Import a single explicit local drop. The limit includes CF_HDROP and any
/// embedded formats, not the size of files referenced by path alone.
pub fn dropped(path: &Path, max_bytes: usize) -> Result<Clip> {
    let max_bytes = max_bytes.min(MAX_INPUT);
    let path = std::path::absolute(path)?;
    let full = path.to_str().context("文件路径不是有效的 Unicode")?;
    let files = Format::files(&[full.to_owned()]);
    let budget = max_bytes
        .checked_sub(files.data.len())
        .context("文件路径超过导入大小限制")?;
    let metadata = local_metadata(&path)?;
    ensure!(metadata.is_file() || metadata.is_dir(), "不支持的文件类型");
    let mut clip = Clip {
        title: path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(full)
            .into(),
        source: "文件导入".into(),
        formats: vec![files],
    };
    if metadata.is_dir() {
        return Ok(clip);
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let len = metadata.len();
    let embedded = if AUDIO.contains(&ext.as_str()) {
        Format::new(&format!("audio/{ext}"), full.as_bytes().to_vec())
    } else if ImageFormat::from_extension(&ext).is_some_and(|f| f.reading_enabled()) {
        let data = read_limited(&path, len, budget)?;
        let codec = image::guess_format(&data)?;
        let name = if codec == ImageFormat::Png {
            "PNG"
        } else {
            codec.to_mime_type()
        };
        let format = Format::new(name, data);
        // Check the first frame, but keep the original compressed bytes and animation.
        decode(&format, MAX_EDGE, false)?;
        format
    } else if TEXT.contains(&ext.as_str()) && len < TEXT_LIMIT as u64 {
        let data = read_limited(&path, len, max_bytes.min(TEXT_LIMIT - 1))?;
        let text = text_contents(data)?;
        // An empty CF_UNICODETEXT fails clipboard validation. Keep the file
        // reference just as for other files without embeddable content.
        if text.is_empty() {
            return Ok(clip);
        }
        let summary: String = text.chars().take(60).collect();
        clip.title.push_str(&format!(
            " ({})",
            summary.replace("\r\n", " ").replace(['\r', '\n'], " ")
        ));
        Format::text(&text)
    } else {
        return Ok(clip);
    };
    ensure!(embedded.data.len() <= budget, "内容超过导入大小限制");
    // Advertise the richer content before the file fallback, as in YuoClip.
    clip.formats.insert(0, embedded);
    Ok(clip)
}
