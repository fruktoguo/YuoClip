use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
use yuoclip::model::CaptureOptions;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: u32,
}
impl Default for Hotkey {
    fn default() -> Self {
        Self {
            modifiers: 2,
            key: 0xc0,
        }
    }
}
impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (flag, label) in [(2, "Ctrl"), (1, "Alt"), (4, "Shift"), (8, "Win")] {
            if self.modifiers & flag != 0 {
                write!(f, "{label} + ")?;
            }
        }
        match self.key {
            0x30..=0x39 | 0x41..=0x5a => write!(f, "{}", self.key as u8 as char),
            0x70..=0x87 => write!(f, "F{}", self.key - 0x6f),
            0xc0 => f.write_str("`"),
            0x20 => f.write_str("空格"),
            k => write!(f, "VK {k:02X}"),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: usize,
    pub accent: usize,
    pub narrow: bool,
    pub acrylic: bool,
    pub hotkey: Hotkey,
    pub group_keys: BTreeMap<i64, Hotkey>,
    pub direct: bool,
    pub bump: bool,
    pub hover_actions: bool,
    pub capture: [bool; 6],
    pub max_mb: usize,
    pub max_history: usize,
    pub exclude: Vec<String>,
    pub sizes: [(i32, i32); 2],
}
impl Default for Config {
    fn default() -> Self {
        Self {
            theme: 0,
            accent: 0,
            narrow: false,
            acrylic: true,
            hotkey: Hotkey::default(),
            group_keys: BTreeMap::new(),
            direct: true,
            bump: false,
            hover_actions: false,
            capture: [true; 6],
            max_mb: 16,
            max_history: 5000,
            exclude: vec![],
            sizes: [(1170, 760), (680, 520)],
        }
    }
}
impl Config {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("preferences.json");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        let mut s: Self = serde_json::from_slice(&std::fs::read(path)?)
            .context("无法读取 preferences.json，原文件保留")?;
        s.theme = s.theme.min(2);
        s.accent = s.accent.min(4);
        s.max_mb = s.max_mb.clamp(1, 128);
        for (w, h) in &mut s.sizes {
            *w = (*w).clamp(360, 8192);
            *h = (*h).clamp(330, 8192);
        }
        Ok(s)
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(file.as_file_mut(), self)?;
        file.persist(dir.join("preferences.json"))?;
        Ok(())
    }
    pub fn options(&self) -> CaptureOptions {
        let [text, rtf, html, image, files, custom] = self.capture;
        CaptureOptions {
            text,
            rtf,
            html,
            image,
            files,
            custom,
            max_bytes: self.max_mb * 1024 * 1024,
            excluded: self.exclude.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_roundtrip_and_replacement() {
        let t = tempfile::tempdir().unwrap();
        let mut c = Config::load(t.path()).unwrap();
        c.save(t.path()).unwrap();
        c.group_keys.insert(
            24,
            Hotkey {
                key: 0x41,
                modifiers: 3,
            },
        );
        c.capture[0] = false;
        c.save(t.path()).unwrap();
        let c = Config::load(t.path()).unwrap();
        assert!(!c.options().text);
        assert_eq!(c.group_keys[&24].to_string(), "Ctrl + Alt + A");
    }
}
