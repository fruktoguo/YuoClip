//! The UI thread owns all HWNDs, hotkeys and shell integration.
use crate::{
    config::Hotkey,
    paint::{Rect, Scale},
};
use anyhow::{Result, ensure};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{LibraryLoader::GetModuleHandleW, Registry::*},
        UI::{
            Controls::{
                Dialogs::*, EM_GETSEL, EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETSEL, MARGINS,
                SetWindowTheme,
            },
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub const TRAY: u32 = WM_APP + 2;
pub const RAISE: u32 = WM_APP + 3;
pub const SEARCH: i32 = 101;
pub const TITLE: i32 = 102;
pub const BODY: i32 = 103;
pub const QUICK_CLASS: &str = "YuoClipRust.Quick";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn point(lp: isize) -> POINT {
    POINT {
        x: lp as i16 as i32,
        y: (lp >> 16) as i16 as i32,
    }
}
pub fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p);
    }
    p
}
pub fn work_area(pt: POINT) -> (RECT, Scale) {
    unsafe {
        let m = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        GetMonitorInfoW(m, &mut info);
        let mut dx = GetDpiForSystem();
        let mut dy = dx;
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (info.rcWork, Scale(dx as i32))
    }
}
pub fn icon(size: i32) -> HICON {
    unsafe {
        LoadImageW(
            GetModuleHandleW(null()),
            1usize as _,
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        )
    }
}
unsafe extern "system" fn edit_proc(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    _: usize,
) -> isize {
    unsafe {
        if msg == WM_CONTEXTMENU {
            return SendMessageW(GetParent(h), msg, h as usize, l);
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(h, Some(edit_proc), id);
        }
        DefSubclassProc(h, msg, w, l)
    }
}
pub fn window(class: &str, quick: bool, size: (i32, i32), proc: WNDPROC) -> Result<HWND> {
    unsafe {
        let name = wide(class);
        let hinstance = GetModuleHandleW(null());
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as _,
            style: CS_DBLCLKS,
            lpfnWndProc: proc,
            hInstance: hinstance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon(32),
            hIconSm: icon(16),
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        ensure!(
            RegisterClassExW(&wc) != 0,
            "窗口注册失败：{}",
            std::io::Error::last_os_error()
        );
        let (r, s) = work_area(cursor());
        let w = s
            .px(size.0.max(if quick { 360 } else { 740 }))
            .min(r.right - r.left);
        let h = s
            .px(size.1.max(if quick { 330 } else { 480 }))
            .min(r.bottom - r.top);
        // Never create a caption, even for the initial non-client calculation.
        let style = WS_POPUP
            | WS_THICKFRAME
            | WS_SYSMENU
            | if quick {
                0
            } else {
                WS_MINIMIZEBOX | WS_MAXIMIZEBOX
            };
        let flags = if quick {
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST
        } else {
            WS_EX_APPWINDOW
        };
        let hwnd = CreateWindowExW(
            flags,
            name.as_ptr(),
            if quick {
                w!("YuoClip · 快速粘贴")
            } else {
                w!("YuoClip")
            },
            style | WS_CLIPCHILDREN,
            (r.left + r.right - w) / 2,
            (r.top + r.bottom - h) / 2,
            w,
            h,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        ensure!(
            !hwnd.is_null(),
            "创建窗口失败：{}",
            std::io::Error::last_os_error()
        );
        for id in [SEARCH, TITLE, BODY] {
            let style = if id == BODY {
                WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32
            } else {
                ES_AUTOHSCROLL as u32
            };
            let child = CreateWindowExW(
                0,
                w!("EDIT"),
                null(),
                WS_CHILD | WS_TABSTOP | style,
                0,
                0,
                0,
                0,
                hwnd,
                id as HMENU,
                hinstance,
                null(),
            );
            ensure!(!child.is_null(), "无法初始化输入框");
            ensure!(
                SetWindowSubclass(child, Some(edit_proc), 1, 0) != 0,
                "无法初始化编辑菜单"
            );
            SendMessageW(
                child,
                EM_SETLIMITTEXT,
                if id == BODY { 64 * 1024 * 1024 } else { 4096 },
                0,
            );
            if id == SEARCH {
                SendMessageW(
                    child,
                    EM_SETCUEBANNER,
                    1,
                    if quick {
                        w!("搜索剪贴板")
                    } else {
                        w!("搜索内容、来源或文件名   (Ctrl+F)")
                    } as isize,
                );
            }
        }
        DragAcceptFiles(hwnd, !quick as i32);
        Ok(hwnd)
    }
}
pub fn style(hwnd: HWND, dark: bool, acrylic: bool, font: HFONT) {
    unsafe {
        for (key, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32),
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND),
            (
                DWMWA_SYSTEMBACKDROP_TYPE,
                if acrylic {
                    DWMSBT_TRANSIENTWINDOW
                } else {
                    DWMSBT_NONE
                },
            ),
        ] {
            DwmSetWindowAttribute(hwnd, key as u32, (&value as *const i32).cast(), 4);
        }
        DwmExtendFrameIntoClientArea(
            hwnd,
            &MARGINS {
                cyTopHeight: 1,
                ..Default::default()
            },
        );
        for id in [SEARCH, TITLE, BODY] {
            let c = GetDlgItem(hwnd, id);
            SetWindowTheme(
                c,
                if dark {
                    w!("DarkMode_Explorer")
                } else {
                    w!("Explorer")
                },
                null(),
            );
            SendMessageW(c, WM_SETFONT, font as usize, 1);
            invalidate(c);
        }
        invalidate(hwnd);
    }
}
pub fn invalidate(h: HWND) {
    unsafe {
        InvalidateRect(h, null(), 0);
    }
}
pub fn focus(h: HWND) {
    unsafe {
        SetFocus(h);
    }
}
pub fn focused(h: HWND) -> bool {
    unsafe { GetFocus() == h }
}
pub fn visible(h: HWND) -> bool {
    unsafe { IsWindowVisible(h) != 0 && IsIconic(h) == 0 }
}
pub fn text(h: HWND) -> String {
    unsafe {
        let mut buf = vec![0; GetWindowTextLengthW(h).max(0) as usize + 1];
        let len = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as _);
        String::from_utf16_lossy(&buf[..len as usize])
    }
}
pub fn set_text(h: HWND, s: &str) {
    unsafe {
        SetWindowTextW(h, wide(s).as_ptr());
    }
}
pub fn select_all(h: HWND) {
    unsafe {
        SetFocus(h);
        SendMessageW(h, EM_SETSEL, 0, -1);
    }
}
pub fn selection(h: HWND) -> (usize, usize) {
    unsafe {
        let (mut a, mut b) = (0u32, 0u32);
        SendMessageW(
            h,
            EM_GETSEL,
            &mut a as *mut u32 as usize,
            &mut b as *mut u32 as isize,
        );
        (a as usize, b as usize)
    }
}
pub fn layout(h: HWND, s: Scale, area: Option<Rect>) {
    unsafe {
        if let Some(r) = area {
            let r = s.rect(r);
            MoveWindow(
                h,
                r.left,
                r.top,
                (r.right - r.left).max(1),
                (r.bottom - r.top).max(1),
                1,
            );
            ShowWindow(h, SW_SHOWNA);
        } else {
            ShowWindow(h, SW_HIDE);
        }
    }
}
pub fn modifiers() -> u32 {
    let down = |k: u16| unsafe { GetKeyState(k as i32) < 0 };
    u32::from(down(VK_MENU))
        | (u32::from(down(VK_CONTROL)) << 1)
        | (u32::from(down(VK_SHIFT)) << 2)
        | (u32::from(down(VK_LWIN) || down(VK_RWIN)) << 3)
}
pub fn register(h: HWND, id: i32, key: Hotkey) -> bool {
    unsafe { RegisterHotKey(h, id, key.modifiers | MOD_NOREPEAT, key.key) != 0 }
}

