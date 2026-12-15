//! Read-only YuoClip (.NET) and Ditto import. The caller owns the destination transaction.
use crate::model::Clip;
use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;
use rusqlite::{Connection, OpenFlags, Row, config::DbConfig, limits::Limit};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};

mod formats;
#[cfg(test)]
mod tests;

const MAX_CLIP: usize = 128 * 1024 * 1024;
const MAX_FORMATS: usize = 256;
const MAX_TEMP: u64 = 4 * 1024 * 1024 * 1024;

/// Emits one nonempty clip at a time, in original ID order. The remaining arguments
/// are group name, pin state, Unix seconds and copy count. Errors stop the import.
pub fn read(
    path: &Path,
    mut emit: impl FnMut(Clip, Option<String>, bool, i64, i64) -> Result<()>,
) -> Result<usize> {
    let temp = tempfile::tempdir()?;
    let source = prepare(path, temp.path())?;
    let mut db = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .context("无法只读打开导入数据库")?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
    // Bound SQLite's own allocations before accessing a BLOB through Row::get_ref.
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, (MAX_CLIP + 1024 * 1024) as i32)?;
    let tx = db.transaction()?;
    let sql = queries(&tx).context("无法识别 YuoClip 或 Ditto 数据库")?;
    let mut keys = tx.prepare(sql.keys)?;
    let mut metadata = tx.prepare(&sql.metadata)?;
    let mut payload = tx.prepare(&sql.payload)?;

    // Ditto exports may lack a parent index. Sort only integer keys, never all
    // the BLOBs, and avoid rescanning the whole Data table for each parent.
    let mut keys = keys.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    let mut next = keys.next().transpose()?;
    let mut rowids = Vec::new();
    // A very small export can contain many individually compressed clips.
    let mut inflate_budget = MAX_TEMP;
    let now = chrono::Utc::now().timestamp();
    let mut count = 0;
    while let Some((id, _)) = next {
        rowids.clear();
        while let Some((_, rowid)) = next.filter(|(parent, _)| *parent == id) {
            ensure!(rowids.len() < MAX_FORMATS, "条目 {id} 的格式数量超限");
            rowids.push(rowid);
            next = keys.next().transpose()?;
        }
        let mut rows = metadata.query([id])?;
        let Some(row) = rows.next()? else { continue }; // orphan or group
        let formats = formats::read(&mut payload, &rowids, &mut inflate_budget)
            .with_context(|| format!("无法读取条目 {id} 的剪贴板格式"))?;
        if formats.is_empty() {
            continue;
        }
        let clip = Clip {
            title: string(row, 0)?.unwrap_or_default(),
            source: string(row, 1)?.unwrap_or_default(),
            formats,
        };
        let group = string(row, 2)?.map(|s| {
            if s.trim().is_empty() {
                "未命名分组".to_owned()
            } else {
                s.trim().to_owned()
            }
        });
        let pinned = row.get(3)?;
        let created = row
            .get::<_, Option<i64>>(4)?
            .map_or(now, |t| t.div_euclid(sql.time_scale));
        let copies = row.get::<_, Option<i64>>(5)?.unwrap_or(1).max(1);
        emit(clip, group, pinned, created, copies)?;
        count += 1;
    }
    Ok(count)
}

fn string(row: &Row<'_>, index: usize) -> Result<Option<String>> {
    let value = row.get_ref(index)?.as_str_or_null()?;
    ensure!(
        value.is_none_or(|s| s.len() <= 1024 * 1024),
        "条目元数据过长"
    );
    Ok(value.map(str::to_owned))
}

fn copy_limited(reader: impl Read, path: &Path, limit: u64) -> Result<u64> {
    let written = io::copy(&mut reader.take(limit + 1), &mut File::create_new(path)?)?;
    ensure!(written <= limit, "导入临时数据库超出大小限制");
    Ok(written)
}

fn file_version(path: &Path) -> io::Result<(u64, std::time::SystemTime)> {
    let info = path.metadata()?;
    Ok((info.len(), info.modified()?))
}

