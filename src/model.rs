//! Portable clipboard data. No OS handles or database connections cross the worker boundary.
//! Standard names denote native Win32 bytes; other names are registered clipboard formats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    pub name: String,
    pub data: Vec<u8>,
}

impl Format {
    pub fn new(name: &str, data: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            data,
        }
    }
    pub fn text(value: &str) -> Self {
        Self::new(
            "CF_UNICODETEXT",
            value
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect(),
        )
    }
    pub fn files(paths: &[String]) -> Self {
        let mut data = vec![0u8; 20];
        data[0] = 20;
        data[16] = 1;
        for path in paths {
            data.extend(path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        data.extend([0, 0]);
        Self::new("CF_HDROP", data)
    }
    pub fn kind(&self) -> Kind {
        match self.name.to_ascii_lowercase().as_str() {
            "cf_unicodetext" => Kind::Text,
            "cf_hdrop" => Kind::File,
            "cf_dib" | "cf_dibv5" | "png" | "png format" | "gif" | "gif format" | "jfif" => {
                Kind::Image
            }
            "html format" | "text/html" => Kind::Html,
            "rich text format" | "text/rtf" => Kind::Rtf,
            "cf_wave" => Kind::Audio,
            name if name.starts_with("image/") => Kind::Image,
            name if name.starts_with("audio/") => Kind::Audio,
            _ => Kind::Custom,
        }
    }
    pub fn paths(&self) -> Vec<String> {
        if self.name != "CF_HDROP" || self.data.len() < 20 {
            return Vec::new();
        }
        let offset = u32::from_le_bytes(self.data[..4].try_into().unwrap()) as usize;
        if offset < 20 || offset >= self.data.len() {
            return Vec::new();
        }
        let bytes = &self.data[offset..];
        let paths = if self.data[16..20] != [0; 4] {
            utf16(bytes)
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        };
        paths
            .split('\0')
            .take_while(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }
}

pub fn utf16(bytes: &[u8]) -> String {
    let words = bytes
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]));
    char::decode_utf16(words)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i64)]
