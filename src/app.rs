use crate::{
    config::{Config, Hotkey},
    native as os,
    paint::{Buffer, Colors},
    render::Scene,
    view::*,
    worker::{self, Reply, Workers},
};
use anyhow::{Result, ensure};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::DataExchange::*,
    UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
use yuoclip::{
    clipboard::Target,
    media::{self, Frame},
    model::{Clip, Group, Kind},
};
mod commands;
mod input;
#[cfg(test)]
mod tests;

pub struct App {
    views: [View; 2],
    cfg: Config,
    c: Colors,
    workers: Workers,
    dir: PathBuf,
    path: String,
    db_size: i64,
    groups: Vec<Group>,
    target: Target,
    previous: Option<i64>,
    paused: bool,
    startup: bool,
    isolated: bool,
    registered: Vec<i64>,
    thumbs: HashMap<i64, Option<Frame>>,
    scaled: [HashMap<i64, Buffer>; 2],
    onscreen: [HashSet<i64>; 2],
    fifo: VecDeque<i64>,
    tray: bool,
    listening: bool,
    last_sequence: u32,
    playing: Option<i64>,
    audio_file: Option<tempfile::NamedTempFile>,
}
impl App {
    pub fn new(
        handles: [HWND; 2],
        cfg: Config,
        c: Colors,
        workers: Workers,
        dir: PathBuf,
        isolated: bool,
    ) -> Self {
        crate::EDIT_COLORS.set((c.fg, c.edit));
        let views = std::array::from_fn(|i| View::new(handles[i], i, &cfg, c));
        Self {
            views,
            cfg,
            c,
            workers,
            path: dir.to_string_lossy().into_owned(),
            dir,
            isolated,
            db_size: 0,
            groups: vec![],
            target: Target::default(),
            previous: None,
            paused: isolated,
            startup: os::startup(),
            registered: vec![],
            thumbs: HashMap::new(),
            scaled: Default::default(),
            onscreen: Default::default(),
            fifo: VecDeque::new(),
            tray: false,
            listening: false,
            last_sequence: 0,
            playing: None,
            audio_file: None,
        }
    }
    fn main(&self) -> HWND {
        self.views[MAIN].h
    }
    pub fn init(&mut self, tray_only: bool) -> Result<()> {
        if !self.isolated {
            self.tray = os::tray(self.main(), NIM_ADD, false, "");
            self.listening = unsafe { AddClipboardFormatListener(self.main()) != 0 };
            self.paused = !self.listening;
            self.bind();
            if !self.listening {
                self.notice("监听注册失败，请从设置中恢复监听");
            }
        }
        self.workers.groups();
        if !tray_only || !self.tray {
            self.manager(Page::List);
        }
        Ok(())
    }
    pub fn shutdown(mut self) {
        self.stop_audio();
        self.unbind();
        if self.tray {
            os::tray(self.main(), NIM_DELETE, false, "");
        }
        if self.listening {
            unsafe {
                RemoveClipboardFormatListener(self.main());
            }
        }
        if !self.isolated {
            let _ = self.cfg.save(&self.dir);
        }
        self.workers.close();
    }
    fn notice(&mut self, text: &str) {
        for v in &mut self.views {
            v.hint(text);
        }
        if self.tray && !self.views.iter().any(|v| os::visible(v.h)) {
            os::tray(self.main(), NIM_MODIFY, self.paused, text);
        }
    }
    fn persist(&mut self) {
        if !self.isolated
            && let Err(e) = self.cfg.save(&self.dir)
        {
            self.notice(&format!("设置未保存：{e}"));
        }
    }
    fn unbind(&mut self) {
        for i in 0..self.registered.len() {
            unsafe {
                UnregisterHotKey(self.main(), i as i32 + 1);
            }
        }
        self.registered.clear();
    }
    fn bind(&mut self) {
        self.unbind();
        if self.isolated {
            return;
        }
        let mut failed = Vec::new();
        for (id, key) in std::iter::once((0, self.cfg.hotkey))
            .chain(self.cfg.group_keys.iter().map(|(&g, &k)| (g, k)))
        {
            if os::register(self.main(), self.registered.len() as i32 + 1, key) {
                self.registered.push(id);
            } else {
                failed.push(key.to_string());
            }
        }
        if !failed.is_empty() {
            self.notice(&format!(
                "快捷键 {} 已被占用，请在设置中重新录制",
                failed.join("、")
            ));
        }
    }
    fn theme(&mut self) {
        self.c = Colors::new(&self.cfg);
        crate::EDIT_COLORS.set((self.c.fg, self.c.edit));
        for v in &self.views {
            v.style(&self.cfg, self.c);
        }
    }
    fn manager(&mut self, page: Page) {
        unsafe {
            if os::visible(self.views[QUICK].h) {
                self.hide(QUICK, false);
            }
            if page == Page::Data {
                self.db_size = ["history.db", "history.db-wal"]
                    .iter()
                    .filter_map(|p| self.dir.join(p).metadata().ok())
                    .map(|m| m.len() as i64)
                    .sum();
            }
            let v = &mut self.views[MAIN];
            if !v.page.form() {
                v.page = page;
                v.prefs_scroll = 0;
            }
            v.layout();
            ShowWindow(
                v.h,
                if IsIconic(v.h) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(v.h);
            if !v.page.form() {
                os::focus(v.h);
            }
            if v.page == Page::List {
                v.reload(&self.workers, false);
            }
        }
    }
    fn quick(&mut self, group: i64, target: Target) {
        unsafe {
            let v = &mut self.views[QUICK];
            if !os::visible(v.h) {
                self.target = target;
            }
            if v.page.form() {
                os::focus(v.h);
                return;
            }
            v.list = History {
                generation: v.list.generation,
                ..Default::default()
            };
            if group != 0 {
                v.list.set_scope(Scope::Group(group));
            }
            os::set_text(v.search, "");
            v.status.clear();
            v.layout();
            let p = os::cursor();
            let (area, s) = os::work_area(p);
            let (width, height) = self.cfg.sizes[QUICK];
            let width = s.px(width).min(area.right - area.left);
            let height = s.px(height).min(area.bottom - area.top);
            let x = (p.x + s.px(9)).clamp(area.left, area.right - width);
            let y = (p.y + s.px(9)).clamp(area.top, area.bottom - height);
            SetWindowPos(v.h, HWND_TOPMOST, x, y, width, height, SWP_SHOWWINDOW);
            SetForegroundWindow(v.h);
            os::focus(v.search);
            v.reload(&self.workers, true);
        }
    }
    fn hide(&mut self, i: usize, restore: bool) {
        if i == MAIN && !self.tray {
            unsafe {
                PostQuitMessage(0);
            }
            return;
        }
        if i == QUICK && restore {
            self.target.restore();
        }
        self.workers.thumbnails(i, Vec::new());
        self.scaled[i].clear();
        self.onscreen[i].clear();
        self.trim_thumbnails();
        let v = &mut self.views[i];
        unsafe {
            ShowWindow(v.h, SW_HIDE);
        }
        v.buffer = Buffer::default();
        v.list.enter_after_search = false;
        v.stop(SEARCH_TIMER);
        if v.page.form() {
            v.leave_form();
            self.stop_audio();
        }
    }
    fn trim_thumbnails(&mut self) {
        // On very wide displays never evict another visible tile to make
        // room for the one being painted: that would loop forever.
        while self.fifo.len() > 128 {
            let Some(pos) = self
                .fifo
                .iter()
                .position(|id| !self.onscreen.iter().any(|set| set.contains(id)))
            else {
                break;
            };
            if let Some(id) = self.fifo.remove(pos) {
                self.thumbs.remove(&id);
            }
        }
    }
    fn paint(&mut self, i: usize) {
        unsafe {
            let v = &mut self.views[i];
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(v.h, &mut ps);
            let mut r = RECT::default();
            GetClientRect(v.h, &mut r);
            if !dc.is_null()
                && let Some(canvas) = v.buffer.begin(dc, r.right, r.bottom, v.scale, &v.fonts)
            {
                let scene = Scene {
                    v,
                    d: &canvas,
                    c: self.c,
                    cfg: &self.cfg,
                    groups: &self.groups,
                    paused: self.paused,
                    startup: self.startup,
                    path: &self.path,
                    db_size: self.db_size,
                    thumbs: &self.thumbs,
                    scaled: &mut self.scaled[i],
                    hits: vec![],
                };
                v.hits = scene.draw();
            }
            EndPaint(v.h, &ps);
            let mut missing = vec![];
            let onscreen = &mut self.onscreen[i];
            onscreen.clear();
            if v.page == Page::List {
                for n in v.visible().rev() {
                    let Some(row) = v.list.row(n) else { continue };
                    if row.kind == Kind::Image && v.flow.rect(n).3 > v.scroll {
                        onscreen.insert(row.id);
                        if !self.thumbs.contains_key(&row.id) {
                            missing.push(row.id);
                        }
                    }
                }
            }
            self.scaled[i].retain(|id, _| onscreen.contains(id));
            self.trim_thumbnails();
            self.workers.thumbnails(i, missing);
        }
    }
    fn refresh(&mut self) {
        self.workers.groups();
        for v in &mut self.views {
            if v.page == Page::List && os::visible(v.h) {
                v.reload(&self.workers, false);
            }
        }
    }
    fn replies(&mut self) {
        while let Ok(reply) = self.workers.replies.try_recv() {
            match reply {
                Reply::Page {
                    view,
                    generation,
                    offset,
                    rows,
                    stats,
                } => {
                    let v = &mut self.views[view];
                    if v.list.generation != generation || v.list.searching {
                        continue;
                    }
                    v.receive(offset, rows, stats, &self.workers);
                    if v.list.enter_after_search && v.list.current().is_some() {
                        v.list.enter_after_search = false;
                        self.act(view, Action::Paste);
                    } else if stats.total == 0 {
                        v.list.enter_after_search = false;
                    }
                }
                Reply::Groups(groups) => {
                    self.groups = groups;
                    let n = self.cfg.group_keys.len();
                    self.cfg
                        .group_keys
                        .retain(|id, _| self.groups.iter().any(|g| g.id == *id));
                    if self.cfg.group_keys.len() != n {
                        self.bind();
                        self.persist();
                    }
                    for v in &mut self.views {
                        if v.list
                            .query
                            .group
                            .is_some_and(|id| !self.groups.iter().any(|g| id == g.id))
                        {
                            v.list.set_scope(Scope::All);
                            v.reload(&self.workers, true);
                        }
                        v.group_scroll = v.group_scroll.min(self.groups.len().saturating_sub(1));
                        v.repaint();
                    }
                }
                Reply::Changed(s) => {
                    if !s.is_empty() {
                        self.notice(&s);
                    }
                    self.refresh();
                }
                Reply::Saved(i) => {
                    self.views[i].leave_form();
                    self.notice("已保存");
                    self.refresh();
                }
                Reply::Copied => self.notice("已写入剪贴板"),
                Reply::Pasted(sent) => {
                    if !sent {
                        self.notice("目标窗口未就绪，已复制，请手动按 Ctrl+V");
                    }
                }
                Reply::Notice(s) => self.notice(&s),
                Reply::Error(s) => {
                    for v in &mut self.views {
                        v.saving = false;
                        v.list.enter_after_search = false;
                    }
                    self.notice(&format!("操作失败：{s}"));
                }
                Reply::Detail(i, id, clip, body) => {
                    let v = &mut self.views[i];
                    if v.waiting.is_none_or(|(wait, _)| wait != id)
                        || v.page != Page::List
                        || !os::visible(v.h)
                    {
                        continue;
                    }
                    let preview = v.waiting.take().unwrap().1;
                    let title = clip.title.clone();
                    let editable = !preview && clip.formats.iter().any(|f| f.kind() == Kind::Text);
                    v.clip = Some(clip);
                    v.form(
                        if preview {
                            Page::Preview(id)
                        } else {
                            Page::Edit(id)
                        },
                        &title,
                        &body,
                        editable,
                    );
                    if v.image() {
                        self.workers.picture(i, id);
                    }
                }
                Reply::Thumbnail(id, f) => {
                    self.workers.received(id);
                    for pictures in &mut self.scaled {
                        pictures.remove(&id);
                    }
                    if self.thumbs.insert(id, f).is_none() {
                        self.fifo.push_back(id);
                    }
                    self.trim_thumbnails();
                    for v in &self.views {
                        if v.page == Page::List
                            && os::visible(v.h)
                            && v.visible()
                                .any(|n| v.list.row(n).is_some_and(|r| r.id == id))
                        {
                            v.repaint();
                        }
                    }
                }
                Reply::Photo(i, id, result) => {
                    let v = &mut self.views[i];
                    if v.page == Page::Preview(id) {
                        match result {
                            Ok(frames) => v.start_frames(frames),
                            Err(e) => {
                                v.image_error = format!("无法预览：{e}");
                                v.repaint();
                            }
                        }
                    }
                }
                Reply::Silent => {}
            }
        }
    }
    pub fn message(&mut self, i: usize, m: u32, w: usize, l: isize) -> Option<isize> {
        unsafe {
            let h = self.views[i].h;
            match m {
                WM_PAINT => self.paint(i),
                WM_CONTEXTMENU => {
                    let edit = w as HWND;
                    let v = &self.views[i];
                    if [v.search, v.body, v.title].contains(&edit) {
                        self.edit_menu(h, edit);
                    } else if v.page == Page::List {
                        self.act(i, Action::More);
                    }
                }
                WM_CLOSE => self.act(i, Action::Close),
                WM_QUERYENDSESSION => return Some(1),
                WM_ENDSESSION if w != 0 => PostQuitMessage(0),
                crate::LAYOUT => {
                    let v = &mut self.views[i];
                    v.resize(&self.cfg, self.c);
                    if v.page == Page::List && os::visible(h) {
                        v.load(&self.workers);
                    }
                }
                WM_EXITSIZEMOVE if IsZoomed(h) == 0 => {
                    let v = &self.views[i];
                    self.cfg.sizes[i] = (v.w, v.height);
                    v.timer(PREFS_TIMER, 300);
                }
                crate::CHANGED => {
                    let v = &mut self.views[i];
                    let search = os::text(v.search);
                    if search != v.list.query.search {
                        v.list.query.search = search;
                        v.list.searching = true;
                        v.list.enter_after_search = false;
                        v.timer(SEARCH_TIMER, 120);
                        v.repaint();
                    }
                }
                crate::COLORS => self.theme(),
                crate::DEACTIVATE
                    if i == QUICK
                        && GetForegroundWindow() != h
                        && os::visible(h)
                        && !self.views[i].page.form() =>
                {
                    self.hide(i, false)
                }
                crate::RECOVER_TRAY if !self.isolated => {
                    self.tray = os::tray(h, NIM_ADD, self.paused, "");
                    if !self.tray {
                        self.manager(Page::List);
                    }
                }
                os::RAISE => self.manager(Page::List),
                os::TRAY => match l as u32 {
                    WM_LBUTTONUP => self.manager(Page::List),
                    WM_RBUTTONUP => self.tray_menu(),
                    _ => {}
                },
                WM_HOTKEY => {
                    if let Some(&g) = self.registered.get(w.wrapping_sub(1)) {
                        self.quick(g, Target::foreground());
                    }
                }
                WM_CLIPBOARDUPDATE if !self.paused => {
                    let seq = GetClipboardSequenceNumber();
                    if seq == 0 || seq != self.last_sequence {
                        if self.workers.capture(&self.cfg) {
                            self.last_sequence = seq;
                            self.views[i].stop(CAPTURE_RETRY);
                        } else {
                            self.views[i].timer(CAPTURE_RETRY, 75);
                        }
                    }
                }
                worker::READY => self.replies(),
                WM_DROPFILES => {
                    let files = os::files(w as HDROP);
                    let group = self.views[i].list.query.group;
                    let limit = self.cfg.options().max_bytes;
                    let max = self.cfg.max_history;
                    self.workers.run(move |s| {
                        let mut n = 0;
                        let total = files.len();
                        for path in files {
                            if let Ok(clip) = media::dropped(&path, limit) {
                                s.insert(&clip, group, max)?;
                                n += 1;
                            }
                        }
                        Ok(Reply::Changed(format!("已导入 {n} / {total} 项")))
                    });
                }
                WM_TIMER => {
                    let v = &mut self.views[i];
                    match w {
                        MOTION_TIMER => v.tick(),
                        SEARCH_TIMER => v.reload(&self.workers, true),
                        PREFS_TIMER => {
                            v.stop(w);
                            self.persist();
                        }
                        STATUS_TIMER => {
                            v.stop(w);
                            v.status.clear();
                            v.repaint();
                        }
                        CAPTURE_RETRY => {
                            v.stop(w);
                            PostMessageW(h, WM_CLIPBOARDUPDATE, 0, 0);
                        }
                        FRAME_TIMER if !v.frames.is_empty() => {
                            v.frame = (v.frame + 1) % v.frames.len();
                            v.timer(w, v.frames[v.frame].delay_ms.max(20));
                            v.repaint();
                        }
                        _ => v.stop(w),
                    }
                }
                WM_MOUSELEAVE | WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK
                | WM_RBUTTONUP | WM_MOUSEWHEEL | WM_CAPTURECHANGED => self.mouse(i, m, w, l),
                WM_SETCURSOR if l as u16 == HTCLIENT as u16 => {
                    let cur = match self.views[i].hover {
                        Action::Search => IDC_IBEAM,
                        _ => IDC_ARROW,
                    };
                    SetCursor(LoadCursorW(null_mut(), cur));
                    return Some(1);
                }
                _ => return None,
            }
            Some(0)
        }
    }
}
