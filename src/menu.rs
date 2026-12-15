//! Non-activating, owned popups. All menu state stays on the stack in `show`;
//! neither the window procedure nor a nested dispatch borrows the application.
use crate::{
    native,
    paint::{Buffer, Canvas, Colors, Face, Fonts, Rect, Scale, mix},
    view::{Action, Scope},
};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};
use yuoclip::model::Kind;

const ROW: i32 = 34;
const GAP: i32 = 9;
const SHADOW: i32 = 14;
const INSET: i32 = SHADOW + 5;

pub(crate) struct Menu {
    colors: Colors,
    items: Vec<Item>,
    separator: bool,
    width: i32,
}
struct Item {
    label: String,
    action: Action,
    checked: bool,
    separator: bool,
    top: i32,
}

fn parts(label: &str) -> (&str, &str) {
    label.rsplit_once('\t').unwrap_or((label, ""))
}

// A bounded estimate for a 14 DIP CJK face. Canvas ellipsizes each column
// independently, even for very long group names or key combinations.
fn width(text: &str) -> i32 {
    text.chars()
        .take(48)
        .map(|ch| if ch.is_ascii() { 8 } else { 15 })
        .sum()
}

impl Menu {
    pub(crate) fn new(colors: Colors) -> Self {
        Self {
            colors,
            items: Vec::new(),
            separator: false,
            width: 212,
        }
    }
    pub(crate) fn entry(&mut self, label: &str, value: Action) {
        self.choice(label, value, false);
    }
    pub(crate) fn choice(&mut self, label: &str, value: Action, checked: bool) {
        let (name, key) = parts(label);
        let extra = if key.is_empty() { 0 } else { width(key) + 22 };
        self.width = self.width.max(86 + width(name) + extra).min(376);
        self.items.push(Item {
            label: label.to_owned(),
            action: value,
            checked,
            separator: self.separator,
            top: self.height() + if self.separator { GAP } else { 0 },
        });
        self.separator = false;
    }
    pub(crate) fn sep(&mut self) {
        self.separator = !self.items.is_empty();
    }
    fn height(&self) -> i32 {
        self.items.last().map_or(0, |item| item.top + ROW)
    }
    pub(crate) fn show(self, h: HWND) -> Option<Action> {
        let anchor = native::cursor();
        let (area, scale) = native::work_area(anchor);
        let mut panel = Panel::layout(self, area, scale)?;
        let mut surface = Surface::new(&panel, scale)?;
        let origin = surface.place(area, anchor);
        let popup = Popup::open(h, origin, &mut surface, &panel)?;
        popup.track(&mut panel, &mut surface)
    }
}

impl Item {
    fn icon(&self) -> u16 {
        use Action as A;
        match self.action {
            A::Manager | A::Scope(Scope::All) => 0xe77f,
            A::TextCommand(WM_COPY) => 0xe8c8,
            A::TextCommand(WM_CUT) => 0xe8c6,
            A::TextCommand(WM_PASTE) => 0xe77f,
            A::TextCommand(WM_CLEAR) => 0xe74d,
            A::TextCommand(WM_UNDO) => 0xe7a7,
            A::SelectAll => 0xe8b3,
            A::Quick => 0xe8a9,
            A::Settings => 0xe713,
            A::Pause if self.label.starts_with("恢复") => 0xe768,
            A::Pause => 0xe769,
            A::Quit => 0xe7e8,
            A::Data => 0xe74e,
            A::New => 0xe710,
            A::NewGroup => 0xe8f4,
            A::Groups => 0xe8f1,
            A::Move => 0xe8de,
            A::MoveTo(None) => 0xe738,
            A::Rename(_) | A::Edit => 0xe70f,
            A::Record(_) => 0xe765,
            A::Remove(_) | A::Delete => 0xe74d,
            A::Pin if self.label.starts_with("取消") => 0xe77a,
            A::PinnedOnly | A::Pin | A::Scope(Scope::Pinned) => 0xe718,
            A::Copy => 0xe8c8,
            A::Paste => 0xe77f,
            A::Preview => 0xe890,
            A::Period(_) => 0xe787,
            A::Sort(_) => 0xe8cb,
            A::Theme(_) => 0xe790,
            A::Accent(_) => 0xe771,
            A::Max(_) => 0xe81c,
            A::Mb(_) => 0xe7b8,
            A::Type(None) => 0xe71c,
            A::Type(Some(Kind::Text | Kind::Rtf)) => 0xe8a5,
            A::Type(Some(Kind::Link)) => 0xe71b,
            A::Type(Some(Kind::Image)) => 0xeb9f,
            A::Type(Some(Kind::Audio)) => 0xe8d6,
            A::Type(Some(Kind::Html)) => 0xe774,
            A::Type(Some(Kind::Custom)) => 0xe74c,
            _ => 0xe8b7,
        }
    }
}

