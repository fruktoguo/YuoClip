use super::*;
use crate::model::Format;
use flate2::{
    Compression,
    write::{GzEncoder, ZlibEncoder},
};
use std::{fs, io::Write};

const DITTO: &str = "
    CREATE TABLE Main(lID INTEGER PRIMARY KEY, mText TEXT, lDate INTEGER,
        bIsGroup INTEGER, lParentID INTEGER, stickyClipOrder REAL, lDontAutoDelete INTEGER);
    CREATE TABLE Data(lID INTEGER PRIMARY KEY, lParentID INTEGER, strClipBoardFormat TEXT, ooData BLOB);
    INSERT INTO Main VALUES (1,' 工作 ',NULL,1,NULL,NULL,0),
        (2,'标题',1700000000,0,1,-2147483647,0),
        (3,'文件',1700000001,NULL,0,0,0),
        (4,'无有效格式',1700000002,0,1,NULL,0);
    INSERT INTO Data VALUES (1,1,'CF_TEXT',X'41'),(2,4,'PNG',X''),
        (3,4,'CF_HDROP',X'ffffffff'),(4,99,'CF_TEXT',X'42'),
        (5,2,'CF_TEXT',X'414200'),(6,2,'CF_DIB',X'28000000'),
        (7,2,'CF_DIBV5',X'7C000000'),(8,2,'Custom.App.Data',X'005500');";

#[test]
fn yuoclip_uses_unix_millis_and_converts_managed_formats() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("原版.db");
    let db = Connection::open(&path)?;
    db.execute_batch(
        "
        CREATE TABLE Groups(Id INTEGER PRIMARY KEY,Name TEXT);
        CREATE TABLE Clips(Id INTEGER PRIMARY KEY, GroupId INTEGER, CreatedAt INTEGER,
            Description TEXT, SourceApp TEXT, CopyCount INTEGER, IsPinned INTEGER);
        CREATE TABLE ClipFormats(Id INTEGER PRIMARY KEY, ClipId INTEGER, Kind INTEGER,
            Mime TEXT, Representation INTEGER, OriginalSize INTEGER, Data BLOB);
        INSERT INTO Groups VALUES(5,'文档');
        INSERT INTO Clips VALUES(7,5,1700000000987,'多格式','demo.exe',9,1);",
    )?;
    let mut text = Format::text("记录🍉").data;
    text.truncate(text.len() - 2);
    let files = "C:\\测试.txt\0D:\\🍉.png\0";
    let rows: &[(i64, &str, &[u8])] = &[
        (1, "", &text),
        (2, "", br"{\rtf1}"),
        (3, "text/html", b"<b>ok</b>"),
        (4, "", b"GIF89a..."),
        (4, "", b"\x89PNG\r\n\x1a\n"),
        (5, "", files.as_bytes()),
        (6, "audio/wav", b"RIFF....WAVE"),
        (6, "App.Name", &[0xff, 0, 1]),
    ];
    for &(kind, mime, data) in rows {
        db.execute(
            "INSERT INTO ClipFormats VALUES(NULL,7,?1,?2,0,?3,?4)",
            (kind, mime, data.len() as i64, data),
        )?;
    }
    drop(db);
    let before = fs::read(&path)?;
    let count = read(&path, |clip, group, pinned, created, copies| {
        assert_eq!(clip.title, "多格式");
        assert_eq!(clip.source, "demo.exe");
        assert_eq!(group.as_deref(), Some("文档"));
        assert_eq!((pinned, created, copies), (true, 1700000000, 9));
        assert_eq!(clip.plain().as_deref(), Some("记录🍉"));
        assert_eq!(clip.paths(), ["C:\\测试.txt", "D:\\🍉.png"]);
        let names: Vec<_> = clip.formats.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "CF_UNICODETEXT",
                "Rich Text Format",
                "HTML Format",
                "image/gif",
                "PNG",
                "CF_HDROP",
                "CF_WAVE",
                "App.Name"
            ]
        );
        assert_eq!(clip.formats[7].data, [0xff, 0, 1]);
        Ok(())
    })?;
    assert_eq!(count, 1);
    assert_eq!(before, fs::read(path)?);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn reads_live_wal_and_old_yuoclip_without_optional_columns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("old.db");
    let db = Connection::open(&path)?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
        CREATE TABLE clips(id INTEGER PRIMARY KEY);
        CREATE TABLE clipformats(clipid INTEGER, kind INTEGER, data BLOB);
        INSERT INTO clips VALUES(1);
        INSERT INTO clipformats VALUES(1,1,X'4100');",
    )?;
    let wal = dir.path().join("old.db-wal");
    let before = fs::read(&wal)?;
    let check = |clip: Clip, group: Option<String>, pinned: bool, created: i64, count: i64| {
        assert_eq!(clip.formats, [Format::text("A")]);
        assert_eq!((group, pinned, count), (None, false, 1));
        assert!(created > 0);
        Ok(())
    };
    assert_eq!(read(&path, check)?, 1);
    assert_eq!(fs::read(&wal)?, before);
    drop(db);
    assert_eq!(read(&path, check)?, 1);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn ditto_db_and_gzip_preserve_formats_and_group_membership() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Ditto.db");
    let db = Connection::open(&path)?;
    db.execute_batch(DITTO)?;
    let drop_files = Format::files(&[r"C:\文档.txt".into(), r"D:\file.png".into()]);
    db.execute(
        "INSERT INTO Data VALUES(NULL,3,'CF_HDROP',?)",
        [&drop_files.data],
    )?;
    let mut text = Format::text("汉字🍉").data;
    text.extend([0x77, 0x77, 0]);
    db.execute(
        "INSERT INTO Data VALUES(NULL,2,'CF_UNICODETEXT',?)",
        [&text],
    )?;
    drop(db);
    let backup = dir.path().join("backup.zdb");
    let mut gzip = GzEncoder::new(File::create(&backup)?, Compression::fast());
    gzip.write_all(&fs::read(&path)?)?;
    gzip.finish()?;
    for source in [path, backup] {
        let mut titles = vec![];
        let count = read(&source, |clip, group, pinned, created, copies| {
            assert_eq!(copies, 1);
            if titles.is_empty() {
                assert_eq!(
                    (group.as_deref(), pinned, created),
                    (Some("工作"), false, 1700000000)
                );
                assert_eq!(clip.plain().as_deref(), Some("汉字🍉"));
                assert_eq!(clip.formats.len(), 4);
                assert_eq!(clip.formats[0], Format::new("CF_DIB", vec![40, 0, 0, 0]));
                assert_eq!(clip.formats[1], Format::new("CF_DIBV5", vec![124, 0, 0, 0]));
                assert_eq!(
                    clip.formats[2],
                    Format::new("Custom.App.Data", vec![0, 85, 0])
                );
            } else {
                assert_eq!((group, pinned, created), (None, true, 1700000001));
                assert_eq!(clip.formats, std::slice::from_ref(&drop_files));
            }
            titles.push(clip.title);
            Ok(())
        })?;
        assert_eq!(count, 2);
        assert_eq!(titles, ["标题", "文件"]);
    }
    Ok(())
}

