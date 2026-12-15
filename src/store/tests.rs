use super::*;

fn memory() -> Result<Store> {
    Store::open(Path::new(":memory:"))
}

#[test]
fn card_headers_and_multiline_titles_are_read_without_rewriting_history() -> Result<()> {
    let mut s = memory()?;
    let mut clip = Clip::text("正文");
    clip.title = "清单\r\n第一项\n第二项".into();
    let id = s.insert(&clip, None, 0)?;
    s.db.execute(
        "UPDATE clips SET summary='清单  第一项 第二项' WHERE id=?",
        [id],
    )?;
    let mut dib = vec![0; 40 + 2 * 3 * 4];
    dib[..4].copy_from_slice(&40_u32.to_le_bytes());
    dib[4..8].copy_from_slice(&2_u32.to_le_bytes());
    dib[8..12].copy_from_slice(&(-3_i32).to_le_bytes());
    dib[12] = 1;
    dib[14] = 32;
    let photo = Clip {
        formats: vec![Format::new("PNG", vec![1]), Format::new("CF_DIB", dib)],
        ..Default::default()
    };
    let key = s.insert(&photo, None, 0)?;
    let (rows, _) = s.card_page(&Query::default(), 0, 10)?;
    let shape = rows[0].image.unwrap();
    assert_eq!((shape.width, shape.height, shape.gif), (2, 3, false));
    let f = &s.picture(key, false)?[0];
    assert_eq!((f.width, f.height), (2, 3));
    assert_eq!(rows[1].title, "清单\n第一项\n第二项");
    assert_eq!(s.get(id)?.title, clip.title);
    assert_eq!(s.get(key)?.formats, photo.formats);
    Ok(())
}

#[test]
fn history_copy_preserves_repeated_rows_and_roundtrips_through_backup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = memory()?;
    for index in 1..=3 {
        let mut clip = Clip::text("same");
        clip.title = format!("v{index}");
        db.copy_history_row(
            &clip,
            &Row {
                id: index,
                count: 1,
                pasted: Some(index),
                ..Default::default()
            },
        )?;
    }
    db.insert(&Clip::text("same"), None, 0)?;
    let backup = dir.path().join("copy.db");
    db.backup(&backup)?;
    let mut restored = memory()?;
    assert_eq!(restored.import(&backup)?, 3);
    let rows = all(&mut restored)?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].count, 2);
    assert_eq!(rows[0].title, "v1");
    assert_eq!(rows[1].pasted, Some(3));
    Ok(())
}

fn all(s: &mut Store) -> Result<Vec<Row>> {
    Ok(s.list(&Query::default(), 0, usize::MAX)?.0)
}

#[test]
fn duplicates_merge_representations_and_bump_without_counting_pastes() -> Result<()> {
    let mut s = memory()?;
    let group = s.add_group("收藏")?;
    let mut a = Clip::text("同一条记录");
    a.title = "保留自定义标题".into();
    let id = s.insert(&a, Some(group), 0)?;
    let other = s.insert(&Clip::text("other"), None, 0)?;
    let mut b = Clip::text("同一条记录");
    b.formats[0].data.extend([0; 8]); // padded HGLOBAL
    b.formats
        .insert(0, Format::new("Rich Text Format", vec![1, 2, 3]));
    assert_eq!(s.insert(&b, None, 0)?, id);
    let rows = all(&mut s)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].id, rows[0].count, rows[0].group),
        (id, 2, Some(group))
    );
    assert_eq!(rows[0].title, a.title);
    assert_eq!(rows[0].bytes as usize, a.size() + 3);
    let (_, stats) = s.page(&Query::default(), 1, 1)?;
    assert_eq!(
        (stats.total, stats.copies, stats.bytes),
        (2, 3, rows[0].bytes + rows[1].bytes)
    );
    assert_eq!(s.get(id)?.formats.len(), 2);
    s.touch(other, false)?;
    assert_eq!(all(&mut s)?[0].id, id);
    assert_eq!(
        s.list(
            &Query {
                sort: Sort::Pasted,
                ..Default::default()
            },
            0,
            1
        )?
        .0[0]
            .id,
        other
    );
    s.touch(other, true)?;
    assert_eq!(all(&mut s)?[0].id, other);
    let frequent = Query {
        sort: Sort::Count,
        ..Default::default()
    };
    assert_eq!(s.list(&frequent, 0, 1)?.0[0].id, id);
    s.pin(&[id], true)?;
    assert_eq!(s.insert(&b, None, 1)?, id);
    let row = &all(&mut s)?[0];
    assert!(row.pinned && row.pasted.is_none());
    assert_eq!((row.count, row.group), (3, Some(group)));
    Ok(())
}

