//! One connection, owned by the clipboard worker. A page of history needs only
//! `clips`; the full description/search text and native bytes live separately.
use crate::model::*;
use anyhow::{Context, Result, ensure};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Params, params, params_from_iter, types::Value,
};
use std::{path::Path, time::Duration};

mod backup;
mod cards;
#[cfg(test)]
mod tests;

const APP_ID: i32 = i32::from_be_bytes(*b"YCRS");
const VERSION: i32 = 1;
// Keep stored clips (including unions of formats) within the clipboard
// worker's publishing limits, even if the data came from a backup.
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_FORMATS: usize = 256;
const SCHEMA: &str = "
    CREATE TABLE groups(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK(length(name) > 0)
    ) STRICT;
    CREATE TABLE clips(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        digest BLOB NOT NULL UNIQUE,
        group_id INTEGER REFERENCES groups(id) ON DELETE SET NULL,
        pinned INTEGER NOT NULL CHECK(pinned IN (0,1)),
        created INTEGER NOT NULL,
        pasted INTEGER,
        copies INTEGER NOT NULL CHECK(copies > 0),
        position INTEGER NOT NULL UNIQUE,
        summary TEXT NOT NULL,
        source TEXT NOT NULL,
        kind INTEGER NOT NULL,
        bytes INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX by_recent ON clips(pinned DESC, position DESC);
    CREATE INDEX by_group ON clips(group_id, pinned DESC, position DESC);
    CREATE INDEX by_kind ON clips(kind, pinned DESC, position DESC);
    CREATE INDEX by_created ON clips(created);
    CREATE TABLE documents(
        clip_id INTEGER PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        searchable TEXT NOT NULL
    ) STRICT;
    CREATE TABLE formats(
        id INTEGER PRIMARY KEY,
        clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
        name TEXT NOT NULL COLLATE NOCASE,
        data BLOB NOT NULL,
        UNIQUE(clip_id, name)
    ) STRICT;
    CREATE INDEX by_clip ON formats(clip_id);
";

pub struct Store {
    db: Connection,
}

struct History {
    group: Option<i64>,
    pinned: bool,
    // None means a live copy, not an import.
    created: Option<i64>,
    pasted: Option<i64>,
    count: i64,
}

fn identity(db: &Connection) -> Result<(i32, i32)> {
    let app = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok((app, version))
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        match identity(&db)? {
            (APP_ID, VERSION) => {}
            (0, 0) if !db.prepare("SELECT 1 FROM sqlite_schema")?.exists([])? => {
                let tx = db.transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "application_id", APP_ID)?;
                tx.pragma_update(None, "user_version", VERSION)?;
                tx.commit()?;
            }
            _ => anyhow::bail!("不是受支持的 YuoClip 数据库"),
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        db.set_prepared_statement_cache_capacity(32);
        Ok(Self { db })
    }

    pub fn insert(&mut self, clip: &Clip, group: Option<i64>, max: usize) -> Result<i64> {
        let tx = self.db.transaction()?;
        let history = History {
            group,
            pinned: false,
            created: None,
            pasted: None,
            count: 1,
        };
        let id = merge(&tx, clip, history)?;
        // Protected rows neither count toward the cap nor participate in eviction.
        if max > 0
            && let Ok(cap) = i64::try_from(max)
        {
            tx.prepare_cached(
                "DELETE FROM clips WHERE id IN (
                    SELECT id FROM clips WHERE group_id IS NULL AND pinned=0
                    ORDER BY position DESC LIMIT -1 OFFSET ?
                )",
            )?
            .execute([cap])?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn get(&mut self, id: i64) -> Result<Clip> {
        // The preview and clipboard workers can read while history is being edited.
        let snapshot = self.db.transaction()?;
        load(&snapshot, id)
    }

    /// One-time, lossless history copy into a fresh database. Ordinary capture
    /// and merge imports still deduplicate by their canonical 32-byte key.
    pub fn copy_history_row(&mut self, clip: &Clip, row: &Row) -> Result<()> {
        let tx = self.db.transaction()?;
        let base = digest(clip)?;
        let mut key = base.to_vec();
        if find(&tx, &base)?.is_some() {
            // Different legacy records may have the same text, but different
            // descriptions, group membership, or companion formats.
            key.extend_from_slice(&row.id.to_be_bytes());
        }
        let history = History {
            group: row.group,
            pinned: row.pinned,
            created: Some(row.created),
            pasted: row.pasted,
            count: row.count,
        };
        merge_key(&tx, clip, history, &key)?;
        tx.commit()?;
        Ok(())
    }

    pub fn edit(&mut self, id: i64, title: &str, body: Option<&str>) -> Result<()> {
        let tx = self.db.transaction()?;
        let mut clip = load(&tx, id)?;
        clip.title = title.into();
        if let Some(text) = body
            && clip.plain().as_deref() != Some(text)
        {
            ensure!(!text.contains('\0'), "正文不能包含空字符");
            clip.formats.retain(|f| {
                !matches!(f.kind(), Kind::Text | Kind::Html | Kind::Rtf)
                    && !matches!(
                        f.name.to_ascii_lowercase().as_str(),
                        "cf_text"
                            | "cf_oemtext"
                            | "text/plain"
                            | "rich text format without objects"
                    )
            });
            clip.formats.insert(0, Format::text(text));
            let key = digest(&clip)?;
            // Never use REPLACE: a collision with another clip must not delete it.
            ensure!(
                find(&tx, &key)?.is_none_or(|other| other == id),
                "已有相同正文的条目，未修改"
            );
            tx.execute("UPDATE clips SET digest=? WHERE id=?", (key, id))?;
            tx.execute("DELETE FROM formats WHERE clip_id=?", [id])?;
            write_formats(&tx, id, &clip.formats, false)?;
        }
        refresh(&tx, id, &clip)?;
        tx.commit()?;
        Ok(())
    }

    pub fn list(&mut self, q: &Query, offset: usize, limit: usize) -> Result<(Vec<Row>, usize)> {
        let (rows, stats) = self.page(q, offset, limit)?;
        Ok((rows, stats.total))
    }

    pub fn page(&mut self, q: &Query, offset: usize, limit: usize) -> Result<(Vec<Row>, Stats)> {
        let mut from = String::from(" FROM clips c");
        let mut filters = Vec::new();
        let mut values = Vec::<Value>::new();
        if !q.search.is_empty() {
            from.push_str(" JOIN documents d ON d.clip_id=c.id");
            filters.push("instr(d.searchable, ?) > 0");
            values.push(q.search.to_lowercase().into());
        }
        if q.pinned {
            filters.push("c.pinned=1");
        }
        for (condition, value) in [
            ("c.group_id=?", q.group),
            ("c.kind=?", q.kind.map(|k| k as i64)),
            ("c.created>=?", q.since),
            ("c.created<?", q.until),
        ] {
            if let Some(v) = value {
                filters.push(condition);
                values.push(v.into());
            }
        }
        if !filters.is_empty() {
            from.push_str(" WHERE ");
            from.push_str(&filters.join(" AND "));
        }
        let snapshot = self.db.transaction()?;
        let (total, copies, bytes): (i64, i64, i64) = snapshot
            .prepare_cached(&format!(
                "SELECT count(*),coalesce(sum(c.copies),0),coalesce(sum(c.bytes),0){from}"
            ))?
            .query_row(params_from_iter(&values), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        let total = usize::try_from(total)?;
        let stats = Stats {
            total,
            copies,
            bytes,
        };
        if offset >= total || limit == 0 {
            return Ok((Vec::new(), stats));
        }
        let sort = match q.sort {
            Sort::Recent => "position DESC",
            Sort::Oldest => "position ASC",
            Sort::Pasted => "pasted DESC, position DESC",
            Sort::Count => "copies DESC, position DESC",
            Sort::Name => "summary COLLATE NOCASE, position DESC",
            Sort::Size => "bytes DESC, position DESC",
        };
        let sql = format!(
            "SELECT c.id,summary,source,group_id,pinned,kind,created,pasted,copies,bytes{from}
             ORDER BY pinned DESC, {sort} LIMIT ? OFFSET ?"
        );
        values.push((limit.min(total - offset) as i64).into());
        values.push((offset as i64).into());
        let mut stmt = snapshot.prepare_cached(&sql)?;
        let mut rows = stmt.query(params_from_iter(&values))?;
        let mut page = Vec::new();
        while let Some(r) = rows.next()? {
            let kind: i64 = r.get(5)?;
            page.push(Row {
                id: r.get(0)?,
                image: None,
                title: r.get(1)?,
                source: r.get(2)?,
                group: r.get(3)?,
                pinned: r.get(4)?,
                kind: Kind::ALL
                    .into_iter()
                    .find(|&k| k as i64 == kind)
                    .context("未知剪贴板类型")?,
                created: r.get(6)?,
                pasted: r.get(7)?,
                count: r.get(8)?,
                bytes: r.get(9)?,
            });
        }
        Ok((page, stats))
    }

    pub fn groups(&mut self) -> Result<Vec<Group>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT g.id,g.name,count(c.id) FROM groups g LEFT JOIN clips c ON c.group_id=g.id
             GROUP BY g.id ORDER BY g.id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Group {
                id: r.get(0)?,
                name: r.get(1)?,
                count: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_group(&mut self, name: &str) -> Result<i64> {
        self.db
            .execute("INSERT INTO groups(name) VALUES (?)", [name.trim()])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn rename_group(&mut self, id: i64, name: &str) -> Result<()> {
        self.db
            .execute("UPDATE groups SET name=? WHERE id=?", (name.trim(), id))?;
        Ok(())
    }

    pub fn remove_group(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM groups WHERE id=?", [id])?;
        Ok(())
    }

    fn batch<P: Params>(&mut self, ids: &[i64], sql: &str, args: impl Fn(i64) -> P) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut stmt = tx.prepare(sql)?;
            for &id in ids {
                stmt.execute(args(id))?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn move_to(&mut self, ids: &[i64], group: Option<i64>) -> Result<()> {
        self.batch(ids, "UPDATE clips SET group_id=? WHERE id=?", |id| {
            (group, id)
        })
    }

    pub fn pin(&mut self, ids: &[i64], on: bool) -> Result<()> {
        self.batch(ids, "UPDATE clips SET pinned=? WHERE id=?", |id| (on, id))
    }

    pub fn delete(&mut self, ids: &[i64]) -> Result<()> {
        self.batch(ids, "DELETE FROM clips WHERE id=?", |id| [id])
    }

    pub fn touch(&mut self, id: i64, bump: bool) -> Result<()> {
        self.db.execute(
            "UPDATE clips SET pasted=unixepoch(),
             position=CASE WHEN ? THEN (SELECT max(position)+1 FROM clips) ELSE position END
             WHERE id=?",
            (bump, id),
        )?;
        Ok(())
    }

    pub fn vacuum(&mut self) -> Result<()> {
        self.db.execute_batch("VACUUM")?;
        let busy: bool = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        ensure!(!busy, "数据库忙，未能收缩 WAL");
        Ok(())
    }

    pub fn clear(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch("DELETE FROM clips; DELETE FROM groups;")?;
        tx.commit()?;
        Ok(())
    }
}

// As in YuoClip, extra representations (e.g. RTF alongside Unicode) do not
// change the canonical identity. File order and Win32 padding are irrelevant.
fn digest(clip: &Clip) -> Result<[u8; 32]> {
    ensure!(
        clip.formats.len() <= MAX_FORMATS && clip.size() <= MAX_BYTES,
        "条目过大或格式过多"
    );
    let format = clip
        .formats
        .iter()
        .min_by_key(|f| {
            let priority = match f.kind() {
                Kind::Text => 0,
                Kind::File => 1,
                Kind::Image | Kind::Audio => 2,
                Kind::Html => 3,
                Kind::Rtf => 4,
                _ => 5,
            };
            (priority, f.name.to_ascii_lowercase())
        })
        .context("条目没有剪贴板格式")?;
    let mut hash = blake3::Hasher::new();
    hash.update(format.name.to_ascii_lowercase().as_bytes())
        .update(&[0]);
    let mut paths = format.paths();
    if !paths.is_empty() {
        paths.sort_unstable();
        for path in paths {
            hash.update(path.as_bytes()).update(&[0]);
        }
    } else if format.kind() == Kind::Text {
        let bytes = &format.data;
        let end = bytes
            .chunks_exact(2)
            .position(|p| p == [0, 0])
            .map_or(bytes.len(), |n| n * 2);
        hash.update(&bytes[..end]);
    } else {
        hash.update(&format.data);
    }
    Ok(*hash.finalize().as_bytes())
}

fn find(db: &Connection, digest: &[u8]) -> Result<Option<i64>> {
    Ok(db
        .prepare_cached("SELECT id FROM clips WHERE digest=?")?
        .query_row([digest], |r| r.get(0))
        .optional()?)
}

fn load(db: &Connection, id: i64) -> Result<Clip> {
    let (title, source) = db
        .prepare_cached(
            "SELECT d.title,c.source FROM clips c JOIN documents d ON d.clip_id=c.id WHERE c.id=?",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut stmt =
        db.prepare_cached("SELECT name,data FROM formats WHERE clip_id=? ORDER BY id")?;
    let mut rows = stmt.query([id])?;
    let mut formats = Vec::new();
    let mut remaining = MAX_BYTES;
    while let Some(row) = rows.next()? {
        let data = row.get_ref(1)?.as_blob()?;
        ensure!(
            formats.len() < MAX_FORMATS && data.len() <= remaining,
            "条目过大或格式过多"
        );
        remaining -= data.len();
        let name = row.get_ref(0)?.as_str()?;
        validate_name(name)?;
        formats.push(Format::new(name, data.to_vec()));
    }
    ensure!(!formats.is_empty(), "条目缺少剪贴板数据");
    Ok(Clip {
        title,
        source,
        formats,
    })
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty() && !name.contains('\0') && name.encode_utf16().take(256).count() <= 255,
        "剪贴板格式名无效"
    );
    Ok(())
}

fn write_formats(db: &Connection, id: i64, formats: &[Format], merging: bool) -> Result<bool> {
    let mut insert = db.prepare_cached("INSERT INTO formats(clip_id,name,data) VALUES (?,?,?)")?;
    let mut exists = db.prepare_cached("SELECT 1 FROM formats WHERE clip_id=? AND name=?")?;
    let mut changed = false;
    for f in formats {
        validate_name(&f.name)?;
        // A repeated large bitmap does not have to be read or rebound.
        if merging && exists.exists((id, &f.name))? {
            continue;
        }
        insert.execute((id, &f.name, &f.data))?;
        changed = true;
    }
    Ok(changed)
}

fn document(db: &Connection, id: i64, clip: &Clip) -> Result<()> {
    // SQLite's built-in lower() only folds ASCII. Fold both sides in Rust and
    // use instr instead of LIKE so '%' and '_' are literal characters.
    let mut fields = vec![clip.title.to_lowercase(), clip.source.to_lowercase()];
    if let Some(text) = clip.plain() {
        fields.push(text.to_lowercase());
    } else {
        for f in &clip.formats {
            if matches!(f.kind(), Kind::Rtf | Kind::Html) {
                fields.push(String::from_utf8_lossy(&f.data).to_lowercase());
            }
        }
    }
    fields.extend(clip.paths().into_iter().map(|path| path.to_lowercase()));
    db.prepare_cached(
        "INSERT INTO documents(clip_id,title,searchable) VALUES (?,?,?)
         ON CONFLICT(clip_id) DO UPDATE SET title=excluded.title,searchable=excluded.searchable",
    )?
    .execute((id, &clip.title, fields.join("\0")))?;
    Ok(())
}

fn refresh(db: &Connection, id: i64, clip: &Clip) -> Result<()> {
    db.prepare_cached("UPDATE clips SET summary=?,source=?,kind=?,bytes=? WHERE id=?")?
        .execute((
            clip.summary(),
            &clip.source,
            clip.kind() as i64,
            clip.size() as i64,
            id,
        ))?;
    document(db, id, clip)
}

// Called within the same transaction for captures, Rust backups and legacy data.
fn merge(db: &Connection, clip: &Clip, h: History) -> Result<i64> {
    let key = digest(clip)?;
    merge_key(db, clip, h, &key)
}

fn merge_key(db: &Connection, clip: &Clip, h: History, key: &[u8]) -> Result<i64> {
    if let Some(id) = find(db, key)? {
        db.prepare_cached(
            "UPDATE clips SET group_id=coalesce(group_id,?1), pinned=pinned OR ?2,
             copies=copies+?3, pasted=CASE WHEN pasted IS NULL OR pasted<?4 THEN ?4 ELSE pasted END,
             position=CASE WHEN ?5 THEN (SELECT max(position)+1 FROM clips) ELSE position END
             WHERE id=?6",
        )?
        .execute(params![
            h.group,
            h.pinned,
            h.count,
            h.pasted,
            h.created.is_none(),
            id
        ])?;
        // Fill missing details from a richer copy without replacing local edits.
        // Avoid reloading unchanged blobs on the common repeat-copy path.
        if write_formats(db, id, &clip.formats, true)?
            || db
                .prepare_cached(
                    "SELECT 1 FROM clips c JOIN documents d ON d.clip_id=c.id
                 WHERE c.id=? AND ((?<>'' AND d.title='') OR (?<>'' AND c.source=''))",
                )?
                .exists((id, &clip.title, &clip.source))?
        {
            let mut merged = load(db, id)?;
            if merged.title.is_empty() {
                merged.title.clone_from(&clip.title);
            }
            if merged.source.is_empty() {
                merged.source.clone_from(&clip.source);
            }
            refresh(db, id, &merged)?;
        }
        return Ok(id);
    }
    db.prepare_cached(
        "INSERT INTO clips(digest,group_id,pinned,created,pasted,copies,position,summary,source,kind,bytes)
         VALUES (?,?,?,coalesce(?,unixepoch()),?,?,(SELECT coalesce(max(position),0)+1 FROM clips),?,?,?,?)",
    )?.execute(params![
        key, h.group, h.pinned, h.created, h.pasted, h.count,
        clip.summary(), clip.source, clip.kind() as i64, clip.size() as i64
    ])?;
    let id = db.last_insert_rowid();
    document(db, id, clip)?;
    write_formats(db, id, &clip.formats, false)?;
    Ok(id)
}