struct Panel {
    menu: Menu,
    viewport: Rect,
    scroll: i32,
    hot: Option<usize>,
    pressed: Option<usize>,
}
impl Panel {
    fn layout(menu: Menu, area: RECT, scale: Scale) -> Option<Self> {
        if scale.0 <= 0 || menu.items.is_empty() {
            return None;
        }
        let available = |pixels| scale.dip(pixels) - 2 * INSET - 2;
        let w = (menu.width - 10).min(available(area.right - area.left));
        let h = menu.height().min(available(area.bottom - area.top));
        if w < 100 || h < ROW {
            return None;
        }
        Some(Self {
            menu,
            viewport: Rect(INSET, INSET, INSET + w, INSET + h),
            scroll: 0,
            hot: None,
            pressed: None,
        })
    }
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if !self.viewport.contains(x, y) {
            return None;
        }
        let y = y - INSET + self.scroll;
        let i = self.menu.items.partition_point(|r| r.top + ROW <= y);
        self.menu.items.get(i).filter(|r| r.top <= y).map(|_| i)
    }
    fn navigate(&mut self, key: u16) {
        let n = self.menu.items.len();
        let page = (self.viewport.height() / ROW).max(1) as usize;
        let i = match key {
            VK_HOME => 0,
            VK_END => n - 1,
            VK_DOWN => self.hot.map_or(0, |i| (i + 1) % n),
            VK_UP => self.hot.map_or(n - 1, |i| (i + n - 1) % n),
            VK_NEXT => self.hot.map_or(0, |i| (i + page).min(n - 1)),
            VK_PRIOR => self.hot.map_or(n - 1, |i| i.saturating_sub(page)),
            _ => return,
        };
        self.hot = Some(i);
        self.pressed = None;
        let top = self.menu.items[i].top;
        self.scroll = self.scroll.clamp(top + ROW - self.viewport.height(), top);
    }
    fn wheel(&mut self, delta: i32) {
        let max = self.menu.height() - self.viewport.height();
        let step = ROW * 3;
        self.scroll = (self.scroll - delta * step / WHEEL_DELTA as i32).clamp(0, max);
        self.pressed = None;
    }
    fn draw(&self, d: &Canvas) {
        let c = self.menu.colors;
        let v = self.viewport;
        d.fill(v.pad(-INSET, -INSET), c.panel, 0);
        d.clip(v);
        let items = &self.menu.items;
        let first = items.partition_point(|r| r.top + ROW <= self.scroll);
        for (i, item) in items.iter().enumerate().skip(first) {
            let y = v.1 + item.top - self.scroll;
            if y >= v.3 + GAP {
                break;
            }
            if item.separator {
                d.line(Rect(v.0 + 9, y - 5, v.2 - 9, y - 4), c.line);
            }
            let hot = self.hot == Some(i);
            let danger = matches!(
                item.action,
                Action::Remove(_) | Action::Delete | Action::TextCommand(WM_CLEAR)
            );
            let accent = if danger {
                if c.dark { 0xff999a } else { 0xc42b1c }
            } else {
                c.accent
            };
            if hot {
                let bg = mix(
                    c.hover,
                    accent,
                    if self.pressed == Some(i) { 0.15 } else { 0.06 },
                );
                d.fill(Rect(v.0, y + 1, v.2, y + ROW - 1), bg, 6);
            }
            let cell = |l, r| Rect(l, y, r, y + ROW);
            let ink = if danger { accent } else { c.fg };
            d.icon(
                cell(v.0 + 6, v.0 + 34),
                item.icon(),
                if hot || danger || item.checked {
                    accent
                } else {
                    c.muted
                },
            );
            let (name, key) = parts(&item.label);
            let mut end = v.2 - 12;
            if item.checked {
                d.icon(cell(end - 16, end + 2), 0xe73e, c.accent);
                end -= 26;
            }
            if !key.is_empty() {
                let left = end - width(key).min(v.width() / 2);
                d.text(cell(left, end), key, Face::Small, c.muted, DT_RIGHT);
                end = left - 12;
            }
            d.text(cell(v.0 + 40, end), name, Face::Regular, ink, DT_LEFT);
        }
        d.restore();
        let total = self.menu.height();
        if total > v.height() {
            let thumb = ((v.height() as i64).pow(2) / total as i64).max(16) as i32;
            let y = v.1
                + (self.scroll as i64 * (v.height() - thumb) as i64 / (total - v.height()) as i64)
                    as i32;
            d.fill(
                Rect(v.2, y, v.2 + 3, y + thumb),
                mix(c.panel, c.fg, 0.32),
                2,
            );
        }
    }
}

