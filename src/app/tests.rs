//! UI tests use a private desktop and never touch the normal clipboard.
//! Clipboard I/O additionally requires a private window station.
use super::*;
use std::{
    ptr::null,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::System::{
        Memory::*, Ole::CF_UNICODETEXT, StationsAndDesktops::*, Threading::GetCurrentThreadId,
    },
    core::w,
};
use yuoclip::{model::Format, store::Store};

#[test]
#[ignore = "needs permission to create a noninteractive window station; run this test alone"]
fn windows_workflow() -> Result<()> {
    unsafe {
        let original = GetProcessWindowStation();
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        let station_name = os::wide(&format!("YuoClipRust.Test.{}", std::process::id()));
        let station =
            CreateWindowStationW(station_name.as_ptr(), CWF_CREATE_ONLY, GENERIC_ALL, null());
        ensure!(
            !station.is_null() && station != original,
            "无法创建独立窗口站：{}",
            std::io::Error::last_os_error()
        );
        ensure!(
            SetProcessWindowStation(station) != 0,
            "无法切换测试进程到独立窗口站"
        );
        let private = CreateDesktopW(w!("YuoClipTests"), null(), null(), 0, GENERIC_ALL, null());
        ensure!(
            !private.is_null() && SetThreadDesktop(private) != 0,
            "无法创建私有测试桌面"
        );
        let mut flags = USEROBJECTFLAGS::default();
        ensure!(
            GetProcessWindowStation() == station
                && GetThreadDesktop(GetCurrentThreadId()) == private
                && GetUserObjectInformationW(
                    station,
                    UOI_FLAGS,
                    (&mut flags as *mut USEROBJECTFLAGS).cast(),
                    size_of::<USEROBJECTFLAGS>() as u32,
                    null_mut()
                ) != 0
                && flags.dwFlags & WSF_VISIBLE as u32 == 0,
            "测试站隔离校验失败，禁止访问剪贴板"
        );
        ensure!(
            CountClipboardFormats() == 0,
            "新窗口站中的剪贴板不为空，停止测试"
        );
        let result = workflow(true);
        SetProcessWindowStation(original);
        SetThreadDesktop(desktop);
        CloseDesktop(private);
        CloseWindowStation(station);
        result
    }
}
#[test]
fn desktop_workflow() -> Result<()> {
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        let name = os::wide(&format!("YuoClipRust.Test.{}", std::process::id()));
        let private = CreateDesktopW(
            name.as_ptr(),
            null(),
            null(),
            0,
            DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS | DESKTOP_CREATEMENU,
            null(),
        );
        ensure!(
            !private.is_null() && SetThreadDesktop(private) != 0,
            "无法创建测试桌面：{}",
            std::io::Error::last_os_error()
        );
        let result = workflow(false);
        SetThreadDesktop(desktop);
        CloseDesktop(private);
        result
    }
}
fn pump_until(check: impl Fn(&App) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if crate::APP.with_borrow(|a| check(a.as_ref().unwrap())) {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "超时：{}",
            crate::APP.with_borrow(|a| {
                let v = &a.as_ref().unwrap().views[MAIN];
                format!("{:?}, {} 条，{}", v.page, v.list.total, v.status)
            })
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn update(f: impl FnOnce(&mut App)) {
    crate::APP.with_borrow_mut(|a| f(a.as_mut().unwrap()));
}
fn sample_image(n: u32) -> Clip {
    use image::{ImageFormat, Rgba, RgbaImage};
    let (w, h) = [(440, 270), (280, 360), (460, 212), (390, 290)][n as usize % 4];
    let image = RgbaImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let phase = n as f32 * 1.8;
        let mut rgb = if n.is_multiple_of(2) {
            [85. + 158. * v, 149. + 78. * v, 238. - 36. * v]
        } else {
            [253. - 28. * v, 164. + 60. * v, 136. + 46. * v]
        };
        if (u - 0.7).powi(2) + ((v - 0.31) * h as f32 / w as f32).powi(2) < 0.009 {
            rgb = [255., 244., 198.];
        }
        for j in 0..4 {
            let f = j as f32;
            if v > 0.5
                + 0.107 * f
                + 0.10 * (u * 5. + f * 1.5 + phase).cos()
                + 0.038 * (u * 13. + phase).sin()
            {
                rgb = if n.is_multiple_of(2) {
                    [91. - 20. * f, 157. - 24. * f, 166. - 21. * f]
                } else {
                    [183. - 39. * f, 113. - 24. * f, 132. - 14. * f]
                };
            }
        }
        Rgba([rgb[0] as u8, rgb[1] as u8, rgb[2] as u8, 255])
    });
    let mut data = std::io::Cursor::new(Vec::new());
    image.write_to(&mut data, ImageFormat::Png).unwrap();
    Clip {
        title: format!("山景 {n}"),
        source: "画图".into(),
        formats: vec![Format::new("PNG", data.into_inner())],
    }
}

