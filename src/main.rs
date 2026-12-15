#![windows_subsystem = "windows"]

mod config;
mod flow;
mod menu;
mod native;
mod paint;
mod render;
mod view;
mod worker;

use anyhow::{Context, Result, ensure};
use config::Config;
use paint::{Colors, Scale};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
};
use view::{MAIN, QUICK};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, Threading::CreateMutexW},
        UI::{Controls::*, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::w,
};
use yuoclip::store::Store;

const LAYOUT: u32 = WM_APP + 4;
const DEACTIVATE: u32 = WM_APP + 5;
const CHANGED: u32 = WM_APP + 6;
const COLORS: u32 = WM_APP + 7;
const RECOVER_TRAY: u32 = WM_APP + 8;
thread_local! {
    static APP: RefCell<Option<app::App>>=const { RefCell::new(None) };
    static QUICK_HWND:Cell<HWND>=const {Cell::new(null_mut())};
    static EDIT_COLORS:Cell<(u32,u32)>=const {Cell::new((0,0xffffff))};
    static TASKBAR_CREATED:Cell<u32>=const {Cell::new(0)};
    static DEFERRED:RefCell<VecDeque<(HWND,u32,usize,isize)>>=const {RefCell::new(VecDeque::new())};
}
fn main() {
    if let Err(e) = run() {
        native::alert(null_mut(), &format!("无法启动 YuoClip\n\n{e:#}"));
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    unsafe {
        let args = std::env::args_os().collect::<Vec<_>>();
        let has = |flag: &str| args.iter().any(|s| s == flag);
        let isolated = has("--isolated");
        let dir = if let Some(path) = std::env::var_os("YUOCLIPRUST_DATA").filter(|s| !s.is_empty())
        {
            PathBuf::from(path)
        } else {
            ensure!(!isolated, "隔离模式须指定临时数据目录 YUOCLIPRUST_DATA");
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("缺少 LOCALAPPDATA")?)
                .join("YuoClipRust")
        };
        std::fs::create_dir_all(&dir)?;
        let hash = blake3::hash(
            dir.canonicalize()?
                .to_string_lossy()
                .to_lowercase()
                .as_bytes(),
        )
        .to_hex();
        let class = format!("YuoClipRust.Main.{}", &hash[..16]);
        let mutex = CreateMutexW(null(), 0, native::wide(&format!("Local\\{class}")).as_ptr());
        ensure!(!mutex.is_null(), "无法创建单实例锁");
        let duplicate = GetLastError() == ERROR_ALREADY_EXISTS;
        let _mutex = OwnedHandle::from_raw_handle(mutex);
        if duplicate {
            for _ in 0..40 {
                let existing = FindWindowW(native::wide(&class).as_ptr(), null());
                if !existing.is_null() {
                    let mut pid = 0;
                    GetWindowThreadProcessId(existing, &mut pid);
                    AllowSetForegroundWindow(pid);
                    PostMessageW(existing, native::RAISE, 0, 0);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            return Ok(());
        }
        let co = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        });
        let cfg = Config::load(&dir)?;
        let colors = Colors::new(&cfg);
        let path = dir.join("history.db");
        let db = Store::open(&path)?;
        let main = native::window(&class, false, cfg.sizes[MAIN], Some(wnd_proc))?;
        let quick = native::window(native::QUICK_CLASS, true, cfg.sizes[QUICK], Some(wnd_proc))?;
        QUICK_HWND.set(quick);
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let workers = worker::Workers::start(main, &path, db)?;
        let mut app = app::App::new([main, quick], cfg, colors, workers, dir, isolated);
        app.init(has("--tray"))?;
        APP.set(Some(app));
        if IsWindowVisible(main) != 0 {
            native::invalidate(main);
            UpdateWindow(main);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let mut consumed = false;
            if matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
                let root = GetAncestor(msg.hwnd, GA_ROOT);
                if root == main || root == quick {
                    consumed = APP.with_borrow_mut(|a| {
                        a.as_mut()
                            .is_some_and(|a| a.key(usize::from(root == quick), msg.wParam as u16))
                    });
                    // Type-to-search moves focus on the first key. Route the first
                    // WM_CHAR to the same edit as the following letters.
                    if !consumed
                        && msg.hwnd == root
                        && native::focused(GetDlgItem(root, native::SEARCH))
                    {
                        msg.hwnd = GetDlgItem(root, native::SEARCH);
                    }
                }
            }
            if !consumed {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Native menus and dialogs may pump messages recursively. Replay owned events only
            // after the outer mutable borrow ends, never references into a WM_* payload.
            while let Some((h, m, w, l)) = DEFERRED.with_borrow_mut(|q| q.pop_front()) {
                dispatch(h, m, w, l);
            }
        }
        if let Some(app) = APP.take() {
            app.shutdown();
        }
        DestroyWindow(quick);
        DestroyWindow(main);
        if co >= 0 {
            CoUninitialize();
        }
        Ok(())
    }
}
fn dispatch(h: HWND, m: u32, w: usize, l: isize) -> Option<isize> {
    APP.with(|cell| {
        if let Ok(mut state) = cell.try_borrow_mut() {
            let app = state.as_mut()?;
            let view = usize::from(h == QUICK_HWND.get());
            app.message(view, m, w, l)
        } else {
            if matches!(
                m,
                WM_HOTKEY
                    | WM_CLIPBOARDUPDATE
                    | WM_DROPFILES
                    | worker::READY
                    | native::RAISE
                    | RECOVER_TRAY
                    | CHANGED
                    | LAYOUT
                    | DEACTIVATE
                    | COLORS
            ) {
                DEFERRED.with_borrow_mut(|q| q.push_back((h, m, w, l)));
                return Some(0);
            }
            None
        }
    })
}
unsafe extern "system" fn wnd_proc(h: HWND, m: u32, w: usize, l: isize) -> isize {
    unsafe {
        let quick = h == QUICK_HWND.get();
        match m {
            WM_NCCALCSIZE => {
                if w != 0 && IsZoomed(h) != 0 {
                    let info = &mut *(l as *mut NCCALCSIZE_PARAMS);
                    let mut monitor = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as _,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(
                        MonitorFromRect(&info.rgrc[0], MONITOR_DEFAULTTONEAREST),
                        &mut monitor,
                    ) != 0
                    {
                        info.rgrc[0] = monitor.rcWork;
                    }
                }
                return 0;
            }
            WM_NCHITTEST => return hit_test(h, l, quick),
            WM_GETMINMAXINFO => {
                let s = Scale(GetDpiForWindow(h) as i32);
                let mm = &mut *(l as *mut MINMAXINFO);
                mm.ptMinTrackSize = if quick {
                    POINT {
                        x: s.px(360),
                        y: s.px(360),
                    }
                } else {
                    POINT {
                        x: s.px(740),
                        y: s.px(480),
                    }
                };
                return 0;
            }
            WM_DPICHANGED => {
                let r = &*(l as *const RECT);
                SetWindowPos(
                    h,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                PostMessageW(h, LAYOUT, 0, 0);
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let (fg, bg) = EDIT_COLORS.get();
                let dc = w as HDC;
                SetTextColor(dc, paint::win(fg));
                SetBkColor(dc, paint::win(bg));
                SetDCBrushColor(dc, paint::win(bg));
                return GetStockObject(DC_BRUSH) as isize;
            }
            WM_COMMAND => {
                if w >> 16 == EN_CHANGE as usize && w as u16 == native::SEARCH as u16 {
                    PostMessageW(h, CHANGED, 0, 0);
                }
                if matches!((w >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) {
                    native::invalidate(h);
                }
                return 0;
            }
            WM_SIZE => {
                if w != SIZE_MINIMIZED as usize {
                    PostMessageW(h, LAYOUT, 0, 0);
                }
                return 0;
            }
            WM_ACTIVATE if quick && w as u16 == WA_INACTIVE as u16 => {
                PostMessageW(h, DEACTIVATE, 0, 0);
            }
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
                PostMessageW(h, COLORS, 0, 0);
            }
            _ if m != 0 && m == TASKBAR_CREATED.get() && !quick => {
                PostMessageW(h, RECOVER_TRAY, 0, 0);
                return 0;
            }
            _ => {}
        }
        if let Some(result) = dispatch(h, m, w, l) {
            return result;
        }
        DefWindowProcW(h, m, w, l)
    }
}
fn hit_test(h: HWND, lp: isize, quick: bool) -> isize {
    unsafe {
        let screen = native::point(lp);
        let mut p = screen;
        ScreenToClient(h, &mut p);
        let mut r = RECT::default();
        GetClientRect(h, &mut r);
        let s = Scale(GetDpiForWindow(h) as i32);
        let edge = s.px(4);
        if IsZoomed(h) == 0 {
            let (left, right) = (p.x < edge, p.x >= r.right - edge);
            if p.y < edge {
                return if left {
                    HTTOPLEFT
                } else if right {
                    HTTOPRIGHT
                } else {
                    HTTOP
                } as isize;
            }
            if p.y >= r.bottom - edge {
                return if left {
                    HTBOTTOMLEFT
                } else if right {
                    HTBOTTOMRIGHT
                } else {
                    HTBOTTOM
                } as isize;
            }
            if left || right {
                return if left { HTLEFT } else { HTRIGHT } as isize;
            }
        }
        if p.y < s.px(if quick { 40 } else { 48 })
            && p.x < r.right - s.px(if quick { 212 } else { 138 })
        {
            if quick && p.x < s.px(55) {
                return HTCLIENT as isize;
            }
            let edit = GetDlgItem(h, native::SEARCH);
            if !quick
                && IsWindowVisible(edit) != 0
                && (p.x - r.right / 2).abs() < s.px(410).min(r.right - s.px(370)) / 2
            {
                return HTCLIENT as isize;
            }
            return HTCAPTION as isize;
        }
        HTCLIENT as isize
    }
}
mod app;
