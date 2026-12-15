use super::*;
use Action as A;
use windows_sys::Win32::UI::Input::Ime::{
    GCS_COMPSTR, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext,
};

fn composing(hwnd: HWND) -> bool {
    unsafe {
        let context = ImmGetContext(hwnd);
        if context.is_null() {
            return false;
        }
        let active = ImmGetCompositionStringW(context, GCS_COMPSTR, null_mut(), 0) > 0;
        ImmReleaseContext(hwnd, context);
        active
    }
}
impl App {
    pub fn key(&mut self, i: usize, key: u16) -> bool {
        let mods = os::modifiers();
        let ctrl = mods & MOD_CONTROL != 0;
        let shift = mods & MOD_SHIFT != 0;
        let v = &mut self.views[i];
        let page = v.page;
        if key == VK_PROCESSKEY || composing(unsafe { GetFocus() }) {
            return false;
        }
        if key == VK_ESCAPE {
            let act = if page != Page::List {
                A::Back
            } else if i == QUICK {
                A::Close
            } else if !v.list.query.search.is_empty() {
                A::ClearSearch
            } else {
                A::Close
            };
            self.act(i, act);
            return true;
        }
        if let Page::Record(group) = page {
            if matches!(
                key,
                VK_MENU
                    | VK_SHIFT
                    | VK_CONTROL
                    | VK_LWIN
                    | VK_RWIN
                    | VK_LSHIFT
                    | VK_RSHIFT
                    | VK_LMENU
                    | VK_RMENU
                    | VK_LCONTROL
                    | VK_RCONTROL
            ) {
                return true;
            }
            if key == VK_DELETE && group != 0 {
                self.cfg.group_keys.remove(&group);
            } else {
                if mods == 0 {
                    v.hint("请同时按下修饰键");
                    return true;
                }
                let shortcut = Hotkey {
                    modifiers: mods,
                    key: key.into(),
                };
                if (group != 0 && shortcut == self.cfg.hotkey)
                    || self
                        .cfg
                        .group_keys
                        .iter()
                        .any(|(&g, &k)| g != group && k == shortcut)
                {
                    v.hint("与已有的快捷键冲突");
                    return true;
                }
                if !self.isolated {
                    if !os::register(v.h, 0xafe, shortcut) {
                        v.hint("此快捷键已被占用，请更换");
                        return true;
                    }
                    unsafe {
                        UnregisterHotKey(v.h, 0xafe);
                    }
                }
                if group == 0 {
                    self.cfg.hotkey = shortcut;
                } else {
                    self.cfg.group_keys.insert(group, shortcut);
                }
            }
            v.leave_form();
            self.bind();
            self.persist();
            self.notice("快捷键已更新");
            return true;
        }
        if page.form() {
            if (key == VK_TAB || key == VK_RETURN && !ctrl && os::focused(v.title))
                && os::visible(v.title)
                && os::visible(v.body)
            {
                os::focus(if os::focused(v.title) {
                    v.body
                } else {
                    v.title
                });
                return true;
            }
            if ctrl && key == VK_A {
                let field = unsafe { GetFocus() };
                if field == v.title || field == v.body {
                    os::select_all(field);
                    return true;
                }
            }
            if (key == VK_RETURN && (ctrl || matches!(page, Page::Group(_))))
                || (key == VK_S && ctrl)
            {
                self.act(i, A::Save);
                return true;
            }
            return false;
        }
        if i == MAIN && ctrl && matches!(key, VK_1..=VK_7) {
            self.act(i, A::Scope(NAV[(key - VK_1) as usize].0));
            return true;
        }
        if i == MAIN && ctrl && key == VK_OEM_COMMA {
            self.act(i, A::Settings);
            return true;
        }
        if i == MAIN && ctrl && key == VK_OEM_3 {
            self.act(i, A::Quick);
            return true;
        }
        if page != Page::List {
            let delta = match key {
                VK_DOWN => 68,
                VK_UP => -68,
                VK_NEXT => v.height / 2,
                VK_PRIOR => -v.height / 2,
                _ => return false,
            };
            v.prefs_scroll += delta;
            v.clamp_scroll();
            v.repaint();
            return true;
        }
        let search = os::focused(v.search);
        if key == VK_TAB {
            os::focus(if search { v.h } else { v.search });
            return true;
        }
        if ctrl && key == VK_A && search {
            os::select_all(v.search);
            return true;
        }
        if ctrl && key == VK_C && search {
            let (a, b) = os::selection(v.search);
            if a != b {
                return false;
            }
        }
        if key == VK_DELETE && search && (i == MAIN || !v.list.query.search.is_empty()) {
            return false;
        }
        if i == QUICK && ctrl && matches!(key, VK_1..=VK_9) {
            let n = (key - VK_1) as usize;
            if !v.list.searching && v.list.row(n).is_some() {
                v.go(n, false, &self.workers);
                self.act(i, A::Paste);
            }
            return true;
        }
        if i == QUICK && key == VK_RETURN {
            self.act(i, A::Paste);
            return true;
        }
        let last = v.list.total.saturating_sub(1);
        let cur = v.list.cursor;
        let step = v.rows_visible();
        let edge = if search && i == QUICK && matches!(key, VK_LEFT | VK_RIGHT) {
            let (a, b) = os::selection(v.search);
            a == b
                && (key == VK_LEFT && a == 0
                    || key == VK_RIGHT && a == v.list.query.search.encode_utf16().count())
        } else {
            false
        };
        let next = match key {
            VK_HOME if !search || i == QUICK => Some(0),
            VK_END if !search || i == QUICK => Some(last),
            VK_UP => Some(if cur == 0 { last } else { cur - 1 }),
            VK_DOWN => Some(if cur >= last { 0 } else { cur + 1 }),
            VK_LEFT if edge || !search => Some(cur.saturating_sub(1)),
            VK_RIGHT if edge || !search => Some((cur + 1).min(last)),
            VK_NEXT => Some((cur + step).min(last)),
            VK_PRIOR => Some(cur.saturating_sub(step)),
            _ => None,
        };
        if let Some(n) = next {
            if i == MAIN {
                os::focus(v.h);
            }
            v.go(n, shift, &self.workers);
            return true;
        }
        let action = match key {
            VK_F if ctrl => A::Search,
            VK_F3 => A::Search,
            VK_F2 => A::Edit,
            VK_C if ctrl => A::Copy,
            VK_P if ctrl => A::Pin,
            VK_N if ctrl => A::New,
            VK_DELETE => A::Delete,
            VK_SPACE if !search => A::Preview,
            VK_F5 => {
                v.reload(&self.workers, false);
                return true;
            }
            VK_RETURN
                if v.list
                    .current()
                    .is_some_and(|r| matches!(r.kind, Kind::Image | Kind::Audio | Kind::File)) =>
            {
                A::Preview
            }
            VK_RETURN => A::Edit,
            VK_APPS => A::Context,
            _ => {
                if !search
                    && !ctrl
                    && (mods & MOD_ALT == 0)
                    && matches!(key,VK_0..=VK_Z|VK_OEM_1..=VK_OEM_8)
                {
                    os::focus(v.search);
                }
                return false;
            }
        };
        if !v.list.searching || action == A::Search {
            self.act(i, action);
        }
        true
    }
    pub(super) fn mouse(&mut self, i: usize, m: u32, w: usize, l: isize) {
        unsafe {
            let v = &mut self.views[i];
            let mut p = os::point(l);
            if m == WM_MOUSEWHEEL {
                ScreenToClient(v.h, &mut p);
            }
            let (x, y) = (v.scale.dip(p.x), v.scale.dip(p.y));
            let hit = v.hit(x, y);
            match m {
                WM_MOUSELEAVE => {
                    v.hover = A::None;
                    v.repaint();
                }
                WM_MOUSEMOVE => {
                    if let Some(drag) = v.drag {
                        match drag {
                            Drag::Scroll(start, origin) => {
                                let max = v.max_scroll();
                                let track = v.bottom()
                                    - if v.page == Page::List {
                                        v.row_top()
                                    } else {
                                        96
                                    };
                                let size = ((track as f64 * track as f64 / (max + track) as f64)
                                    as i32)
                                    .max(27);
                                let pos = origin
                                    .saturating_add(
                                        ((y - start) as f64 * max as f64
                                            / (track - size).max(1) as f64)
                                            as i32,
                                    )
                                    .clamp(0, max);
                                if v.page == Page::List {
                                    v.scroll = pos;
                                    v.load(&self.workers);
                                } else {
                                    v.prefs_scroll = pos;
                                }
                            }
                        }
                        v.repaint();
                        return;
                    }
                    if hit != v.hover {
                        v.hover = hit;
                        v.repaint();
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: v.h,
                            dwHoverTime: 0,
                        };
                        TrackMouseEvent(&mut track);
                    }
                }
                WM_MOUSEWHEEL => {
                    let wheel = (w >> 16) as i16 as i32;
                    if x < v.side && v.side > 110 && y >= 351 && !self.groups.is_empty() {
                        v.group_scroll = (v.group_scroll as i32 - wheel.signum())
                            .clamp(0, self.groups.len().saturating_sub(1) as i32)
                            as usize;
                    } else if v.page == Page::List {
                        v.scroll = v.scroll.saturating_sub(wheel);
                        v.hover = A::None;
                        v.hits.clear();
                        v.clamp_scroll();
                        v.load(&self.workers);
                    } else if !v.page.form() {
                        v.prefs_scroll -= wheel;
                        v.clamp_scroll();
                    }
                    v.repaint();
                }
                WM_CAPTURECHANGED => {
                    v.drag = None;
                    v.pressed = A::None;
                    v.repaint();
                }
                WM_LBUTTONDOWN => {
                    let mods = os::modifiers();
                    v.pressed = hit;
                    SetCapture(v.h);
                    match hit {
                        A::Scroll => {
                            v.drag = Some(Drag::Scroll(
                                y,
                                if v.page == Page::List {
                                    v.scroll
                                } else {
                                    v.prefs_scroll
                                },
                            ))
                        }
                        A::Row(n) if !v.list.searching => {
                            if i == MAIN {
                                os::focus(v.h);
                            }
                            v.list
                                .select(n, mods & MOD_CONTROL != 0, mods & MOD_SHIFT != 0);
                            if i == MAIN && mods == 0 {
                                let text = v
                                    .list
                                    .current()
                                    .filter(|r| matches!(r.kind, Kind::Text | Kind::Link))
                                    .map(|r| r.id);
                                if text.is_some() && text == self.previous && !self.isolated {
                                    self.workers.copy(v.list.ids());
                                }
                                self.previous = text;
                            }
                        }
                        _ => {}
                    }
                    v.repaint();
                }
                WM_LBUTTONUP => {
                    let action = v.pressed;
                    v.pressed = A::None;
                    v.drag = None;
                    ReleaseCapture();
                    v.repaint();
                    if hit != action {
                        return;
                    }
                    if let A::Card(n, tool) = hit {
                        if !v.list.searching && v.list.row(n).is_some() {
                            v.list.select(n, false, false);
                            self.act(
                                i,
                                match tool {
                                    CardTool::Copy => A::Copy,
                                    CardTool::Pin => A::Pin,
                                    CardTool::Delete => A::Delete,
                                },
                            );
                        }
                    } else if let A::Row(n) = hit {
                        if i == QUICK
                            && !v.list.searching
                            && v.list.cursor == n
                            && v.list.row(n).is_some()
                        {
                            self.act(i, A::Paste);
                        }
                    } else {
                        self.act(i, hit);
                    }
                }
                WM_LBUTTONDBLCLK if i == MAIN => {
                    if let A::Row(n) = hit {
                        v.list.select(n, false, false);
                        let preview = v.list.current().is_some_and(|r| {
                            matches!(r.kind, Kind::Image | Kind::File | Kind::Audio)
                        });
                        self.act(i, if preview { A::Preview } else { A::Edit });
                    }
                }
                WM_RBUTTONUP => match hit {
                    A::Row(n) | A::Card(n, _) if !v.list.searching => {
                        if !v.list.selected.contains_key(&n) {
                            v.list.select(n, false, false);
                        }
                        v.repaint();
                        self.act(i, A::Context);
                    }
                    A::Scope(Scope::Group(id)) if i == MAIN => self.group_menu(i, id),
                    _ if v.page == Page::List => self.act(i, A::More),
                    _ => {}
                },
                _ => {}
            }
        }
    }
}