fn prepare(path: &Path, temp: &Path) -> Result<PathBuf> {
    let mut input = File::open(path).context("无法读取导入文件")?;
    let info = input.metadata()?;
    ensure!(info.is_file(), "请选择数据库文件");
    let mut header = [0; 20];
    input.read_exact(&mut header).context("数据库文件不完整")?;
    input.rewind()?;
    let snapshot = temp.join("source.db");
    if header.starts_with(&[0x1f, 0x8b]) {
        ensure!(info.len() <= MAX_TEMP, "压缩备份过大");
        let limit = (info.len() * 256).clamp(64 * 1024 * 1024, MAX_TEMP);
        copy_limited(MultiGzDecoder::new(input), &snapshot, limit)
            .context("无法解压 Ditto 备份")?;
        return Ok(snapshot);
    }
    ensure!(
        header.starts_with(b"SQLite format 3\0"),
        "不是 SQLite 数据库或 gzip 备份"
    );
    if header[18] != 2 && header[19] != 2 {
        return Ok(path.to_owned());
    }

    // SQLite may create -wal/-shm files even on a read-only WAL connection.
    // Work in a private directory, including committed frames not checkpointed yet.
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let wal = PathBuf::from(wal);
    let wal_version = || -> io::Result<_> {
        if wal.try_exists()? {
            Ok(Some(file_version(&wal)?))
        } else {
            Ok(None)
        }
    };
    let before = wal_version()?;
    let size = copy_limited(input, &snapshot, MAX_TEMP)?;
    if before.is_some() {
        copy_limited(
            File::open(&wal)?,
            &temp.join("source.db-wal"),
            MAX_TEMP - size,
        )?;
    }
    ensure!(
        (info.len(), info.modified()?) == file_version(path)? && before == wal_version()?,
        "导入期间源数据库发生变化，请关闭原程序后重试"
    );
    Ok(snapshot)
}

struct Queries {
    keys: &'static str,
    // title, source app, group, pinned, time, copies
    metadata: String,
    // .NET ClipFormatKind (0 for native), name, bytes, optional zlib size
    payload: String,
    time_scale: i64,
}

struct Columns(HashSet<String>);
impl Columns {
    fn load(db: &Connection, table: &str) -> Result<Self> {
        let mut query = db.prepare("SELECT lower(name) FROM pragma_table_info(?1)")?;
        let names = query
            .query_map([table], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self(names))
    }
    fn has(&self, name: &str) -> bool {
        self.0.contains(&name.to_ascii_lowercase())
    }
    // Only source-code constants, never names from the database, enter SQL.
    fn optional(&self, name: &'static str) -> &'static str {
        if self.has(name) { name } else { "NULL" }
    }
}

fn queries(db: &Connection) -> Result<Queries> {
    let clips = Columns::load(db, "Clips")?;
    if clips.has("Id") {
        let groups = Columns::load(db, "Groups")?;
        let formats = Columns::load(db, "ClipFormats")?;
        ensure!(
            formats.has("ClipId") && formats.has("Kind") && formats.has("Data"),
            "缺少原版 YuoClip 格式表或必要列"
        );
        let group = if clips.has("GroupId") && groups.has("Id") && groups.has("Name") {
            "(SELECT Name FROM Groups WHERE Id=c.GroupId)"
        } else {
            "NULL"
        };
        let pin = if clips.has("IsPinned") {
            "IFNULL(IsPinned,0)"
        } else if clips.has("StickyOrder") {
            "StickyOrder IS NOT NULL"
        } else {
            "0"
        };
        return Ok(Queries {
            keys: "SELECT ClipId,rowid FROM ClipFormats WHERE ClipId IS NOT NULL ORDER BY ClipId,rowid",
            metadata: format!(
                "SELECT {},{},{group},{pin},{},{} FROM Clips c WHERE c.Id=?1",
                clips.optional("Description"),
                clips.optional("SourceApp"),
                clips.optional("CreatedAt"),
                clips.optional("CopyCount")
            ),
            payload: format!(
                "SELECT Kind,{},Data,NULL FROM ClipFormats WHERE rowid=?1",
                formats.optional("Mime")
            ),
            time_scale: 1000,
        });
    }

    let main = Columns::load(db, "Main")?;
    let data = Columns::load(db, "Data")?;
    ensure!(
        main.has("lID")
            && data.has("lParentID")
            && data.has("strClipBoardFormat")
            && data.has("ooData"),
        "缺少剪贴板表或必要列"
    );
    let group = if main.has("lParentID") && main.has("bIsGroup") && main.has("mText") {
        "(SELECT IFNULL(g.mText,'') FROM Main g WHERE g.lID=c.lParentID AND g.bIsGroup=1)"
    } else {
        "NULL"
    };
    // Ditto uses INVALID_STICKY, not zero, for unpinned clips. Preserve the
    // separate 'never auto delete' flag as well, since our pin protects history.
    let pin = format!(
        "IFNULL({},0)>0 OR IFNULL({},-2147483647)<>-2147483647 OR IFNULL({},-2147483647)<>-2147483647",
        main.optional("lDontAutoDelete"),
        main.optional("stickyClipOrder"),
        main.optional("stickyClipGroupOrder")
    );
    Ok(Queries {
        keys: "SELECT lParentID,rowid FROM Data WHERE lParentID IS NOT NULL ORDER BY lParentID,rowid",
        metadata: format!(
            "SELECT {},'Ditto',{group},({pin}),{},1 FROM Main c WHERE c.lID=?1 AND IFNULL({},0)=0",
            main.optional("mText"),
            main.optional("lDate"),
            main.optional("bIsGroup")
        ),
        payload: format!(
            "SELECT 0,strClipBoardFormat,ooData,{} FROM Data WHERE rowid=?1",
            data.optional("lOriginalSize")
        ),
        time_scale: 1,
    })
}
