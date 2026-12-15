use super::*;
use rusqlite::{
    backup::{Backup, StepResult},
    config::DbConfig,
    limits::Limit,
};
use std::collections::HashMap;

// Mark finished snapshots separately: neither live databases nor the old
// YuoClip/Ditto schemas should be accepted as a Rust backup.
const BACKUP_ID: i32 = i32::from_be_bytes(*b"YCRB");

fn snapshot(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, (MAX_BYTES + 1024 * 1024) as i32)?;
    ensure!(
        identity(&db)? == (BACKUP_ID, VERSION),
        "不是受支持的 YuoClip 备份"
    );
    Ok(db)
}

fn group_named(db: &Connection, name: &str) -> Result<i64> {
    let name = name.trim();
    if let Some(id) = db
        .prepare_cached("SELECT id FROM groups WHERE name=?")?
        .query_row([name], |row| row.get(0))
        .optional()?
    {
        return Ok(id);
    }
    db.prepare_cached("INSERT INTO groups(name) VALUES (?)")?
        .execute([name])?;
    Ok(db.last_insert_rowid())
}

impl Store {
    pub fn backup(&mut self, path: &Path) -> Result<()> {
        // In particular, never allow a Save As dialog to replace the live DB.
        let replace = path.try_exists()?;
        if replace && path.metadata()?.len() != 0 {
            snapshot(path).context("只能覆盖已有的 YuoClip 备份")?;
        }
        let parent = path.parent().context("无效的备份路径")?;
        std::fs::create_dir_all(parent)?;
        let tmp = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
        {
            let mut dst = Connection::open(&tmp)?;
            // SQLite's backup API includes committed pages still in the source WAL.
            let result = Backup::new(&self.db, &mut dst)?.step(-1)?;
            ensure!(matches!(result, StepResult::Done), "数据库忙，备份未完成");
            dst.execute_batch("PRAGMA journal_mode=DELETE")?;
            dst.pragma_update(None, "application_id", BACKUP_ID)?;
            dst.close().map_err(|(_, e)| e)?;
        }
        if replace {
            tmp.persist(path)?;
        } else {
            tmp.persist_noclobber(path)?;
        }
        Ok(())
    }

    pub fn import(&mut self, path: &Path) -> Result<usize> {
        let mut src = snapshot(path)?;
        let src = src.transaction()?;
        let tx = self.db.transaction()?;
        // Map IDs by name, including empty groups. Only one clip's formats
        // are loaded at a time, irrespective of the backup's total size.
        let mut groups = HashMap::new();
        let mut names = src.prepare("SELECT id,name FROM groups ORDER BY id")?;
        let mut rows = names.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            groups.insert(row.get::<_, i64>(0)?, group_named(&tx, &name)?);
        }
        let mut stmt = src.prepare(
            "SELECT id,group_id,pinned,created,pasted,copies,digest FROM clips ORDER BY position",
        )?;
        let mut rows = stmt.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            let clip = load(&src, row.get(0)?)?;
            let key = row.get_ref(6)?.as_blob()?;
            ensure!(
                matches!(key.len(), 32 | 40) && key[..32] == digest(&clip)?,
                "备份内容校验失败"
            );
            let group = match row.get::<_, Option<i64>>(1)? {
                Some(id) => Some(*groups.get(&id).context("备份含有不存在的分组")?),
                None => None,
            };
            let history = History {
                group,
                pinned: row.get(2)?,
                created: Some(row.get(3)?),
                pasted: row.get(4)?,
                count: row.get(5)?,
            };
            merge_key(&tx, &clip, history, key)?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    pub fn import_legacy(&mut self, path: &Path) -> Result<usize> {
        let tx = self.db.transaction()?;
        let count = crate::legacy::read(
            path,
            |clip: Clip,
             name: Option<String>,
             pinned: bool,
             created: i64,
             count: i64|
             -> Result<()> {
                let group = name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| group_named(&tx, s))
                    .transpose()?;
                let history = History {
                    group,
                    pinned,
                    created: Some(created),
                    pasted: None,
                    count: count.max(1),
                };
                merge(&tx, &clip, history)?;
                Ok(())
            },
        )?;
        tx.commit()?;
        Ok(count)
    }
}