#[test]
fn full_text_search_is_literal_and_includes_all_filenames() -> Result<()> {
    let mut s = memory()?;
    let mut c = Clip::text(&format!("{}末尾 Ångström 10%_!", "字".repeat(400)));
    c.source = "Editor.EXE".into();
    c.title = format!("{}自定义描述", "名".repeat(280));
    let id = s.insert(&c, None, 0)?;
    assert_eq!(s.get(id)?.title, c.title);
    assert_eq!(all(&mut s)?[0].title.chars().count(), 240);
    let mut paths = [r"C:\工作\1.txt".into(), r"D:\资料\😀图片.PNG".into()];
    let files = |p: &[String]| Clip {
        formats: vec![Format::files(p)],
        ..Default::default()
    };
    let file = s.insert(&files(&paths), None, 0)?;
    paths.reverse();
    assert_eq!(s.insert(&files(&paths), None, 0)?, file);
    for (term, expected) in [
        ("末尾 åNG", id),
        ("描述", id),
        ("editor.exe", id),
        ("%_", id),
        ("😀图片.png", file),
    ] {
        let (page, total) = s.list(
            &Query {
                search: term.into(),
                ..Default::default()
            },
            0,
            10,
        )?;
        assert_eq!(total, 1, "{term}");
        assert_eq!(page[0].id, expected);
    }
    Ok(())
}

#[test]
fn paging_filters_and_sorts_share_the_same_match_set() -> Result<()> {
    let mut s = memory()?;
    let group = s.add_group("网址")?;
    let a = s.insert(&Clip::text("https://aaa.com"), Some(group), 0)?;
    let b = s.insert(&Clip::text("HTTPS://bbb.com/path"), Some(group), 0)?;
    s.insert(&Clip::text("普通文本"), Some(group), 0)?;
    s.insert(&Clip::text("https://zzz.com"), None, 0)?;
    s.pin(&[a, b], true)?;
    let mut q = Query {
        group: Some(group),
        pinned: true,
        kind: Some(Kind::Link),
        search: ".com".into(),
        ..Default::default()
    };
    let (page, total) = s.list(&q, 1, 1)?;
    assert_eq!((page.len(), page[0].id, total), (1, a, 2));
    assert_eq!(s.list(&q, 2, 1)?.1, 2);
    assert_eq!(s.list(&q, 0, 0)?.1, 2);
    for (sort, first) in [(Sort::Oldest, a), (Sort::Name, a), (Sort::Size, b)] {
        q.sort = sort;
        assert_eq!(s.list(&q, 0, 1)?.0[0].id, first);
    }
    q.since = Some(page[0].created);
    assert_eq!(s.list(&q, 0, 0)?.1, 2);
    q.until = q.since;
    assert_eq!(s.list(&q, 0, 0)?.1, 0);
    Ok(())
}

#[test]
fn edit_rekeys_and_collision_preserves_both_clips() -> Result<()> {
    let mut s = memory()?;
    let mut a = Clip::text("original");
    a.formats.push(Format::new("HTML Format", vec![1]));
    a.formats.push(Format::new("text/rtf", vec![2]));
    a.formats.push(Format::new("custom", vec![3]));
    let id = s.insert(&a, None, 0)?;
    let other = s.insert(&Clip::text("occupied"), None, 0)?;
    s.edit(id, "重命名", None)?;
    assert_eq!(s.get(id)?.formats, a.formats);
    assert!(s.edit(id, "冲突", Some("occupied")).is_err());
    assert_eq!(s.get(other)?.plain().as_deref(), Some("occupied"));
    assert_eq!(s.get(id)?.title, "重命名");
    let new = Clip::text("https://after");
    s.edit(id, "新标题", Some("https://after"))?;
    assert_eq!(
        s.get(id)?.formats,
        [new.formats[0].clone(), a.formats[3].clone()]
    );
    assert_eq!(
        s.list(
            &Query {
                search: "original".into(),
                ..Default::default()
            },
            0,
            1
        )?
        .1,
        0
    );
    assert_eq!(s.insert(&new, None, 0)?, id);
    assert_eq!(all(&mut s)?[0].kind, Kind::Link);
    assert_ne!(s.insert(&a, None, 0)?, id);
    Ok(())
}