pub enum Kind {
    #[default]
    Text = 1,
    Link,
    Image,
    Audio,
    File,
    Rtf,
    Html,
    Custom,
}
impl Kind {
    pub const ALL: [Self; 8] = [
        Self::Text,
        Self::Link,
        Self::Image,
        Self::Audio,
        Self::File,
        Self::Rtf,
        Self::Html,
        Self::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "文本",
            Self::Link => "链接",
            Self::Image => "图片",
            Self::Audio => "音频",
            Self::File => "文件",
            Self::Rtf => "RTF",
            Self::Html => "HTML",
            Self::Custom => "自定义",
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Clip {
    pub title: String,
    pub source: String,
    pub formats: Vec<Format>,
}
impl Clip {
    pub fn text(value: &str) -> Self {
        Self {
            formats: vec![Format::text(value)],
            ..Default::default()
        }
    }
    pub fn plain(&self) -> Option<String> {
        let data = &self
            .formats
            .iter()
            .find(|f| f.name == "CF_UNICODETEXT")?
            .data;
        let mut text = utf16(data);
        if let Some(n) = text.find('\0') {
            text.truncate(n);
        }
        Some(text)
    }
    pub fn paths(&self) -> Vec<String> {
        self.formats
            .iter()
            .find(|f| f.name == "CF_HDROP")
            .map(Format::paths)
            .unwrap_or_default()
    }
    // Type detection and list summaries shouldn't transcode a multi-megabyte body.
    fn prefix(&self, limit: usize) -> Option<String> {
        let bytes = &self
            .formats
            .iter()
            .find(|f| f.name == "CF_UNICODETEXT")?
            .data;
        let words = bytes
            .chunks_exact(2)
            .map(|w| u16::from_le_bytes([w[0], w[1]]))
            .take_while(|&v| v != 0);
        Some(
            char::decode_utf16(words)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .skip_while(|c| c.is_whitespace())
                .take(limit)
                .collect(),
        )
    }
    pub fn preview_text(&self) -> String {
        if let Some(text) = self.plain() {
            return text;
        }
        let paths = self.paths();
        if !paths.is_empty() {
            return paths.join("\r\n");
        }
        if let Some(f) = self
            .formats
            .iter()
            .find(|f| matches!(f.kind(), Kind::Rtf | Kind::Html))
        {
            return String::from_utf8_lossy(&f.data)
                .trim_end_matches('\0')
                .to_owned();
        }
        self.formats
            .iter()
            .map(|f| format!("{}   ·   {} 字节", f.name, f.data.len()))
            .collect::<Vec<_>>()
            .join("\r\n")
    }
    pub fn kind(&self) -> Kind {
        let has = |k| self.formats.iter().any(|f| f.kind() == k);
        if has(Kind::Audio) {
            return Kind::Audio;
        }
        if has(Kind::Image) {
            return Kind::Image;
        }
        if let Some(s) = self.prefix(8) {
            let start = s.to_ascii_lowercase();
            if start.starts_with("https://") || start.starts_with("http://") {
                return Kind::Link;
            }
            return Kind::Text;
        }
        [Kind::File, Kind::Html, Kind::Rtf]
            .into_iter()
            .find(|&k| has(k))
            .unwrap_or(Kind::Custom)
    }
    pub fn size(&self) -> usize {
        self.formats.iter().map(|f| f.data.len()).sum()
    }
    pub fn summary(&self) -> String {
        let s = if !self.title.trim().is_empty() {
            self.title.trim().chars().take(240).collect()
        } else if let Some(text) = self.prefix(240) {
            text
        } else if let Some(path) = self.paths().first() {
            path.clone()
        } else if matches!(self.kind(), Kind::Html | Kind::Rtf) {
            self.formats
                .iter()
                .find(|f| matches!(f.kind(), Kind::Html | Kind::Rtf))
                .map(|f| String::from_utf8_lossy(&f.data[..f.data.len().min(960)]).into_owned())
                .unwrap_or_default()
        } else {
            self.kind().label().into()
        };
        if s.trim().is_empty() {
            return "空白文本".into();
        }
        s.trim()
            .chars()
            .take(240)
            .filter(|&c| c != '\r')
            .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
            .collect()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub gif: bool,
}

/// Time values are Unix seconds. Queries use [since, until).
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub id: i64,
    pub image: Option<ImageInfo>,
    pub title: String,
    pub source: String,
    pub group: Option<i64>,
    pub pinned: bool,
    pub kind: Kind,
    pub created: i64,
    pub pasted: Option<i64>,
    pub count: i64,
    pub bytes: i64,
}
#[derive(Clone, Debug, Default)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub count: i64,
}
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub total: usize,
    pub copies: i64,
    pub bytes: i64,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Recent,
    Oldest,
    Pasted,
    Count,
    Name,
    Size,
}
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub search: String,
    pub group: Option<i64>,
    pub pinned: bool,
    pub kind: Option<Kind>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub sort: Sort,
}
#[derive(Debug, Clone)]
pub struct CaptureOptions {
    pub text: bool,
    pub rtf: bool,
    pub html: bool,
    pub image: bool,
    pub files: bool,
    pub custom: bool,
    pub max_bytes: usize,
    pub excluded: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_and_files_round_trip() {
        let names = vec![r"C:\图\🍉.png".to_owned(), r"D:\文档.txt".to_owned()];
        assert_eq!(Format::files(&names).paths(), names);
        assert_eq!(
            Clip::text("🍉 文本\r\n").plain().as_deref(),
            Some("🍉 文本\r\n")
        );
        assert_eq!(Clip::text("hTTps://example.org").kind(), Kind::Link);
        assert_eq!(Clip::text("  \t　\nHTTPS://example.org").kind(), Kind::Link);
        assert_eq!(Clip::text(" \t").summary(), "空白文本");
        assert_eq!(
            Clip {
                formats: vec![Format::new("HTML Format", b"abc\0".to_vec())],
                ..Default::default()
            }
            .preview_text(),
            "abc"
        );
    }
}
