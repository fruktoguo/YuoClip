//! Isolated fixtures only. Never open the clipboard or request real input.
use super::*;
use formats::{excluded, process_name, select, valid};

#[test]
fn history_replay_retains_privacy_policy_but_omits_transient_ole_state() {
    for name in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "CanUploadToCloudClipboard",
        "CanIncludeInClipboardHistory",
    ] {
        assert!(formats::publishable(&Format::new(name, vec![0; 4])));
    }
    for name in ["DataObjectAttributes", "Preferred DropEffect", MARKER] {
        assert!(!formats::publishable(&Format::new(name, vec![0; 4])));
    }
}

#[test]
fn newer_clipboard_invalidates_queued_work() {
    assert!(Sequence(41).matches(Sequence(41)));
    assert!(!Sequence(41).matches(Sequence(42)));
    assert!(!Sequence(u32::MAX).matches(Sequence(0)));
}

#[test]
fn explorer_cut_is_not_replayed_as_another_move() {
    let file = Format::files(&["C:\\example.txt".into()]);
    let cut = Format::new("Preferred DropEffect", 2u32.to_le_bytes().to_vec());
    assert_eq!(capture_fixture(&options(), &[file.clone(), cut]), [file]);
}

fn options() -> CaptureOptions {
    CaptureOptions {
        text: true,
        files: true,
        image: true,
        html: true,
        rtf: true,
        custom: true,
        max_bytes: 4096,
        excluded: vec![],
    }
}

fn capture_fixture(opts: &CaptureOptions, fixtures: &[Format]) -> Vec<Format> {
    let names = fixtures
        .iter()
        .enumerate()
        .map(|(id, f)| (id as u32, f.name.clone()))
        .collect();
    select(opts, names, |id, limit| {
        let data = &fixtures[id as usize].data;
        (data.len() <= limit).then(|| data.clone())
    })
}

#[test]
fn movable_allocation_can_be_relocked_before_publish() {
    // This is exclusively our process's own allocation, not a clipboard handle.
    let data = [0, 19, 255, 0, 3];
    let block = Pending::new(CF_DIB.into(), &data).unwrap();
    assert!(unsafe { GlobalSize(block.handle) } >= data.len());
    let lock = Lock::new(block.handle).unwrap();
    assert_eq!(
        unsafe { slice::from_raw_parts(lock.bytes, data.len()) },
        data
    );
}

#[test]
fn process_matches_file_name_with_or_without_extension() {
    let name = process_name(r"C:\Tools\My.App.EXE");
    assert_eq!(name, "My.App");
    assert!(excluded(name, &[" MY.app.exe ".into()]));
    assert!(excluded(name, &["my.app".into()]));
    assert!(!excluded(name, &["App".into()]));
    assert!(excluded("", &["my.app".into()]));
    assert!(!excluded("", &[]));
}

#[test]
fn privacy_markers_prevent_content_reads_even_if_custom_is_disabled() {
    let opts = CaptureOptions {
        custom: false,
        ..options()
    };
    for name in [
        MARKER,
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
    ] {
        let names = vec![(1, "CF_UNICODETEXT".into()), (2, name.to_uppercase())];
        assert!(select(&opts, names, |_, _| panic!("unexpected read")).is_empty());
    }
    for value in [None, Some(vec![1]), Some(vec![0; 4])] {
        let names = vec![
            (1, "CF_UNICODETEXT".into()),
            (2, "CanIncludeInClipboardHistory".into()),
        ];
        let result = select(&opts, names, |id, _| {
            assert_eq!(id, 2);
            value.clone()
        });
        assert!(result.is_empty());
    }
    let text = Format::text("allowed");
    let allow = Format::new("CanIncludeInClipboardHistory", vec![1, 0, 0, 0]);
    assert_eq!(capture_fixture(&opts, &[text.clone(), allow]), [text]);
}

#[test]
fn text_is_canonical_and_raw_formats_preserve_bytes_within_total_limit() {
    let text = Format::text("aĀ🍉");
    let mut padded = text.clone();
    padded.data.extend([0x65, 0x78, 0x74]);
    let files = Format::files(&["D:\\文档.txt".into()]);
    let html = Format::new("HTML Format", vec![0, 1, 0]);
    let rtf = Format::new("Rich Text Format", vec![255, 2]);
    let custom = Format::new("my.app.data", vec![0, 1, 0, 2, 255]);
    let fixtures = [
        custom.clone(),
        rtf.clone(),
        html.clone(),
        files.clone(),
        padded,
    ];
    let expected = [text, files, html, rtf, custom];
    assert_eq!(capture_fixture(&options(), &fixtures), expected);
    let mut opts = options();
    opts.max_bytes = expected[..4].iter().map(|f| f.data.len()).sum();
    assert_eq!(capture_fixture(&opts, &fixtures), expected[..4]);
    opts.text = false;
    opts.html = false;
    opts.custom = false;
    opts.files = false;
    assert_eq!(capture_fixture(&opts, &fixtures), expected[3..4]);
}

fn dib(v5: bool) -> Format {
    let size = if v5 { 124u32 } else { 40u32 };
    let mut data = vec![0; size as usize + 4];
    data[..4].copy_from_slice(&size.to_le_bytes());
    data[4] = 1;
    data[8..12].copy_from_slice(&(-1i32).to_le_bytes());
    data[12] = 1;
    data[14] = 32;
    Format::new(if v5 { "CF_DIBV5" } else { "CF_DIB" }, data)
}

#[test]
fn only_one_image_is_read_in_preference_order_with_fallback() {
    let mut fixtures = vec![
        dib(false),
        dib(true),
        Format::new("image/gif", b"GIF89a".to_vec()),
        Format::new("PNG", b"\x89PNG\r\n\x1a\n".to_vec()),
    ];
    while let Some(last) = fixtures.last() {
        assert_eq!(
            capture_fixture(&options(), &fixtures),
            std::slice::from_ref(last)
        );
        fixtures.pop();
    }
    let mut broken = dib(true);
    broken.data.pop();
    assert_eq!(
        capture_fixture(&options(), &[broken, dib(false)]),
        [dib(false)]
    );
}

#[test]
fn truncated_native_blocks_and_overflowing_offsets_are_rejected() {
    let mut ansi = vec![0; 20];
    ansi[0] = 20;
    ansi.extend(b"C:\\x\0\0");
    for mut f in [
        Format::files(&["D:\\a".into()]),
        Format::new("CF_HDROP", ansi),
        dib(true),
        dib(false),
        Format::text("文"),
    ] {
        assert!(valid(&f));
        let last = f.data.pop().unwrap();
        assert!(!valid(&f));
        f.data.push(last);
        f.data[..4].fill(255);
        assert!(!valid(&f));
    }
    let mut huge = dib(false);
    huge.data[4..8].copy_from_slice(&i32::MAX.to_le_bytes());
    huge.data[8..12].copy_from_slice(&i32::MIN.to_le_bytes());
    assert!(!valid(&huge));
}

#[test]
fn wave_chunks_are_bounded_and_not_reencoded() {
    let mut data = b"RIFF&\0\0\0WAVEfmt \x10\0\0\0".to_vec();
    data.extend([1, 0, 1, 0, 0x40, 0x1f, 0, 0, 0x80, 0x3e, 0, 0, 2, 0, 16, 0]);
    data.extend(b"data\x02\0\0\0\0\0");
    let mut wave = Format::new("CF_WAVE", data);
    assert_eq!(capture_fixture(&options(), &[wave.clone()]), [wave.clone()]);
    wave.data[40..44].fill(255);
    assert!(!valid(&wave));
}