fn workflow(private_clipboard: bool) -> Result<()> {
    unsafe {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().to_owned();
        let path = dir.join("history.db");
        let cfg = Config {
            theme: 1,
            ..Default::default()
        };
        let c = Colors::new(&cfg);
        let main = os::window(
            "YuoClipRust.Test",
            false,
            cfg.sizes[MAIN],
            Some(crate::wnd_proc),
        )?;
        let quick = os::window(
            os::QUICK_CLASS,
            true,
            cfg.sizes[QUICK],
            Some(crate::wnd_proc),
        )?;
        crate::QUICK_HWND.set(quick);
        let check_chrome = || {
            for h in [main, quick] {
                let style = GetWindowLongW(h, GWL_STYLE) as u32;
                assert_eq!(style & WS_CAPTION, 0);
                assert_ne!(style & WS_THICKFRAME, 0);
            }
            assert_ne!(GetWindowLongW(main, GWL_STYLE) as u32 & WS_MAXIMIZEBOX, 0);
        };
        check_chrome();
        let mut db = Store::open(&path)?;
        let group = db.add_group("工作资料")?;
        db.add_group("常用回复")?;
        const SAMPLES: [&str; 28] = [
            "命令面板",
            "",
            "#D96645",
            "周四下午三点，二楼会议室。",
            "https://learn.microsoft.com/",
            "应用内搜索支持中文与英文，也能通过来源应用筛选。",
            "",
            "Ctrl + Shift + P",
            "项目资料整理完毕，已放到共享目录。",
            "#7952B3",
            "设计草稿\n字体与间距\n导出图标",
            "",
            "修复高分屏下的圆角边缘",
            "周报模板",
            "城市漫步 · 取景清单\n海岸线、树林与小巷",
            "",
            "https://www.sqlite.org/",
            "请确认这份会议记录，若有遗漏请在明天中午前补充。",
            "#00786C",
            "会议室 B2",
            "可用性测试\n检查触控板滚动和键盘导航",
            "",
            "设计评审：先演示快速粘贴，再确认快捷键和搜索体验。",
            "#005FB8",
            "",
            "本月待办\n整理发布说明\n更新使用文档",
            "欢迎使用剪贴板管理器",
            "",
        ];
        for (n, &text) in SAMPLES.iter().enumerate() {
            let clip = if text.is_empty() {
                sample_image(n as u32)
            } else {
                let mut clip = Clip::text(text);
                clip.source = ["记事本", "Edge", "Visual Studio Code"][n % 3].into();
                clip
            };
            db.insert(&clip, Some(group), 0)?;
        }
        let count = 5 + SAMPLES.len();
        for text in [
            "会议纪要 · 版本发布",
            "完成后请告知，谢谢！",
            "cargo test --locked",
            "https://www.rust-lang.org/",
            "测试条目 · 支持中文检索",
        ] {
            let mut clip = Clip::text(text);
            clip.source = "示例应用".into();
            db.insert(&clip, Some(group), 0)?;
        }
        let workers = Workers::start(main, &path, db)?;
        let mut app = App::new([main, quick], cfg, c, workers, dir, true);
        app.init(false)?;
        if private_clipboard {
            app.listening = AddClipboardFormatListener(main) != 0;
            ensure!(app.listening, "无法注册剪贴板监听");
        }
        app.paused = false;
        crate::APP.set(Some(app));
        pump_until(|a| a.views[MAIN].list.total == count && !a.views[MAIN].buffer.image.is_null())?;
        // Publish unmarked external data, then let the real message loop, worker
        // and SQLite write complete. Never call SendInput during this test.
        if private_clipboard {
            let data = Format::text("Windows 原生剪贴板").data;
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len());
            let bytes = GlobalLock(mem);
            assert!(!bytes.is_null());
            std::ptr::copy_nonoverlapping(data.as_ptr(), bytes.cast(), data.len());
            GlobalUnlock(mem);
            assert_ne!(OpenClipboard(main), 0);
            assert_ne!(EmptyClipboard(), 0);
            assert!(!SetClipboardData(CF_UNICODETEXT.into(), mem).is_null());
            CloseClipboard();
        } else {
            update(|a| {
                a.workers.run(|db| {
                    db.insert(&Clip::text("Windows 原生剪贴板"), None, 0)?;
                    Ok(Reply::Changed(String::new()))
                })
            });
        }
        pump_until(|a| a.views[MAIN].list.total == count + 1)?;
        update(|a| {
            assert_eq!(
                a.views[MAIN].list.current().unwrap().title,
                "Windows 原生剪贴板"
            );
            a.act(MAIN, Action::Pin);
        });
        pump_until(|a| a.views[MAIN].list.all_pinned())?;
        update(|a| {
            a.act(MAIN, Action::New);
            let v = &a.views[MAIN];
            os::set_text(v.title, "演示标题");
            os::set_text(v.body, "yuoclip-unique-text");
            a.act(MAIN, Action::Save);
        });
        pump_until(|a| a.views[MAIN].list.total == count + 2 && a.views[MAIN].page == Page::List)?;
        update(|a| {
            os::set_text(a.views[MAIN].search, "UNIQUE");
        });
        pump_until(|a| a.views[MAIN].list.total == 1)?;
        update(|a| {
            assert_eq!(a.views[MAIN].list.current().unwrap().title, "演示标题");
            a.act(MAIN, Action::Edit);
        });
        pump_until(|a| matches!(a.views[MAIN].page, Page::Edit(_)))?;
        update(|a| {
            assert_eq!(os::text(a.views[MAIN].body), "yuoclip-unique-text");
            os::set_text(a.views[MAIN].body, "新的正文");
            a.act(MAIN, Action::Save);
        });
        pump_until(|a| a.views[MAIN].list.total == 0)?;
        update(|a| a.act(MAIN, Action::ClearSearch));
        pump_until(|a| a.views[MAIN].list.total == count + 2)?;
        update(|a| {
            a.views[MAIN].status.clear();
            a.views[MAIN].repaint();
            a.quick(group, Target::default());
        });
        pump_until(|a| {
            a.views[QUICK].list.total == count
                && a.views.iter().all(|v| {
                    v.visible()
                        .filter_map(|n| v.list.row(n))
                        .filter(|r| r.kind == Kind::Image)
                        .all(|r| r.image.is_some() && matches!(a.thumbs.get(&r.id), Some(Some(_))))
                })
                && a.views[QUICK]
                    .hits
                    .iter()
                    .any(|(_, a)| *a == Action::Row(4))
        })?;
        check_chrome();
        for (i, h) in [main, quick].into_iter().enumerate() {
            update(|a| {
                let v = &mut a.views[i];
                v.scroll = v.max_scroll();
                v.repaint();
            });
            UpdateWindow(h);
            pump_until(|a| {
                a.views[i]
                    .visible()
                    .filter_map(|n| a.views[i].list.row(n))
                    .filter(|row| row.kind == Kind::Image)
                    .all(|row| matches!(a.thumbs.get(&row.id), Some(Some(_))))
            })?;
            update(|a| {
                let v = &mut a.views[i];
                assert!(
                    v.hits
                        .iter()
                        .any(|(_, act)| *act == Action::Row(v.list.total - 1))
                );
                assert!(v.hits.iter().all(|(r, act)| !matches!(act, Action::Row(_))
                    || r.1 >= v.row_top() && r.3 <= v.bottom()));
            });
            if std::env::var_os("YUOCLIP_TEST_IMAGES").is_some() {
                let start = Instant::now();
                for j in (0..100).rev() {
                    update(|a| {
                        let v = &mut a.views[i];
                        v.scroll = v.max_scroll() * j / 100;
                        v.repaint();
                    });
                    UpdateWindow(h);
                }
                GdiFlush();
                eprintln!("View {i}: 100 scroll paints {:?}", start.elapsed());
            }
            update(|a| a.views[i].scroll = 0);
        }
        for h in [main, quick] {
            os::invalidate(h);
            UpdateWindow(h);
        }
        update(|a| {
            for v in &a.views {
                assert!(v.flow.rect(1).0 > v.flow.rect(0).0);
                assert!(v.max_scroll() > 0);
                assert!(v.visible().len() < v.list.total);
                assert!(v.visible().any(|n| v.flow.rect(n).height() > 100));
            }
            snapshot(&a.views[MAIN], "main");
            snapshot(&a.views[QUICK], "quick");
            // Exercise an actual layered popup and its nested keyboard loop on
            // this private desktop. Esc remains queued as a safety exit.
            let mut menu = os::Menu::new(a.c);
            menu.entry("复制", Action::Copy);
            menu.entry("置顶", Action::Pin);
            for k in [VK_DOWN, VK_RETURN, VK_ESCAPE] {
                PostMessageW(quick, WM_KEYDOWN, k as _, 0);
            }
            assert_eq!(menu.show(quick), Some(Action::Copy));
            assert!(GetCapture().is_null());
            assert!(a.key(QUICK, VK_DOWN));
            assert_eq!(a.views[QUICK].list.cursor, 1);
            if private_clipboard {
                a.isolated = false;
                a.act(QUICK, Action::Paste);
                a.isolated = true;
            } else {
                a.act(QUICK, Action::Close);
            }
        });
        if private_clipboard {
            pump_until(|a| a.views[MAIN].status.contains("手动"))?;
            ensure!(
                yuoclip::clipboard::capture(
                    &Config::default().options(),
                    yuoclip::clipboard::Sequence::current()
                )?
                .is_none(),
                "重复捕获了自身回写"
            );
            assert_ne!(OpenClipboard(main), 0);
            let payload = GetClipboardData(CF_UNICODETEXT.into());
            assert!(!payload.is_null());
            let data = GlobalLock(payload);
            assert!(!data.is_null());
            let copied =
                yuoclip::model::utf16(std::slice::from_raw_parts(data.cast(), GlobalSize(payload)));
            GlobalUnlock(payload);
            CloseClipboard();
            assert_eq!(
                copied.split('\0').next(),
                Some("https://www.rust-lang.org/")
            );
        }
        update(|a| {
            a.act(MAIN, Action::Settings);
            a.act(MAIN, Action::Theme(2));
            a.views[MAIN].status.clear();
        });
        pump_until(|a| {
            a.views[MAIN]
                .hits
                .iter()
                .any(|(_, a)| *a == Action::SetTheme)
        })?;
        update(|a| snapshot(&a.views[MAIN], "settings"));
        let app = crate::APP.take().unwrap();
        app.shutdown();
        DestroyWindow(quick);
        DestroyWindow(main);
        let mut db = Store::open(&path)?;
        let (rows, total) = db.list(&Default::default(), 0, 20)?;
        assert_eq!(total, count + 2);
        assert!(rows[0].pinned);
        assert!(rows.iter().all(|r| r.count == 1));
        Ok(())
    }
}

// Optional test-only raster of our own offscreen back buffer, never the desktop.
fn snapshot(v: &View, name: &str) {
    unsafe {
        let Some(path) = std::env::var_os("YUOCLIP_TEST_IMAGES") else {
            return;
        };
        let mut obj = BITMAP::default();
        assert_ne!(
            GetObjectW(
                v.buffer.image,
                size_of::<BITMAP>() as i32,
                (&mut obj as *mut BITMAP).cast()
            ),
            0
        );
        let w = obj.bmWidth;
        let h = obj.bmHeight;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(v.h);
        assert_eq!(
            GetDIBits(
                dc,
                v.buffer.image,
                0,
                h as u32,
                bgra.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS
            ),
            h
        );
        ReleaseDC(v.h, dc);
        for pixel in bgra.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        image::save_buffer(
            PathBuf::from(path).join(format!("{name}.png")),
            &bgra,
            w as u32,
            h as u32,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}