// UpdateLayeredWindow retains the last frame. Repaint only on interaction,
// without passing pointers to stack values through GWLP_USERDATA or WM_PAINT.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u32,
    size: SIZE,
    scale: Scale,
    fonts: Fonts,
    buffer: Buffer,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc); // deselect bitmap before freeing it
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}
impl Surface {
    fn new(panel: &Panel, scale: Scale) -> Option<Self> {
        let size = SIZE {
            cx: scale.px(panel.viewport.2 + INSET),
            cy: scale.px(panel.viewport.3 + INSET),
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as _,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut frame = Self {
                dc,
                size,
                bitmap: null_mut(),
                bits: null_mut(),
                scale,
                fonts: Fonts::new(scale),
                buffer: Buffer::default(),
            };
            let mut bits = null_mut();
            frame.bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if frame.bitmap.is_null() || bits.is_null() || SelectObject(dc, frame.bitmap).is_null()
            {
                return None;
            }
            frame.bits = bits.cast();
            Some(frame)
        }
    }
    fn place(&self, area: RECT, anchor: POINT) -> POINT {
        let margin = self.scale.px(SHADOW - 2);
        let axis = |p: i32, lo: i32, hi: i32, size: i32| {
            let start = if p - margin + size <= hi {
                p - margin
            } else {
                p + margin - size
            };
            start.clamp(lo, hi - size)
        };
        POINT {
            x: axis(anchor.x, area.left, area.right, self.size.cx),
            y: axis(anchor.y, area.top, area.bottom, self.size.cy),
        }
    }
    fn pixels(&mut self) -> &mut [u32] {
        // The selected top-down 32-bit DIB owns exactly cx * cy DWORDs;
        // no padding and no further GDI writes while the slice is borrowed.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.size.cx as usize * self.size.cy as usize)
        }
    }
    fn render(&mut self, panel: &Panel) -> Option<()> {
        let SIZE { cx, cy } = self.size;
        let canvas = self
            .buffer
            .begin(self.dc, cx, cy, self.scale, &self.fonts)?;
        panel.draw(&canvas);
        drop(canvas);
        // GDI writes BGRX; convert to premultiplied BGRA. Only the perimeter
        // needs the rounded-rectangle distance for the hairline and soft shadow.
        let c = panel.menu.colors;
        let edge = self.scale.px(SHADOW);
        let radius = self.scale.px(10);
        let inset = edge + radius;
        let line = mix(c.line, c.fg, 0.06);
        let opacity = if c.dark { 125.0 } else { 55.0 };
        for (y, row) in self.pixels().chunks_exact_mut(cx as usize).enumerate() {
            let y = y as i32;
            let dy = (inset - y.min(cy - 1 - y)).max(0);
            for (x, pixel) in row.iter_mut().enumerate() {
                let x = x as i32;
                let dx = (inset - x.min(cx - 1 - x)).max(0);
                if dx == 0 && dy == 0 {
                    *pixel |= 0xff000000;
                    continue;
                }
                let distance = ((dx * dx + dy * dy) as f32).sqrt() - radius as f32;
                *pixel = if distance < 0.0 {
                    *pixel | 0xff000000
                } else {
                    let coverage = (1.0 - distance).max(0.0);
                    let fade = (1.0 - distance / edge as f32).max(0.0);
                    let alpha = 255.0 * coverage + opacity * fade * fade * (1.0 - coverage);
                    ((alpha as u32) << 24) | mix(0, line, coverage)
                };
            }
        }
        Some(())
    }
    fn present(&mut self, hwnd: HWND, panel: &Panel) -> Option<()> {
        self.render(panel)?;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as _,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as _,
        };
        unsafe {
            (UpdateLayeredWindow(
                hwnd,
                null_mut(),
                null(),
                &self.size,
                self.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) != 0)
                .then_some(())
        }
    }
}