#[test]
fn retention_protects_pins_and_groups_and_clear_survives_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("测试").join("db.sqlite");
    let mut s = Store::open(&path)?;
    let mut reader = Store::open(&path)?;
    let g = s.add_group("临时")?;
    s.rename_group(g, "分类")?;
    let pin = s.insert(&Clip::text("pin"), None, 0)?;
    let kept = s.insert(&Clip::text("group"), None, 0)?;
    let old = s.insert(&Clip::text("old"), None, 0)?;
    s.move_to(&[pin, kept], Some(g))?;
    s.pin(&[pin], true)?;
    s.move_to(&[pin], None)?;
    let new = s.insert(&Clip::text("new"), None, 1)?;
    assert!(reader.get(old).is_err());
    assert_eq!(all(&mut reader)?.len(), 3);
    assert_eq!(all(&mut reader)?[0].id, pin);
    let groups = s.groups()?;
    assert_eq!((groups[0].name.as_str(), groups[0].count), ("分类", 1));
    s.remove_group(g)?;
    assert!(all(&mut s)?.iter().all(|r| r.group.is_none()));
    s.delete(&[new, pin])?;
    assert_eq!(all(&mut s)?[0].id, kept);
    s.add_group("empty")?;
    s.clear()?;
    s.vacuum()?;
    drop((reader, s));
    let mut reopened = Store::open(&path)?;
    assert!(all(&mut reopened)?.is_empty());
    assert!(reopened.groups()?.is_empty());
    Ok(())
}

#[test]
fn wal_snapshot_merges_by_group_name_and_does_not_replace_the_live_db() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("live.db");
    let backup = dir.path().join("备份.db");
    let mut source = Store::open(&db)?;
    let g = source.add_group("共享")?;
    let mut a = Clip::text("共同条目");
    a.title = "备份标题".into();
    a.source = "SourceApp".into();
    let id = source.insert(&a, Some(g), 0)?;
    source.pin(&[id], true)?;
    source.touch(id, false)?;
    source.backup(&backup)?;
    source.insert(&Clip::text("仅源库"), None, 0)?;
    source.add_group("空分组")?;
    source.backup(&backup)?;
    assert!(source.backup(&db).is_err());
    let mut dest = memory()?;
    assert!(dest.import(&db).is_err());
    dest.add_group("本地")?;
    let shared = dest.add_group("共享")?;
    let duplicate = dest.insert(&Clip::text("共同条目"), None, 0)?;
    dest.insert(&Clip::text("仅本地"), None, 0)?;
    assert_eq!(dest.import(&backup)?, 2);
    let rows = all(&mut dest)?;
    assert_eq!(rows.len(), 3);
    let merged = &rows[0];
    assert_eq!(
        (merged.id, merged.group, merged.count),
        (duplicate, Some(shared), 2)
    );
    assert!(merged.pasted.is_some() && merged.pinned);
    assert_eq!((&merged.title, &merged.source), (&a.title, &a.source));
    assert_eq!(dest.groups()?.len(), 3);
    Ok(())
}

#[test]
fn broken_backup_rolls_back_earlier_merges_and_new_groups() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("broken.db");
    let mut s = memory()?;
    let g = s.add_group("临时分组")?;
    let a = Clip::text("相同");
    s.insert(&a, Some(g), 0)?;
    let b = s.insert(&Clip::text("损坏"), None, 0)?;
    s.backup(&path)?;
    Connection::open(&path)?.execute("DELETE FROM formats WHERE clip_id=?", [b])?;
    let mut dest = memory()?;
    dest.insert(&a, None, 0)?;
    assert!(dest.import(&path).is_err());
    assert!(dest.groups()?.is_empty());
    let rows = all(&mut dest)?;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].count, rows[0].group), (1, None));
    Ok(())
}

#[test]
fn legacy_stream_commits_only_after_the_last_clip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.db");
    let source = Connection::open(&path)?;
    source.execute_batch(
        "CREATE TABLE Groups(Id,Name);
         INSERT INTO Groups VALUES(5,'工作');
         CREATE TABLE Clips(Id,Description,CreatedAt,CopyCount,IsPinned,GroupId);
         INSERT INTO Clips VALUES(1,'旧标题',123000,7,1,5),(2,'其他',234000,1,0,5);
         CREATE TABLE ClipFormats(ClipId,Kind,Data);
         INSERT INTO ClipFormats VALUES(1,1,x'4100'),(2,'bad',x'4200');",
    )?;
    let mut s = memory()?;
    assert!(s.import(&path).is_err());
    assert!(s.import_legacy(&path).is_err());
    assert!(all(&mut s)?.is_empty() && s.groups()?.is_empty());
    source.execute("UPDATE ClipFormats SET Kind=1 WHERE ClipId=2", [])?;
    let other = s.insert(&Clip::text("B"), None, 0)?;
    assert_eq!(s.import_legacy(&path)?, 2);
    let rows = all(&mut s)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].created, rows[0].count, rows[0].pinned),
        (123, 7, true)
    );
    assert_eq!((rows[1].id, rows[1].count), (other, 2));
    assert_eq!(s.groups()?[0].count, 2);
    Ok(())
}