pub fn dark_system() -> bool {
    unsafe {
        let mut light = 1u32;
        let mut bytes = 4;
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut bytes,
        );
        light == 0
    }
}
const RUN: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
pub fn startup() -> bool {
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            w!("YuoClipRust"),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        ) == 0
    }
}
pub fn set_startup(on: bool) -> Result<()> {
    unsafe {
        let result = if on {
            let s = wide(&format!(
                "\"{}\" --tray",
                std::env::current_exe()?.display()
            ));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                w!("YuoClipRust"),
                REG_SZ,
                s.as_ptr().cast(),
                (s.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("YuoClipRust"))
        };
        ensure!(result == 0, "无法更改开机启动：{result}");
        Ok(())
    }
}
fn fill_wide(buf: &mut [u16], s: &str) {
    for (dest, c) in buf.iter_mut().rev().skip(1).rev().zip(s.encode_utf16()) {
        *dest = c;
    }
}
pub fn tray(hwnd: HWND, action: u32, paused: bool, message: &str) -> bool {
    unsafe {
        let mut n = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as _,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: icon(16),
            ..Default::default()
        };
        fill_wide(
            &mut n.szTip,
            if paused {
                "YuoClip · 已暂停"
            } else {
                "YuoClip · 剪贴板管理器"
            },
        );
        if !message.is_empty() {
            n.uFlags |= NIF_INFO;
            n.dwInfoFlags = NIIF_INFO;
            fill_wide(&mut n.szInfoTitle, "YuoClip");
            fill_wide(&mut n.szInfo, message);
        }
        Shell_NotifyIconW(action, &n) != 0
    }
}
pub fn confirm(h: HWND, msg: &str) -> bool {
    unsafe {
        MessageBoxW(
            h,
            wide(msg).as_ptr(),
            w!("YuoClip"),
            MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2,
        ) == IDYES
    }
}
pub fn alert(h: HWND, msg: &str) {
    unsafe {
        MessageBoxW(
            h,
            wide(msg).as_ptr(),
            w!("YuoClip"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub(crate) use crate::menu::Menu;

pub fn choose_db(h: HWND, save: bool) -> Option<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        if save {
            fill_wide(
                &mut buf,
                &format!(
                    "YuoClip-{}.db",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                ),
            );
        }
        let mut of = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as _,
            hwndOwner: h,
            lpstrFilter: w!("剪贴板数据库\0*.db;*.sqlite;*.zdb;*.bak;*.yuoclip\0所有文件\0*.*\0"),
            lpstrFile: buf.as_mut_ptr(),
            nMaxFile: buf.len() as _,
            lpstrDefExt: w!("db"),
            Flags: OFN_EXPLORER
                | OFN_NOCHANGEDIR
                | OFN_PATHMUSTEXIST
                | if save {
                    OFN_OVERWRITEPROMPT
                } else {
                    OFN_FILEMUSTEXIST
                },
            ..Default::default()
        };
        let ok = if save {
            GetSaveFileNameW(&mut of)
        } else {
            GetOpenFileNameW(&mut of)
        };
        if ok == 0 {
            return None;
        }
        Some(OsString::from_wide(&buf[..buf.iter().position(|c| *c == 0)?]).into())
    }
}
pub fn open_dir(h: HWND, path: &Path) {
    unsafe {
        ShellExecuteW(
            h,
            w!("open"),
            wide(&path.to_string_lossy()).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}
pub fn files(handle: HDROP) -> Vec<PathBuf> {
    unsafe {
        let count = DragQueryFileW(handle, u32::MAX, null_mut(), 0);
        let mut paths = Vec::new();
        for i in 0..count {
            let n = DragQueryFileW(handle, i, null_mut(), 0);
            let mut buf = vec![0u16; n as usize + 1];
            if DragQueryFileW(handle, i, buf.as_mut_ptr(), n + 1) > 0 {
                paths.push(OsString::from_wide(&buf[..n as usize]).into());
            }
        }
        DragFinish(handle);
        paths
    }
}
