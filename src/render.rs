mod cards;
use crate::{
    config::Config,
    native,
    paint::{Canvas, Colors, Face::*, Rect, mix},
    view::{
        ACCENTS, Action, Action::*, FORMAT_NAMES, NAV, PERIODS, Page, SORTS, THEMES, View,
        size_label, time_label,
    },
};
use std::collections::HashMap;
use windows_sys::Win32::{
    Graphics::Gdi::{DT_CENTER, DT_LEFT, DT_RIGHT},
    UI::WindowsAndMessaging::IsZoomed,
};
use yuoclip::{
    media::Frame,
    model::{Group, Kind},
};

pub struct Scene<'a> {
    pub v: &'a View,
    pub d: &'a Canvas,
    pub c: Colors,
    pub cfg: &'a Config,
    pub groups: &'a [Group],
    pub paused: bool,
    pub startup: bool,
    pub path: &'a str,
    pub db_size: i64,
    pub thumbs: &'a HashMap<i64, Option<Frame>>,
    pub scaled: &'a mut HashMap<i64, crate::paint::Buffer>,
    pub hits: Vec<(Rect, Action)>,
}
fn glyph(k: Kind) -> u16 {
    match k {
        Kind::Text => 0xe8a5,
        Kind::Image => 0xeb9f,
        Kind::File => 0xe8b7,
        Kind::Link => 0xe71b,
        Kind::Audio => 0xe8d6,
        Kind::Html => 0xe774,
        Kind::Rtf => 0xe8a5,
        Kind::Custom => 0xe74c,
    }
}
fn type_color(c: Colors, k: Kind) -> u32 {
    match k {
        Kind::Text | Kind::Html => c.accent,
        Kind::File => {
            if c.dark {
                0xffc864
            } else {
                0xb46b00
            }
        }
        Kind::Link => c.green,
        Kind::Image | Kind::Audio => {
            if c.dark {
                0xd0adff
            } else {
                0x7851c9
            }
        }
        _ => c.muted,
    }
}
impl Scene<'_> {
    pub fn draw(mut self) -> Vec<(Rect, Action)> {
        let (v, d, c) = (self.v, self.d, self.c);
        d.fill(Rect(0, 0, v.w + 1, v.height + 1), c.bg, 0);
        if !v.quick() {
            d.fill(Rect(v.side, 48, v.w + 12, v.height + 12), c.line, 9);
            d.fill(Rect(v.side + 1, 49, v.w + 12, v.height + 12), c.panel, 8);
            d.logo();
            d.text(Rect(46, 0, 179, 48), "YuoClip", Bold, c.fg, 0);
            self.nav();
        } else if v.page == Page::List {
            d.icon(Rect(11, 1, 38, 41), 0xe77f, c.accent);
            d.text(Rect(44, 1, 184, 41), "快速粘贴", Bold, c.fg, 0);
            self.button(
                Rect(v.w - 208, 4, v.w - 116, 36),
                Manager,
                0xe8a9,
                "管理器",
                true,
            );
            self.button(Rect(v.w - 114, 4, v.w - 80, 36), Settings, 0xe713, "", true);
        }
        self.caption();
        if v.page == Page::List {
            self.search();
        }
        if !v.quick() || v.page != Page::List {
            self.toolbar();
        }
        match v.page {
            Page::List => {
                if v.quick() {
                    self.chips();
                }
                self.waterfall();
            }
            Page::Settings | Page::Data => self.settings(),
            _ => self.form(),
        }
        self.status();
        self.hits
    }
    fn hit(&mut self, r: Rect, a: Action) {
        if r.width() > 0 && r.height() > 0 {
            self.hits.push((r, a));
        }
    }
    fn button(&mut self, r: Rect, a: Action, ic: u16, title: &str, enabled: bool) {
        let (v, d, c) = (self.v, self.d, self.c);
        let hot = enabled && v.hover == a;
        let color = if enabled { c.fg } else { c.dim };
        if hot || v.pressed == a {
            d.fill(
                r,
                if v.pressed == a {
                    mix(c.nav, c.fg, 0.06)
                } else {
                    c.nav
                },
                5,
            );
        }
        if title.is_empty() {
            d.icon(r, ic, color);
        } else {
            d.icon(Rect(r.0 + 5, r.1, r.0 + 29, r.3), ic, color);
            d.text(Rect(r.0 + 33, r.1, r.2 - 2, r.3), title, Regular, color, 0);
        }
        if enabled {
            self.hit(r, a);
        }
    }
    fn caption(&mut self) {
        let (v, d, c) = (self.v, self.d, self.c);
        for (i, a) in [Close, Maximize, Minimize]
            .iter()
            .copied()
            .enumerate()
            .take(if v.quick() { 1 } else { 3 })
        {
            let x = v.w - i as i32 * 46;
            let r = Rect(x - 46, 0, x, 33);
            let hot = v.hover == a;
            if hot {
                d.fill(r, if a == Close { 0xc42b1c } else { c.nav }, 0);
            }
            d.symbol(
                r,
                match a {
                    Close => 0xe8bb,
                    Minimize => 0xe921,
                    _ => {
                        if unsafe { IsZoomed(v.h) } != 0 {
                            0xe923
                        } else {
                            0xe922
                        }
                    }
                },
                if a == Close && hot { 0xffffff } else { c.fg },
                Tiny,
            );
            self.hit(r, a);
        }
    }
    fn search(&mut self) {
        let (v, d, c) = (self.v, self.d, self.c);
        let r = v.search_box();
        let focused = native::focused(v.search);
        d.fill(r, mix(c.line, c.fg, 0.08), 5);
        d.fill(r.pad(1, 1), c.edit, 4);
        d.fill(
            Rect(r.0 + 2, r.3 - if focused { 2 } else { 1 }, r.2 - 2, r.3),
            if focused {
                c.accent
            } else {
                mix(c.line, c.dim, 0.69)
            },
            1,
        );
        d.icon(
            Rect(r.0 + 6, r.1, r.0 + 29, r.3),
            0xe721,
            if focused { c.accent } else { c.muted },
        );
        self.hit(r, Search);
        if !v.list.query.search.is_empty() {
            let clear = Rect(r.2 - 30, r.1 + 4, r.2 - 4, r.3 - 4);
            if v.hover == ClearSearch {
                d.fill(clear, c.nav, 4);
            }
            d.symbol(clear, 0xe8bb, c.fg, Tiny);
            self.hit(clear, ClearSearch);
        }
    }
    fn nav_row(&mut self, y: i32, a: Action, icon: u16, title: &str, count: &str, selected: bool) {
        let (v, d, c) = (self.v, self.d, self.c);
        let r = Rect(4, y, v.side - 5, y + 34);
        if selected || v.hover == a {
            d.fill(
                r,
                if selected {
                    c.nav
                } else {
                    mix(c.bg, c.fg, 0.045)
                },
                5,
            );
        }
        if selected {
            d.fill(Rect(4, y + 9, 7, y + 25), c.accent, 2);
        }
        d.icon(
            Rect(5, y, 44, y + 34),
            icon,
            if selected {
                mix(c.fg, c.accent, 0.25)
            } else {
                c.fg
            },
        );
        if v.side > 80 {
            d.text(
                Rect(47, y, r.2 - if count.is_empty() { 8 } else { 50 }, y + 34),
                title,
                if selected { Bold } else { Regular },
                c.fg,
                DT_LEFT,
            );
            if !count.is_empty() {
                d.text(
                    Rect(r.2 - 48, y, r.2 - 12, y + 34),
                    count,
                    Small,
                    c.muted,
                    DT_RIGHT,
                );
            }
        }
        self.hit(r, a);
    }
    fn nav(&mut self) {
        let v = self.v;
        let c = self.c;
        self.button(Rect(5, 51, 44, 87), Menu, 0xe700, "", true);
        for (i, (scope, ic, title)) in NAV.iter().copied().enumerate() {
            let y = 91 + i as i32 * 37;
            if y + 34 > v.height - 130 {
                break;
            }
            self.nav_row(
                y,
                Scope(scope),
                ic,
                title,
                "",
                v.page == Page::List && v.list.scope == scope,
            );
        }
        let y = 355.min(v.height - 130);
        if v.side >= 120 {
            self.d.line(Rect(15, y, v.side - 14, y + 1), self.c.line);
            self.d.text(
                Rect(19, y + 4, v.side - 82, y + 41),
                "我的分组",
                Small,
                c.muted,
                0,
            );
            self.button(
                Rect(v.side - 79, y + 4, v.side - 46, y + 36),
                Groups,
                0xe712,
                "",
                true,
            );
            self.button(
                Rect(v.side - 43, y + 4, v.side - 10, y + 36),
                NewGroup,
                0xe710,
                "",
                true,
            );
            let mut yy = y + 42;
            for g in self.groups.iter().skip(v.group_scroll) {
                if yy + 34 > v.height - 88 {
                    break;
                }
                self.nav_row(
                    yy,
                    Scope(crate::view::Scope::Group(g.id)),
                    0xe8b7,
                    &g.name,
                    &g.count.to_string(),
                    v.page == Page::List && v.list.query.group == Some(g.id),
                );
                yy += 37;
            }
            if self.groups.is_empty() && yy + 33 < v.height - 88 {
                self.nav_row(yy, NewGroup, 0xe8f4, "新建分组", "", false);
            }
        } else {
            self.nav_row(y, Groups, 0xe8f1, "", "", v.list.query.group.is_some());
        }
        self.nav_row(
            v.height - 82,
            Data,
            0xe74e,
            "数据管理",
            "",
            v.page == Page::Data,
        );
        self.nav_row(
            v.height - 45,
            Settings,
            0xe713,
            "设置",
            "",
            v.page == Page::Settings,
        );
    }
    fn toolbar(&mut self) {
        let (v, c, d) = (self.v, self.c, self.d);
        let y = if v.quick() { 0 } else { 48 };
        let end = y + 48;
        d.line(Rect(v.side + 1, end - 1, v.w, end), c.line);
        let mut x = v.w - if v.quick() { 50 } else { 8 };
        let mut left = v.side + 17;
        let list = &v.list;
        let enabled = !list.selected.is_empty() && !list.searching;
        if v.page == Page::List {
            let compact = v.w - v.side < 850;
            for (a, ic, label, on) in [
                (More, 0xe712, "", true),
                (Delete, 0xe74d, "删除", enabled),
                (
                    Pin,
                    if list.all_pinned() { 0xe77a } else { 0xe718 },
                    if list.all_pinned() {
                        "取消置顶"
                    } else {
                        "置顶"
                    },
                    enabled,
                ),
                (Copy, 0xe8c8, "复制", enabled),
                (Filter, 0xe71c, "筛选", true),
                (New, 0xe710, "新建内容", true),
            ] {
                let label = if compact && matches!(a, Delete | Pin | Copy) {
                    ""
                } else {
                    label
                };
                let width = if label.is_empty() {
                    36
                } else {
                    44 + label.chars().count() as i32 * 14
                };
                self.button(Rect(x - width, y + 7, x, y + 41), a, ic, label, on);
                x -= width + 3;
                if a == Copy {
                    d.line(Rect(x - 4, y + 14, x - 3, y + 34), c.line);
                    x -= 9;
                }
            }
        } else {
            self.button(
                Rect(left - 8, y + 7, left + 26, y + 41),
                Back,
                0xe72b,
                "",
                true,
            );
            left += 35;
            if v.page == Page::Data || v.page == Page::Settings {
                self.button(
                    Rect(x - 104, y + 7, x, y + 41),
                    Pause,
                    if self.paused { 0xe768 } else { 0xe769 },
                    if self.paused {
                        "恢复监听"
                    } else {
                        "暂停监听"
                    },
                    true,
                );
                x -= 106;
            }
        }
        let label = match v.page {
            Page::List => list.scope.name(self.groups),
            Page::New => "新建内容",
            Page::Edit(_) => "编辑内容",
            Page::Preview(_) => "预览",
            Page::Group(Some(_)) => "重命名分组",
            Page::Group(Option::None) => "新建分组",
            Page::Settings => "设置",
            Page::Data => "数据管理",
            Page::Exclude => "排除应用",
            Page::Record(_) => "录制快捷键",
        };
        d.text(Rect(left, y, x - 5, end), label, Bold, c.fg, 0);
    }
    fn chips(&mut self) {
        let (v, c, d) = (self.v, self.c, self.d);
        let active = v.list.scope;
        let mut x = 12;
        for (scope, label) in [
            (crate::view::Scope::All, "全部"),
            (crate::view::Scope::Pinned, "已置顶"),
        ]
        .into_iter()
        .chain(
            self.groups
                .iter()
                .map(|g| (crate::view::Scope::Group(g.id), g.name.as_str())),
        ) {
            let width = 24 + label.chars().count().min(6) as i32 * 14;
            if x + width > v.w - 52 {
                break;
            }
            let r = Rect(x, 84, x + width, 111);
            let a = Scope(scope);
            let selected = scope == active;
            d.fill(
                r,
                if selected {
                    c.accent
                } else if v.hover == a {
                    c.nav
                } else {
                    c.panel
                },
                5,
            );
            d.text(
                r.pad(9, 0),
                label,
                Regular,
                if selected { c.on_accent() } else { c.fg },
                DT_CENTER,
            );
            self.hit(r, a);
            x += width + 6;
        }
        self.button(Rect(v.w - 44, 82, v.w - 10, 113), Groups, 0xe712, "", true);
        d.fill(Rect(0, 119, v.w, v.bottom()), c.panel, 0);
        d.line(Rect(0, 119, v.w, 120), c.line);
    }
    fn waterfall(&mut self) {
        let (v, d, c) = (self.v, self.d, self.c);
        let l = &v.list;
        let right = v.w - 11;
        let left = v.side + 1;
        let top = v.row_top();
        let bottom = v.bottom();
        d.fill(
            Rect(left, top, right + 11, bottom),
            mix(c.panel, c.bg, 0.65),
            0,
        );
        d.clip(Rect(left, top, right, bottom));
        if l.total == 0 && l.pending.is_empty() {
            let mid = (top + bottom) / 2;
            let empty = l.query.search.is_empty()
                && l.scope == crate::view::Scope::All
                && l.period == 0
                && l.query.kind.is_none()
                && !l.query.pinned;
            d.symbol(
                Rect(left, mid - 74, right, mid - 27),
                if empty { 0xe77f } else { 0xe721 },
                c.accent,
                Hero,
            );
            d.text(
                Rect(left, mid - 18, right, mid + 10),
                if self.paused {
                    "剪贴板监听已暂停"
                } else if empty {
                    "还没有剪贴板记录"
                } else {
                    "没有符合条件的记录"
                },
                Heading,
                c.fg,
                DT_CENTER,
            );
            let hint = if self.paused {
                "在托盘菜单中恢复监听".into()
            } else if empty {
                format!("复制一段文字或图片，按 {} 快速粘贴", self.cfg.hotkey)
            } else {
                "试试其他关键词或更改筛选条件".into()
            };
            d.text(
                Rect(left + 8, mid + 18, right - 8, mid + 46),
                &hint,
                Regular,
                c.muted,
                DT_CENTER,
            );
        }
        for i in v.visible() {
            let Some(row) = l.row(i) else { continue };
            let Rect(x, y, end, base) = v.flow.rect(i);
            if base <= v.scroll {
                continue;
            }
            let dy = top - v.scroll;
            self.history_card(i, Rect(left + x, y + dy, left + end, base + dy), row);
        }
        d.restore();
        self.scrollbar(top, v.scroll);
    }
    fn scrollbar(&mut self, top: i32, pos: i32) {
        let v = self.v;
        let max = v.max_scroll();
        if max <= 0 {
            return;
        }
        let track = v.bottom() - top;
        let size = ((track as f64 * track as f64 / (max + track) as f64) as i32).max(27);
        let y = top + ((track - size) as f64 * pos as f64 / max as f64) as i32;
        self.d.fill(
            Rect(
                v.w - if v.hover == Scroll { 9 } else { 7 },
                y,
                v.w - 3,
                y + size,
            ),
            self.c.dim,
            3,
        );
        self.hit(Rect(v.w - 11, y, v.w, y + size), Scroll);
    }
    fn settings(&mut self) {
        let (v, d, c, cfg) = (self.v, self.d, self.c, self.cfg);
        let (x, end) = (v.side + 30, v.w - 35);
        d.clip(Rect(v.side + 2, 96, v.w, v.bottom()));
        let mut y = 96 - v.prefs_scroll;
        let label = |y: &mut i32, s: &str| {
            d.text(Rect(x, *y + 8, end, *y + 52), s, Heading, c.fg, 0);
            *y += 52;
        };
        if v.page == Page::Data {
            label(&mut y, "备份与维护");
            for (a, ic, name, desc, btn) in [
                (
                    Export,
                    0xe74e,
                    "导出备份",
                    "包含全部记录、原始格式、置顶状态及分组。",
                    "导出",
                ),
                (
                    Import(false),
                    0xe8b5,
                    "合并备份",
                    "保留已有记录，按内容去重。",
                    "选择文件",
                ),
                (
                    Import(true),
                    0xe896,
                    "导入旧版 YuoClip 或 Ditto",
                    "从 .db 或 .zdb 读取历史，原数据库保持不变。",
                    "选择文件",
                ),
                (
                    Vacuum,
                    0xe74d,
                    "压缩数据库",
                    "回收已删除条目占用的空间。",
                    "压缩",
                ),
                (Folder, 0xe8b7, "数据目录", self.path, "打开"),
                (
                    Clear,
                    0xe74d,
                    "清空历史和分组",
                    "永久删除本机此数据库中的记录，建议先导出备份。",
                    "清空数据",
                ),
            ] {
                self.card(y, ic, name, desc, a, Ok(btn));
                y += 68;
            }
            d.text(
                Rect(x, y + 10, end, y + 48),
                &format!(
                    "数据库占用  {}     ·     YuoClip  {}",
                    size_label(self.db_size),
                    env!("CARGO_PKG_VERSION")
                ),
                Small,
                c.muted,
                0,
            );
        } else {
            label(&mut y, "常规");
            self.card(y, 0xe790, "应用主题", "", SetTheme, Ok(THEMES[cfg.theme]));
            y += 68;
            self.card(y, 0xe771, "强调色", "", SetAccent, Ok(ACCENTS[cfg.accent]));
            y += 68;
            self.card(
                y,
                0xe7c9,
                "卡片悬停操作",
                "鼠标悬停时显示复制、置顶和删除按钮。默认关闭以避免误触。",
                HoverActions,
                Err(cfg.hover_actions),
            );
            y += 68;
            self.card(
                y,
                0xe91b,
                "快速面板背景效果",
                "使用 Windows 11 系统背景材质。",
                Acrylic,
                Err(cfg.acrylic),
            );
            y += 68;
            self.card(
                y,
                0xe7b5,
                "登录时启动",
                "静默启动并在系统托盘中运行。",
                Startup,
                Err(self.startup),
            );
            y += 68;
            label(&mut y, "快速粘贴");
            self.card(
                y,
                0xe765,
                "全局快捷键",
                "分组快捷键可在左侧分组的右键菜单中单独设置。",
                Record(0),
                Ok(&cfg.hotkey.to_string()),
            );
            y += 68;
            self.card(
                y,
                0xe8c1,
                "直接填充短文本",
                "优先直接输入单行短文本，连续选择同一条时改用剪贴板。",
                Direct,
                Err(cfg.direct),
            );
            y += 68;
            self.card(
                y,
                0xe74a,
                "粘贴后移至顶部",
                "粘贴成功时更新列表顺序。",
                Bump,
                Err(cfg.bump),
            );
            y += 68;
            label(&mut y, "历史记录与捕获");
            self.card(
                y,
                0xe81c,
                "历史记录上限",
                "自动清理最早的普通记录，保留置顶及分组内容。",
                Limit,
                Ok(&if cfg.max_history == 0 {
                    "无限制".into()
                } else {
                    format!("{} 条", cfg.max_history)
                }),
            );
            y += 68;
            self.card(
                y,
                0xe7b8,
                "单条大小上限",
                "",
                Size,
                Ok(&format!("{} MB", cfg.max_mb)),
            );
            y += 68;
            self.card(
                y,
                0xe72e,
                "排除应用",
                "不记录指定进程复制的内容。",
                Exclude,
                Ok(&format!("{} 个应用", cfg.exclude.len())),
            );
            y += 68;
            for (i, label) in FORMAT_NAMES.iter().enumerate() {
                self.card(
                    y,
                    [0xe8a5, 0xe8a5, 0xe774, 0xeb9f, 0xe8b7, 0xe8d6][i],
                    label,
                    "",
                    Capture(i),
                    Err(cfg.capture[i]),
                );
                y += 68;
            }
        }
        d.restore();
        self.scrollbar(96, v.prefs_scroll);
    }
    fn card(
        &mut self,
        y: i32,
        icon: u16,
        title: &str,
        sub: &str,
        action: Action,
        value: Result<&str, bool>,
    ) {
        let (v, c, d) = (self.v, self.c, self.d);
        let x = v.side + 30;
        let end = v.w - 35;
        let r = Rect(x, y, end, y + 62);
        if r.3 <= 96 || y >= v.bottom() {
            return;
        }
        let hot = v.hover == action;
        d.fill(r, c.line, 6);
        d.fill(
            r.pad(1, 1),
            if hot {
                mix(c.bg, c.fg, 0.035)
            } else {
                mix(c.panel, c.bg, 0.55)
            },
            5,
        );
        d.icon(Rect(x + 10, y, x + 48, y + 62), icon, c.fg);
        let title_end = end - if value.is_ok() { 183 } else { 117 };
        if sub.is_empty() {
            d.text(Rect(x + 53, y, title_end, y + 62), title, Regular, c.fg, 0);
        } else {
            d.text(
                Rect(x + 53, y + 8, title_end, y + 32),
                title,
                Regular,
                c.fg,
                0,
            );
            d.text(
                Rect(x + 53, y + 32, title_end, y + 53),
                sub,
                Small,
                c.muted,
                0,
            );
        }
        match value {
            Ok(text) => {
                let button = Rect(end - 163, y + 15, end - 16, y + 47);
                d.fill(button, c.line, 5);
                d.fill(button.pad(1, 1), c.panel, 4);
                d.text(
                    button.pad(6, 0),
                    text,
                    Regular,
                    if action == Clear {
                        if c.dark { 0xff9999 } else { 0xbb2020 }
                    } else {
                        c.fg
                    },
                    DT_CENTER,
                );
            }
            Err(on) => {
                let sw = Rect(end - 60, y + 21, end - 18, y + 41);
                d.text(
                    Rect(end - 112, y, end - 72, y + 62),
                    if on { "开" } else { "关" },
                    Regular,
                    c.fg,
                    DT_RIGHT,
                );
                d.fill(sw, if on { c.accent } else { c.muted }, 10);
                if !on {
                    d.fill(sw.pad(1, 1), c.bg, 9);
                }
                let xx = if on { end - 35 } else { end - 56 };
                d.fill(
                    Rect(xx, y + 25, xx + 12, y + 37),
                    if on { c.on_accent() } else { c.muted },
                    6,
                );
            }
        }
        self.hit(Rect(x, y.max(96), end, (y + 62).min(v.bottom())), action);
    }
    fn form(&mut self) {
        let (v, c, d) = (self.v, self.c, self.d);
        let (title, body) = v.field_rects();
        let body = v.body_rect(body);
        let field = |r: Rect, label: &str, focus: bool| {
            d.text(
                Rect(r.0, r.1 - 31, r.2, r.1 - 4),
                label,
                Regular,
                c.muted,
                0,
            );
            d.fill(r, c.line, 5);
            d.fill(r.pad(1, 1), c.edit, 4);
            if focus {
                d.fill(Rect(r.0 + 2, r.3 - 2, r.2 - 2, r.3), c.accent, 1);
            }
        };
        if matches!(v.page, Page::New | Page::Edit(_) | Page::Group(_)) {
            field(
                title,
                if matches!(v.page, Page::Group(_)) {
                    "分组名称"
                } else {
                    "描述 / 标题（可选）"
                },
                native::focused(v.title),
            );
        }
        let mut button = "保存";
        let mut action = Save;
        if let Page::Record(id) = v.page {
            d.text(
                Rect(title.0, title.1, title.2, title.3),
                "按下包含 Ctrl、Alt、Shift 或 Win 的组合键",
                Heading,
                c.fg,
                0,
            );
            d.text(
                Rect(title.0, title.3 + 4, title.2, title.3 + 34),
                if id == 0 {
                    "按 Esc 取消。"
                } else {
                    "按 Delete 移除该分组的快捷键，Esc 取消。"
                },
                Regular,
                c.muted,
                0,
            );
            return;
        } else if v.image() {
            if let Some(f) = v.frames.get(v.frame) {
                d.picture(body, f);
            } else {
                d.text(
                    body,
                    if v.image_error.is_empty() {
                        "正在解码图片…"
                    } else {
                        &v.image_error
                    },
                    Regular,
                    c.muted,
                    DT_CENTER,
                );
            }
        } else if !matches!(v.page, Page::Group(_)) {
            let label = match v.page {
                Page::Exclude => "每行输入一个进程名，例如 example.exe",
                Page::Preview(_) => "内容",
                _ if v.editing => "正文",
                _ => "原始格式（只读）",
            };
            field(body, label, native::focused(v.body));
        }
        if matches!(v.page, Page::Preview(_)) {
            action = Copy;
            button = "复制";
        }
        let primary = Rect(body.2 - 99, v.height - 71, body.2, v.height - 39);
        d.fill(
            primary,
            if v.hover == action {
                mix(c.accent, c.fg, 0.12)
            } else {
                c.accent
            },
            5,
        );
        d.text(
            primary,
            if v.saving { "保存中…" } else { button },
            Regular,
            c.on_accent(),
            DT_CENTER,
        );
        self.hit(primary, action);
        self.button(
            Rect(primary.0 - 99, primary.1, primary.0 - 8, primary.3),
            Back,
            0xe8bb,
            "关闭",
            true,
        );
        if v.clip
            .as_ref()
            .is_some_and(|clip| clip.kind() == Kind::Audio)
        {
            self.button(
                Rect(body.0, primary.1, primary.0 - 105, primary.3),
                Audio,
                0xe768,
                "播放 / 停止",
                true,
            );
        }
    }
    fn status(&self) {
        let (v, d, c) = (self.v, self.d, self.c);
        let x = v.side + 16;
        let y = v.bottom();
        d.line(Rect(v.side + 1, y, v.w, y + 1), c.line);
        let r = Rect(x, y, v.w - 16, v.height);
        if !v.status.is_empty() {
            d.text(r, &v.status, Small, c.accent, 0);
            return;
        }
        if v.page.form() {
            let info = v
                .clip
                .as_ref()
                .map(|clip| {
                    let formats = clip
                        .formats
                        .iter()
                        .take(8)
                        .map(|f| f.name.as_str())
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                    let size = size_label(clip.size() as i64);
                    if let Some(row) = v.list.current() {
                        let pasted = row
                            .pasted
                            .map(|ts| format!("    上次粘贴 {}", time_label(ts)))
                            .unwrap_or_default();
                        format!(
                            "{size}    {}    {}{pasted}    {formats}",
                            row.source,
                            time_label(row.created)
                        )
                    } else {
                        format!("{size}    {formats}")
                    }
                })
                .unwrap_or_default();
            d.text(
                r,
                if info.is_empty() {
                    "Esc  返回"
                } else {
                    &info
                },
                Small,
                c.muted,
                0,
            );
            return;
        }
        if v.quick() {
            d.text(
                r,
                "↑ ↓  选择     Enter  粘贴     Ctrl + 1–9  快速粘贴",
                Small,
                c.muted,
                0,
            );
            d.text(r, &format!("{} 条", v.list.total), Small, c.muted, DT_RIGHT);
            return;
        }
        let (state, color) = if self.paused {
            ("已暂停", c.dim)
        } else {
            ("正在监听", c.green)
        };
        d.fill(Rect(x, y + 14, x + 7, y + 21), color, 4);
        d.text(Rect(x + 15, y, x + 90, v.height), state, Small, c.muted, 0);
        if v.page == Page::List {
            let l = &v.list;
            let mut summary = format!(
                "{} 条记录    ·    复制 {} 次    ·    {}",
                l.total,
                l.stats.copies,
                size_label(l.stats.bytes)
            );
            if l.selected.len() > 1 {
                summary.push_str(&format!("    ·    已选 {} 条", l.selected.len()));
            }
            if let Some(k) = l.query.kind {
                summary.push_str(&format!("    ·    {}", k.label()));
            }
            if l.period > 0 {
                summary.push_str(&format!("    ·    {}", PERIODS[l.period]));
            }
            if l.query.pinned {
                summary.push_str("    ·    仅置顶");
            }
            if let Some(s) = SORTS.iter().find(|s| s.0 == l.query.sort) {
                summary.push_str(&format!("    ·    {}", s.1));
            }
            if let Some(g) = l
                .current()
                .and_then(|r| self.groups.iter().find(|g| Some(g.id) == r.group))
            {
                summary.push_str(&format!("    ·    {}", g.name));
            }
            d.text(
                Rect(x + 93, y, v.w - 202, v.height),
                &summary,
                Small,
                c.muted,
                0,
            );
        }
        d.text(
            Rect(v.w - 205, y, v.w - 16, v.height),
            &format!("{}    快速粘贴", self.cfg.hotkey),
            Small,
            c.muted,
            DT_RIGHT,
        );
    }
}
