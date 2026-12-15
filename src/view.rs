use crate::{
    config::Config,
    flow::Flow,
    native,
    paint::{Buffer, Colors, Fonts, Rect, Scale},
    worker::{PAGE, Workers},
};
use chrono::{Datelike, Local, TimeZone};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    UI::{Controls::EM_SETREADONLY, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};
use yuoclip::{media::Frame, model::*};

pub const SEARCH_TIMER: usize = 1;
pub const STATUS_TIMER: usize = 2;
pub const MOTION_TIMER: usize = 3;
pub const FRAME_TIMER: usize = 4;
pub const PREFS_TIMER: usize = 5;
pub const CAPTURE_RETRY: usize = 6;
pub const MAIN: usize = 0;
pub const QUICK: usize = 1;
pub const THEMES: [&str; 3] = ["使用系统设置", "浅色", "深色"];
pub const ACCENTS: [&str; 5] = ["Windows 蓝", "紫罗兰", "青绿", "玫红", "橘色"];
pub const PERIODS: [&str; 6] = [
    "全部时间",
    "今天",
    "昨天",
    "最近 7 天",
    "最近 30 天",
    "今年",
];
pub const SORTS: [(Sort, &str); 6] = [
    (Sort::Recent, "最新在前"),
    (Sort::Oldest, "最旧在前"),
    (Sort::Pasted, "最近粘贴"),
    (Sort::Count, "复制次数"),
    (Sort::Name, "名称"),
    (Sort::Size, "大小"),
];
pub const FORMAT_NAMES: [&str; 6] = [
    "Unicode 文本",
    "RTF 格式文本",
    "HTML 网页片段",
    "图片和 GIF",
    "文件列表",
    "音频和自定义格式",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    List,
    Settings,
    Data,
    New,
    Edit(i64),
    Preview(i64),
    Group(Option<i64>),
    Exclude,
    Record(i64),
}
impl Page {
    pub fn form(self) -> bool {
        matches!(
            self,
            Self::New
                | Self::Edit(_)
                | Self::Preview(_)
                | Self::Group(_)
                | Self::Exclude
                | Self::Record(_)
        )
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Pinned,
    Type(Kind),
    Group(i64),
}
impl Scope {
    pub fn name(self, groups: &[Group]) -> &str {
        match self {
            Self::All => "剪贴板历史",
            Self::Pinned => "已置顶",
            Self::Type(k) => k.label(),
            Self::Group(id) => groups
                .iter()
                .find(|g| g.id == id)
                .map_or("分组", |g| g.name.as_str()),
        }
    }
}
pub const NAV: [(Scope, u16, &str); 7] = [
    (Scope::All, 0xe77f, "剪贴板历史"),
    (Scope::Pinned, 0xe718, "已置顶"),
    (Scope::Type(Kind::Text), 0xe8a5, "文本"),
    (Scope::Type(Kind::Link), 0xe71b, "链接"),
    (Scope::Type(Kind::Image), 0xeb9f, "图片"),
    (Scope::Type(Kind::File), 0xe8b7, "文件"),
    (Scope::Type(Kind::Audio), 0xe8d6, "音频"),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    None,
    Minimize,
    Maximize,
    Close,
    Menu,
    Search,
    ClearSearch,
    Scope(Scope),
    Settings,
    Data,
    Quick,
    Manager,
    Pause,
    Quit,
    More,
    Context,
    TextCommand(u32),
    SelectAll,
    New,
    NewGroup,
    Groups,
    Rename(i64),
    Remove(i64),
    Move,
    MoveTo(Option<i64>),
    Row(usize),
    Card(usize, CardTool),
    Copy,
    Pin,
    Delete,
    Edit,
    Preview,
    Paste,
    Audio,
    Back,
    Save,
    Filter,
    Type(Option<Kind>),
    PinnedOnly,
    Period(usize),
    Sort(Sort),
    SetTheme,
    Theme(usize),
    SetAccent,
    Accent(usize),
    Acrylic,
    Startup,
    Direct,
    Bump,
    HoverActions,
    Capture(usize),
    Limit,
    Max(usize),
    Size,
    Mb(usize),
    Exclude,
    Record(i64),
    Export,
    Import(bool),
    Vacuum,
    Folder,
    Clear,
    Scroll,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardTool {
    Copy,
    Pin,
    Delete,
}
#[derive(Clone, Copy)]
pub enum Drag {
    Scroll(i32, i32),
}

#[derive(Default)]
pub struct History {
    pub query: Query,
    pub scope: Scope,
    pub period: usize,
    pub generation: u64,
    pub total: usize,
    pub stats: Stats,
    pub pages: BTreeMap<usize, Vec<Row>>,
    pub pending: BTreeSet<usize>,
    pub cursor: usize,
    pub anchor: usize,
    pub selected: BTreeMap<usize, (i64, bool)>,
    pub searching: bool,
    pub enter_after_search: bool,
    pub restore_id: Option<i64>,
}
impl History {
    pub fn row(&self, index: usize) -> Option<&Row> {
        self.pages.get(&(index / PAGE * PAGE))?.get(index % PAGE)
    }
    pub fn current(&self) -> Option<&Row> {
        self.row(self.cursor)
    }
    pub fn ids(&self) -> Vec<i64> {
        self.selected.values().map(|&(id, _)| id).collect()
    }
    pub fn all_pinned(&self) -> bool {
        !self.selected.is_empty() && self.selected.values().all(|v| v.1)
    }
    pub fn select(&mut self, index: usize, ctrl: bool, shift: bool) {
        if index >= self.total {
            return;
        }
        self.cursor = index;
        if !ctrl {
            self.selected.clear();
        }
        if !shift {
            self.anchor = index;
        }
        let (start, end) = (index.min(self.anchor), index.max(self.anchor));
        // A shift selection spanning evicted pages must not silently operate on
        // a disjoint subset. Fall back to the newly clicked row in that case.
        if shift && (start / PAGE..=end / PAGE).any(|p| !self.pages.contains_key(&(p * PAGE))) {
            self.anchor = index;
            if let Some(row) = self.row(index) {
                self.selected.insert(index, (row.id, row.pinned));
            }
            return;
        }
        for i in start..=end {
            if ctrl && !shift && self.selected.remove(&i).is_some() {
                continue;
            }
            if let Some(row) = self.row(i) {
                self.selected.insert(i, (row.id, row.pinned));
            }
        }
    }
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
        self.query.group = if let Scope::Group(id) = scope {
            Some(id)
        } else {
            None
        };
        self.query.kind = if let Scope::Type(kind) = scope {
            Some(kind)
        } else {
            None
        };
        self.query.pinned = scope == Scope::Pinned;
    }
    pub fn set_period(&mut self, n: usize) {
        self.period = n;
        let today = Local::now().date_naive();
        let since = match n {
            1 => Some(today),
            2 => today.pred_opt(),
            3 => Some(today - chrono::Days::new(6)),
            4 => Some(today - chrono::Days::new(29)),
            5 => today.with_ordinal(1),
            _ => None,
        };
        let midnight = |date: chrono::NaiveDate| {
            date.and_hms_opt(0, 0, 0)?
                .and_local_timezone(Local)
                .earliest()
                .map(|d| d.timestamp())
        };
        self.query.since = since.and_then(midnight);
        self.query.until = if n == 2 { midnight(today) } else { None };
    }
}

pub struct View {
    pub h: HWND,
    pub search: HWND,
    pub title: HWND,
    pub body: HWND,
    pub id: usize,
    pub scale: Scale,
    pub w: i32,
    pub height: i32,
    pub side: i32,
    pub fonts: Fonts,
    pub buffer: Buffer,
    pub page: Page,
    pub list: History,
    pub scroll: i32,
    pub prefs_scroll: i32,
    pub group_scroll: usize,
    pub hits: Vec<(Rect, Action)>,
    pub hover: Action,
    pub pressed: Action,
    pub drag: Option<Drag>,
    pub status: String,
    pub clip: Option<Clip>,
    pub frames: Vec<Frame>,
    pub frame: usize,
    pub waiting: Option<(i64, bool)>,
    pub image_error: String,
    pub editing: bool,
    pub saving: bool,
    pub flow: Flow,
    pub anim: Option<(Instant, i32, i32)>,
}
impl View {
    pub fn new(h: HWND, id: usize, cfg: &Config, c: Colors) -> Self {
        let s = Scale(unsafe { GetDpiForWindow(h) } as i32);
        let field = |id| unsafe { GetDlgItem(h, id) };
        let mut view = Self {
            h,
            search: field(native::SEARCH),
            title: field(native::TITLE),
            body: field(native::BODY),
            id,
            scale: s,
            w: 0,
            height: 0,
            side: 0,
            fonts: Fonts::new(s),
            buffer: Buffer::default(),
            page: Page::List,
            list: History::default(),
            scroll: 0,
            prefs_scroll: 0,
            group_scroll: 0,
            hits: vec![],
            hover: Action::None,
            pressed: Action::None,
            drag: None,
            status: String::new(),
            clip: None,
            frames: vec![],
            frame: 0,
            waiting: None,
            editing: false,
            saving: false,
            flow: Flow::default(),
            anim: None,
            image_error: String::new(),
        };
        view.resize(cfg, c);
        view.style(cfg, c);
        view
    }
    pub fn quick(&self) -> bool {
        self.id == QUICK
    }
    pub fn style(&self, cfg: &Config, c: Colors) {
        native::style(
            self.h,
            c.dark,
            self.quick() && cfg.acrylic,
            self.fonts.regular(),
        );
    }
    pub fn repaint(&self) {
        native::invalidate(self.h);
    }
    pub fn timer(&self, id: usize, delay: u32) {
        unsafe {
            SetTimer(self.h, id, delay, None);
        }
    }
    pub fn stop(&self, id: usize) {
        unsafe {
            KillTimer(self.h, id);
        }
    }
    pub fn hint(&mut self, s: impl Into<String>) {
        self.status = s.into();
        self.timer(STATUS_TIMER, 3400);
        self.repaint();
    }
    pub fn resize(&mut self, cfg: &Config, c: Colors) {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(self.h, &mut r);
            if r.right < 1 {
                return;
            }
            let scale = Scale(GetDpiForWindow(self.h) as _);
            if scale != self.scale {
                self.scale = scale;
                let old = std::mem::replace(&mut self.fonts, Fonts::new(scale));
                self.style(cfg, c);
                drop(old);
            }
            self.w = scale.dip(r.right);
            self.height = scale.dip(r.bottom);
            self.side = self.target_side(cfg);
            self.anim = None;
            self.stop(MOTION_TIMER);
            self.reflow(None);
            self.layout();
        }
    }
    pub fn target_side(&self, cfg: &Config) -> i32 {
        if self.quick() {
            0
        } else if self.w < 995 || cfg.narrow {
            50
        } else {
            218
        }
    }
    pub fn animate(&mut self, cfg: &Config) {
        self.anim = Some((Instant::now(), self.side, self.target_side(cfg)));
        self.timer(MOTION_TIMER, 12);
    }
    pub fn tick(&mut self) {
        if let Some((start, original, goal)) = self.anim {
            let t = (start.elapsed().as_secs_f32() / 0.21).min(1.);
            self.side = goal + ((original - goal) as f32 * (1. - t).powi(4)).round() as i32;
            self.reflow(None);
            if self.side == goal {
                self.anim = None;
                self.stop(MOTION_TIMER);
            }
            if self.page.form() {
                self.layout()
            } else {
                self.repaint()
            }
        }
    }
    pub fn search_box(&self) -> Rect {
        if self.quick() {
            Rect(12, 42, self.w - 12, 75)
        } else {
            let w = (self.w - 370).min(410);
            Rect((self.w - w) / 2, 7, (self.w + w) / 2, 40)
        }
    }
    pub fn field_rects(&self) -> (Rect, Rect) {
        let x = self.side + if self.quick() { 16 } else { 32 };
        let end = self.w - if self.quick() { 16 } else { 32 };
        let top = if self.quick() { 82 } else { 146 };
        (
            Rect(x, top, end, top + 36),
            Rect(x, top + 78, end, self.height - 80),
        )
    }
    pub fn layout(&self) {
        let r = self.search_box();
        native::layout(
            self.search,
            self.scale,
            self.page
                .eq(&Page::List)
                .then_some(Rect(r.0 + 34, r.1 + 6, r.2 - 32, r.3 - 5)),
        );
        let (title, body) = self.field_rects();
        let has_title = matches!(self.page, Page::New | Page::Edit(_) | Page::Group(_));
        let has_body = matches!(
            self.page,
            Page::New | Page::Edit(_) | Page::Exclude | Page::Preview(_)
        ) && !self.image();
        native::layout(self.title, self.scale, has_title.then_some(title.pad(9, 7)));
        native::layout(
            self.body,
            self.scale,
            has_body.then_some(self.body_rect(body).pad(9, 8)),
        );
        self.repaint();
    }
    pub fn body_rect(&self, body: Rect) -> Rect {
        if matches!(self.page, Page::Preview(_) | Page::Exclude) {
            Rect(body.0, body.1 - 76, body.2, body.3)
        } else {
            body
        }
    }
    pub fn image(&self) -> bool {
        matches!(self.page, Page::Preview(_))
            && self
                .clip
                .as_ref()
                .is_some_and(|clip| clip.formats.iter().any(|f| f.kind() == Kind::Image))
    }
    pub fn form(&mut self, page: Page, title: &str, body: &str, editable: bool) {
        self.page = page;
        self.editing = editable;
        self.saving = false;
        native::set_text(self.title, title);
        native::set_text(self.body, body);
        unsafe {
            SendMessageW(self.body, EM_SETREADONLY, (!editable) as usize, 0);
        }
        self.layout();
        if native::visible(self.title) {
            native::select_all(self.title);
        } else if native::visible(self.body) {
            native::focus(self.body);
        } else {
            native::focus(self.h);
        }
    }
    pub fn leave_form(&mut self) {
        self.page = if matches!(self.page, Page::Record(0) | Page::Exclude) {
            Page::Settings
        } else {
            Page::List
        };
        self.clip = None;
        self.frames.clear();
        self.image_error.clear();
        self.frame = 0;
        self.waiting = None;
        self.saving = false;
        self.stop(FRAME_TIMER);
        native::set_text(self.body, "");
        native::set_text(self.title, "");
        self.layout();
        native::focus(if self.quick() { self.search } else { self.h });
    }
    pub fn row_top(&self) -> i32 {
        if self.quick() { 120 } else { 96 }
    }
    pub fn bottom(&self) -> i32 {
        self.height - 34
    }
    pub fn rows_visible(&self) -> usize {
        self.visible().len().max(1)
    }
    pub fn visible(&self) -> std::ops::Range<usize> {
        self.flow
            .visible(self.scroll, self.bottom() - self.row_top())
    }
    fn reflow(&mut self, changed: Option<usize>) {
        let first = self.visible().start;
        let anchor = self.flow.rect(first).1;
        let at_end = self.scroll > 0 && self.scroll == self.max_scroll();
        self.flow.resize(
            self.w - self.side,
            self.quick(),
            self.list.total,
            &self.list.pages,
        );
        if let Some(off) = changed
            && let Some(rows) = self.list.pages.get(&off)
        {
            self.flow.update(off, rows);
        }
        if at_end {
            self.scroll = self.max_scroll();
        } else if self.scroll > 0 && first < self.list.total {
            self.scroll = self.scroll.saturating_add(self.flow.rect(first).1 - anchor);
        }
        self.clamp_scroll();
    }
    pub fn max_scroll(&self) -> i32 {
        match self.page {
            Page::Settings => (96 + 52 * 3 + 68 * 17 + 22 - self.bottom()).max(0),
            Page::Data => (96 + 52 + 68 * 6 + 95 - self.bottom()).max(0),
            _ => (self.flow.height - (self.bottom() - self.row_top())).max(0),
        }
    }
    pub fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.page == Page::List {
            self.scroll = self.scroll.clamp(0, max);
        } else {
            self.prefs_scroll = self.prefs_scroll.clamp(0, max);
        }
    }
    pub fn go(&mut self, index: usize, shift: bool, workers: &Workers) {
        let l = &mut self.list;
        if l.total == 0 {
            return;
        }
        let index = index.min(l.total - 1);
        l.select(index, false, shift);
        let card = self.flow.rect(index);
        let viewport = self.bottom() - self.row_top();
        self.scroll = self
            .scroll
            .clamp((card.3 - viewport).clamp(0, card.1), card.1);
        self.clamp_scroll();
        self.load(workers);
        self.repaint();
    }
    pub fn reload(&mut self, workers: &Workers, reset: bool) {
        // Follow the newest copy at the top. Preserve a user's selection deeper
        // in the visible list when pinning or receiving a background copy.
        self.list.restore_id = if !reset && self.id == MAIN && self.list.cursor != 0 {
            self.list.current().map(|r| r.id)
        } else {
            None
        };
        if reset {
            self.flow = Flow::default();
            self.list.total = 0;
            self.scroll = 0;
            self.list.cursor = 0;
            self.list.anchor = 0;
        }
        self.waiting = None;
        self.hover = Action::None;
        self.pressed = Action::None;
        self.hits.clear();
        self.list.selected.clear();
        self.list.pages.clear();
        self.list.pending.clear();
        self.list.generation += 1;
        self.list.searching = false;
        self.stop(SEARCH_TIMER);
        self.load(workers);
        self.repaint();
    }
    pub fn load(&mut self, workers: &Workers) {
        let visible = self.visible();
        let start = visible.start.saturating_sub(16) / PAGE * PAGE;
        let end = (visible.end + 16).min(self.list.total.saturating_sub(1)) / PAGE * PAGE;
        let quick = self.quick();
        self.list.pages.retain(|&offset, _| {
            (quick && offset == 0) || (start.saturating_sub(PAGE)..=end + PAGE).contains(&offset)
        });
        for off in (start..=end.max(start)).step_by(PAGE) {
            if !self.list.pages.contains_key(&off) && self.list.pending.insert(off) {
                workers.list(self.id, self.list.generation, self.list.query.clone(), off);
            }
        }
    }
    pub fn receive(&mut self, offset: usize, rows: Vec<Row>, stats: Stats, workers: &Workers) {
        let total = stats.total;
        self.list.stats = stats;
        if let Some(id) = self.list.restore_id.take()
            && let Some(index) = rows.iter().position(|r| r.id == id)
            && self.visible().contains(&(index + offset))
        {
            self.list.cursor = index + offset;
        }
        self.list.pending.remove(&offset);
        self.list.pages.insert(offset, rows);
        self.list.total = total;
        self.reflow(Some(offset));
        self.list.cursor = self.list.cursor.min(total.saturating_sub(1));
        if self.list.selected.is_empty() {
            self.list.select(self.list.cursor, false, false);
        }
        self.load(workers);
        self.repaint();
    }
    pub fn hit(&self, x: i32, y: i32) -> Action {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map_or(Action::None, |v| v.1)
    }
    pub fn start_frames(&mut self, frames: Vec<Frame>) {
        self.frames = frames;
        self.frame = 0;
        if self.frames.len() > 1 {
            self.timer(FRAME_TIMER, self.frames[0].delay_ms.max(20));
        }
        self.repaint();
    }
}

pub fn time_label(t: i64) -> String {
    Local
        .timestamp_opt(t, 0)
        .single()
        .map(|dt| dt.format("%m-%d  %H:%M:%S").to_string())
        .unwrap_or_default()
}
pub fn size_label(bytes: i64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn range_selection_uses_stable_ids() {
        let mut l = History {
            total: 4,
            ..Default::default()
        };
        l.pages.insert(
            0,
            (1..=4)
                .rev()
                .map(|id| Row {
                    id,
                    ..Default::default()
                })
                .collect(),
        );
        l.select(1, false, false);
        l.select(3, false, true);
        assert_eq!(l.ids(), [3, 2, 1]);
        l.select(2, true, false);
        assert_eq!(l.ids(), [3, 1]);
    }
    #[test]
    fn yesterday_uses_local_day_bounds() {
        let mut h = History::default();
        h.set_period(2);
        assert!(h.query.since < h.query.until);
        let end = h.query.until;
        h.set_period(1);
        assert_eq!(h.query.since, end);
        assert_eq!(h.query.until, None);
    }
}