#[test]
fn minimal_ditto_streams_and_stops_on_callback_error() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("export.db");
    let db = Connection::open(&path)?;
    db.execute_batch(
        "CREATE TABLE Main(lID INTEGER PRIMARY KEY, mText TEXT);
        CREATE TABLE Data(lParentID INTEGER, strClipBoardFormat TEXT, ooData BLOB);
        INSERT INTO Main VALUES (1,'a'), (2,'b');
        INSERT INTO Data VALUES (1,'CF_TEXT',X'610000'),(2,'CF_TEXT',X'620000');",
    )?;
    db.execute_batch(
        "WITH RECURSIVE extras(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM extras WHERE i<256)
         INSERT INTO Data SELECT 2,'Test',X'01' FROM extras;",
    )?;
    drop(db);
    let mut calls = 0;
    let error = read(&path, |clip, group, pinned, _, copies| {
        calls += 1;
        assert_eq!(clip.formats, [Format::text("a")]);
        assert_eq!((group, pinned, copies), (None, false, 1));
        anyhow::bail!("stop")
    })
    .unwrap_err();
    assert_eq!(calls, 1);
    assert_eq!(error.to_string(), "stop");
    assert!(read(&path, |_, _, _, _, _| Ok(())).is_err());
    Ok(())
}

#[test]
fn ditto_v1_zlib_checks_original_size() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("export.db");
    let db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE Main(lID INTEGER PRIMARY KEY,lVersion INTEGER,mText TEXT);
        CREATE TABLE Data(lParentID INTEGER,strClipBoardFormat TEXT,lOriginalSize INTEGER,ooData BLOB);
        INSERT INTO Main VALUES(1,1,'export');")?;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(b"hello\0")?;
    db.execute(
        "INSERT INTO Data VALUES(1,'CF_TEXT',6,?)",
        [encoder.finish()?],
    )?;
    assert_eq!(
        read(&path, |clip, _, _, _, _| {
            assert_eq!(clip.formats, [Format::text("hello")]);
            Ok(())
        })?,
        1
    );
    for bad in [5, 7, i64::MAX] {
        db.execute("UPDATE Data SET lOriginalSize=?", [bad])?;
        assert!(read(&path, |_, _, _, _, _| panic!("invalid zlib")).is_err());
    }
    Ok(())
}

#[test]
fn rejects_unknown_damaged_and_oversized_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bad.db");
    let reject = || assert!(read(&path, |_, _, _, _, _| panic!("bad input")).is_err());
    reject();
    assert!(!path.exists());
    Connection::open(&path)?.execute_batch("CREATE TABLE unrelated(id INTEGER);")?;
    reject();
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(&fs::read(&path)?)?;
    let mut truncated = gzip.finish()?;
    truncated.pop();
    fs::write(&path, truncated)?;
    reject();
    assert!(copy_limited(&b"12345"[..], &dir.path().join("bounded"), 4).is_err());
    Ok(())
}
