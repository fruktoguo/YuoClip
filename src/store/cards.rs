//! Read just the image headers on the list worker. Full payloads are only
//! requested on the decoder thread, one representation at a time.
use super::*;
use crate::media::{self, Frame};

fn header(name: &str, bytes: &[u8]) -> Option<ImageInfo> {
    let gif = bytes.starts_with(b"GIF8");
    let (width, height) = if gif && bytes.len() >= 10 {
        (
            u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32,
            u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32,
        )
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() >= 24 {
        (
            u32::from_be_bytes(bytes[16..20].try_into().ok()?),
            u32::from_be_bytes(bytes[20..24].try_into().ok()?),
        )
    } else if (name.eq_ignore_ascii_case("CF_DIB") || name.eq_ignore_ascii_case("CF_DIBV5"))
        && bytes.len() >= 12
    {
        (
            u32::from_le_bytes(bytes[4..8].try_into().ok()?),
            i32::from_le_bytes(bytes[8..12].try_into().ok()?).unsigned_abs(),
        )
    } else {
        return None;
    };
    (width > 0 && height > 0).then_some(ImageInfo { width, height, gif })
}

fn images(db: &Connection, id: i64) -> Result<Vec<(i64, String)>> {
    let mut stmt = db.prepare_cached("SELECT id,name FROM formats WHERE clip_id=? ORDER BY id")?;
    let mut rows = stmt.query([id])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if Format::new(&name, vec![]).kind() == Kind::Image {
            ensure!(result.len() < MAX_FORMATS, "图片格式过多");
            result.push((row.get(0)?, name));
        }
    }
    result.sort_by_key(|(_, name)| match name.to_ascii_lowercase().as_str() {
        "gif" | "gif format" | "image/gif" => 0,
        "png" | "png format" | "image/png" => 1,
        "cf_dibv5" => 2,
        _ => 3,
    });
    Ok(result)
}

impl Store {
    pub fn card_page(
        &mut self,
        query: &Query,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<Row>, Stats)> {
        let (mut rows, stats) = self.page(query, offset, limit)?;
        let db = self.db.transaction()?;
        for row in &mut rows {
            if row.kind == Kind::Image {
                for (id, name) in images(&db, row.id)? {
                    let mut bytes = [0; 32];
                    let blob = db.blob_open("main", "formats", "data", id, true)?;
                    let n = blob.read_at(&mut bytes, 0)?;
                    if let Some(info) = header(&name, &bytes[..n]) {
                        row.image = Some(info);
                        break;
                    }
                }
            } else if row.title.contains(' ') && !row.title.contains('\n') {
                // Older summaries flattened line breaks. Recover just the first
                // 240 characters, without reading the searchable body.
                if let Ok(title) = db.blob_open("main", "documents", "title", row.id, true) {
                    let mut prefix = [0; 960];
                    let n = title.read_at(&mut prefix, 0)?;
                    if prefix[..n].contains(&b'\n') {
                        row.title = String::from_utf8_lossy(&prefix[..n])
                            .trim()
                            .chars()
                            .filter(|&ch| ch != '\r')
                            .take(240)
                            .collect();
                    }
                }
            }
        }
        Ok((rows, stats))
    }

    pub fn picture(&mut self, id: i64, full: bool) -> Result<Vec<Frame>> {
        let db = self.db.transaction()?;
        let mut error = anyhow::anyhow!("没有内嵌图片");
        let mut remaining = MAX_BYTES;
        for (id, name) in images(&db, id)? {
            let blob = db.blob_open("main", "formats", "data", id, true)?;
            ensure!(blob.len() <= remaining, "图片数据过大");
            remaining -= blob.len();
            let mut data = vec![0; blob.len()];
            blob.read_at_exact(&mut data, 0)?;
            let clip = Clip {
                formats: vec![Format { name, data }],
                ..Default::default()
            };
            match media::preview(&clip, if full { 1600 } else { 360 }, full) {
                Ok(frames) => return Ok(frames),
                Err(e) => error = e,
            }
        }
        Err(error)
    }
}