struct Popup {
    hwnd: HWND,
    owner: HWND,
    foreground: HWND,
    focus: HWND,
    origin: POINT,
}
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
            if IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
            if IsWindow(self.owner) != 0 {
                // A nested WM_PAINT may have been validated by DefWindowProc
                // while APP was borrowed. Repaint after unwinding instead.
                native::invalidate(self.owner);
                PostMessageW(self.owner, WM_NULL, 0, 0);
            }
        }
    }
}
unsafe extern "system" fn popup_proc(h: HWND, m: u32, w: usize, l: isize) -> isize {
    unsafe {
        match m {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as _,
            WM_CANCELMODE | WM_DPICHANGED | WM_DISPLAYCHANGE => {
                ShowWindow(h, SW_HIDE);
                0
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}
impl Popup {
    fn open(owner: HWND, origin: POINT, surface: &mut Surface, panel: &Panel) -> Option<Self> {
        unsafe {
            if IsWindow(owner) == 0 {
                return None;
            }
            let foreground = GetForegroundWindow();
            let focus = GetFocus();
            let class = WNDCLASSW {
                lpfnWndProc: Some(popup_proc),
                hInstance: GetModuleHandleW(null()),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: w!("YuoClipRust.Menu"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return None;
            }
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.lpszClassName,
                null(),
                WS_POPUP,
                origin.x,
                origin.y,
                surface.size.cx,
                surface.size.cy,
                owner,
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let popup = Self {
                hwnd,
                owner,
                foreground,
                focus,
                origin,
            };
            surface.present(hwnd, panel)?;
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetCapture(hwnd);
            SetCursor(class.hCursor);
            Some(popup)
        }
    }
    fn active(&self) -> bool {
        unsafe {
            IsWindowVisible(self.hwnd) != 0
                && IsWindow(self.owner) != 0
                && GetCapture() == self.hwnd
                && GetForegroundWindow() == self.foreground
                && GetFocus() == self.focus
        }
    }
    fn interrupts(&self, msg: &MSG) -> bool {
        match msg.message {
            WM_QUIT
            | WM_HOTKEY
            | WM_CLOSE
            | WM_SYSCOMMAND
            | WM_ENDSESSION
            | WM_DROPFILES
            | WM_CANCELMODE
            | native::RAISE => true,
            crate::DEACTIVATE => msg.hwnd == self.owner,
            // The shell also sends mouse moves while leaving the tray icon.
            native::TRAY => matches!(msg.lParam as u32, WM_LBUTTONUP | WM_RBUTTONUP),
            _ => false,
        }
    }
    fn track(&self, panel: &mut Panel, surface: &mut Surface) -> Option<Action> {
        let mut msg = MSG::default();
        let mut last_move = None;
        unsafe {
            while self.active() {
                // A sent message can destroy the popup or transfer activation
                // without posting anything. A bounded idle wait also covers that
                // case (a timer owned by the destroyed HWND would never wake us).
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE) == 0 {
                    if MsgWaitForMultipleObjectsEx(0, null(), 100, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                        == WAIT_FAILED
                    {
                        break;
                    }
                    continue;
                }
                // Leave these in the queue for the outer loop. In particular,
                // dispatching WM_CLOSE during the borrow could destroy the owner.
                if !self.active() || self.interrupts(&msg) {
                    break;
                }
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    continue;
                }
                // A new posted message can outrank input between both peeks.
                if self.interrupts(&msg) {
                    if msg.message == WM_QUIT {
                        PostQuitMessage(msg.wParam as _);
                    } else if PostMessageW(msg.hwnd, msg.message, msg.wParam, msg.lParam) == 0
                        && msg.message == WM_DROPFILES
                    {
                        windows_sys::Win32::UI::Shell::DragFinish(msg.wParam as _);
                    }
                    break;
                }
                let before = (panel.hot, panel.pressed, panel.scroll);
                match msg.message {
                    WM_KEYDOWN | WM_SYSKEYDOWN => match msg.wParam as u16 {
                        VK_ESCAPE | VK_MENU | VK_TAB => break,
                        VK_RETURN if self.active() => {
                            return panel.hot.map(|i| panel.menu.items[i].action);
                        }
                        key => panel.navigate(key),
                    },
                    WM_KEYFIRST..=WM_KEYLAST => (),
                    WM_MBUTTONDOWN | WM_XBUTTONDOWN => break,
                    WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_RBUTTONDOWN
                    | WM_LBUTTONUP | WM_RBUTTONUP => {
                        let s = surface.scale;
                        let (x, y) = if msg.hwnd == self.hwnd && msg.message != WM_MOUSEWHEEL {
                            let p = native::point(msg.lParam);
                            (s.dip(p.x), s.dip(p.y))
                        } else {
                            (
                                s.dip(msg.pt.x - self.origin.x),
                                s.dip(msg.pt.y - self.origin.y),
                            )
                        };
                        // Synthetic moves after a redraw must not override keyboard navigation.
                        if msg.message == WM_MOUSEMOVE && last_move == Some((x, y)) {
                            continue;
                        }
                        last_move = Some((x, y));
                        if msg.message == WM_MOUSEWHEEL {
                            panel.wheel((msg.wParam >> 16) as i16 as i32);
                        }
                        panel.hot = panel.hit(x, y);
                        match msg.message {
                            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                                if !panel.viewport.pad(-5, -5).contains(x, y) {
                                    break;
                                }
                                panel.pressed = panel.hot;
                            }
                            WM_LBUTTONUP | WM_RBUTTONUP => {
                                if let Some(i) =
                                    panel.pressed.take().filter(|i| panel.hot == Some(*i))
                                {
                                    return self.active().then_some(panel.menu.items[i].action);
                                }
                            }
                            _ => (),
                        }
                    }
                    _ => {
                        // main::dispatch uses try_borrow_mut and defers owned
                        // notifications (worker, clipboard, layout, etc.). Never
                        // call the outer keyboard preprocessor from this loop.
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                if before != (panel.hot, panel.pressed, panel.scroll) {
                    surface.present(self.hwnd, panel)?;
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn menu(theme: usize) -> Menu {
        Menu::new(Colors::new(&Config {
            theme,
            ..Default::default()
        }))
    }
    #[test]
    fn scroll_reveals_whole_actions_and_skips_separators() {
        let mut m = menu(1);
        m.sep();
        m.entry("全部", Action::Scope(Scope::All));
        m.sep();
        m.sep();
        for id in 1..=1000 {
            m.choice("研发 & 设计\t42", Action::Scope(Scope::Group(id)), id == 20);
        }
        m.sep();
        let area = RECT {
            left: -1024,
            top: -300,
            right: 0,
            bottom: 100,
        };
        let mut p = Panel::layout(m, area, Scale(144)).unwrap();
        assert_eq!(p.hit(INSET, INSET), Some(0));
        assert_eq!(p.hit(INSET, INSET + ROW), None);
        assert_eq!(p.hit(INSET, INSET + ROW + GAP), Some(1));
        assert_eq!(p.hit(INSET - 1, INSET + 10), None);
        p.navigate(VK_UP);
        assert_eq!(p.hot, Some(1000));
        assert_eq!(p.hit(INSET, p.viewport.3 - 1), Some(1000));
        p.navigate(VK_DOWN);
        assert_eq!(p.scroll, 0);
        p.navigate(VK_DOWN);
        assert_eq!(p.hot, Some(1));
        p.wheel(-120);
        assert_eq!(p.hit(INSET, INSET + GAP), Some(3));
        p.wheel(240);
        assert_eq!(p.scroll, 0);
    }
    #[test]
    fn offscreen_menu() {
        let area = RECT {
            left: -1920,
            top: -500,
            right: -320,
            bottom: 500,
        };
        for (theme, name, dpi) in [(1, "menu-light", 96), (2, "menu-dark", 144)] {
            let mut m = menu(theme);
            m.entry("粘贴\tEnter", Action::Paste);
            m.entry("复制\tCtrl+C", Action::Copy);
            m.entry("预览\t空格", Action::Preview);
            m.entry("编辑\tF2", Action::Edit);
            m.choice("置顶\tCtrl+P", Action::Pin, true);
            m.entry("移动到分组…", Action::Move);
            m.sep();
            m.entry("删除\tDel", Action::Delete);
            let mut panel = Panel::layout(m, area, Scale(dpi)).unwrap();
            panel.hot = Some(1);
            let mut frame = Surface::new(&panel, Scale(dpi)).unwrap();
            let point = frame.place(
                area,
                POINT {
                    x: area.right - 1,
                    y: area.bottom - 1,
                },
            );
            let SIZE { cx, cy } = frame.size;
            assert!(point.x >= area.left && point.x + cx <= area.right);
            assert!(point.y >= area.top && point.y + cy <= area.bottom);
            frame.render(&panel).unwrap();
            let pixels = frame.pixels();
            assert_eq!(pixels[0], 0);
            assert_eq!(pixels[(cy / 2 * cx + cx / 2) as usize] >> 24, 255);
            assert!(pixels.iter().any(|p| (1..255).contains(&(p >> 24))));
            if let Some(dir) = std::env::var_os("YUOCLIP_TEST_IMAGES") {
                let rgba: Vec<_> = pixels
                    .iter()
                    .flat_map(|p| {
                        let [a, r, g, b] = p.to_be_bytes();
                        let straight = |c: u8| (c as u16 * 255 / a.max(1) as u16).min(255) as u8;
                        [straight(r), straight(g), straight(b), a]
                    })
                    .collect();
                image::save_buffer(
                    std::path::PathBuf::from(dir).join(format!("{name}.png")),
                    &rgba,
                    cx as _,
                    cy as _,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
        }
    }
}
