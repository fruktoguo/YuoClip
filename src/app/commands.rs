use super::*;
use Action as A;
use windows_sys::Win32::Media::Multimedia::mciSendStringW;

impl App {
    pub(super) fn edit_menu(&self, owner: HWND, edit: HWND) {
        unsafe {
            let mut m = os::Menu::new(self.c);
            let writable = GetWindowLongW(edit, GWL_STYLE) & ES_READONLY == 0;
            let (start, end) = os::selection(edit);
            if writable
                && SendMessageW(edit, windows_sys::Win32::UI::Controls::EM_CANUNDO, 0, 0) != 0
            {
                m.entry("撤销\tCtrl+Z", A::TextCommand(WM_UNDO));
                m.sep();
            }
            if start != end {
                if writable {
                    m.entry("剪切\tCtrl+X", A::TextCommand(WM_CUT));
                }
                m.entry("复制\tCtrl+C", A::TextCommand(WM_COPY));
            }
            if writable {
                m.entry("粘贴\tCtrl+V", A::TextCommand(WM_PASTE));
                if start != end {
                    m.entry("删除\tDel", A::TextCommand(WM_CLEAR));
                }
            }
            m.sep();
            m.entry("全选\tCtrl+A", A::SelectAll);
            match m.show(owner) {
                Some(A::TextCommand(msg)) => {
                    SendMessageW(edit, msg, 0, 0);
                }
                Some(A::SelectAll) => os::select_all(edit),
                _ => {}
            }
        }
    }
    pub(super) fn tray_menu(&mut self) {
        let target = Target::foreground();
        unsafe {
            SetForegroundWindow(self.main());
        }
        let mut m = os::Menu::new(self.c);
        m.entry("打开管理器", A::Manager);
        m.entry(&format!("快速粘贴\t{}", self.cfg.hotkey), A::Quick);
        m.sep();
        m.entry(
            if self.paused {
                "恢复监听"
            } else {
                "暂停监听"
            },
            A::Pause,
        );
        m.entry("设置", A::Settings);
        m.sep();
        m.entry("退出", A::Quit);
        if let Some(a) = m.show(self.main()) {
            if a == A::Quick {
                self.quick(0, target);
            } else {
                self.act(MAIN, a);
            }
        }
    }
    pub(super) fn group_menu(&mut self, i: usize, id: i64) {
        let mut m = os::Menu::new(self.c);
        m.entry("重命名分组", A::Rename(id));
        let key = self
            .cfg
            .group_keys
            .get(&id)
            .map(ToString::to_string)
            .unwrap_or_default();
        m.entry(&format!("分组快捷键…\t{key}"), A::Record(id));
        m.sep();
        m.entry("删除分组", A::Remove(id));
        if let Some(a) = m.show(self.views[i].h) {
            self.act(i, a);
        }
    }
    fn menu(&mut self, i: usize, a: A) {
        let mut m = os::Menu::new(self.c);
        let v = &self.views[i];
        let l = &v.list;
        match a {
            A::More | A::Context => {
                if a == A::Context && !l.selected.is_empty() {
                    if i == QUICK {
                        m.entry("粘贴\tEnter", A::Paste);
                    }
                    m.entry("复制\tCtrl+C", A::Copy);
                    if l.selected.len() == 1 {
                        m.entry("预览\t空格", A::Preview);
                        m.entry("编辑\tF2", A::Edit);
                    }
                    m.entry(
                        if l.all_pinned() {
                            "取消置顶\tCtrl+P"
                        } else {
                            "置顶\tCtrl+P"
                        },
                        A::Pin,
                    );
                    m.entry("移动到分组…", A::Move);
                    m.sep();
                    m.entry("删除\tDel", A::Delete);
                } else if i == MAIN {
                    m.entry("新建内容\tCtrl+N", A::New);
                    m.entry("新建分组", A::NewGroup);
                    m.entry("选择分组…", A::Groups);
                    if let Some(id) = l.query.group {
                        m.entry("重命名分组", A::Rename(id));
                        m.entry("分组快捷键…", A::Record(id));
                        m.entry("删除分组", A::Remove(id));
                    }
                    m.sep();
                    m.entry("快速面板", A::Quick);
                    m.entry(
                        if self.paused {
                            "恢复监听"
                        } else {
                            "暂停监听"
                        },
                        A::Pause,
                    );
                    m.entry("数据管理", A::Data);
                    m.entry("设置", A::Settings);
                    m.sep();
                    m.entry("退出 YuoClip", A::Quit);
                } else {
                    m.entry("打开管理器", A::Manager);
                    m.entry("设置", A::Settings);
                }
            }
            A::Move | A::Groups => {
                if a == A::Move {
                    m.choice("移出分组", A::MoveTo(None), l.query.group.is_none());
                } else {
                    m.choice("全部", A::Scope(Scope::All), l.scope == Scope::All);
                    m.choice("已置顶", A::Scope(Scope::Pinned), l.scope == Scope::Pinned);
                }
                if !self.groups.is_empty() {
                    m.sep();
                }
                for g in &self.groups {
                    let action = if a == A::Move {
                        A::MoveTo(Some(g.id))
                    } else {
                        A::Scope(Scope::Group(g.id))
                    };
                    m.choice(
                        &format!("{}\t{}", g.name, g.count),
                        action,
                        Some(g.id) == l.query.group,
                    );
                }
                if i == MAIN {
                    m.sep();
                    m.entry("新建分组", A::NewGroup);
                }
            }
            A::Filter => {
                m.choice("仅显示置顶", A::PinnedOnly, l.query.pinned);
                m.sep();
                m.choice("全部类型", A::Type(None), l.query.kind.is_none());
                for k in Kind::ALL {
                    m.choice(k.label(), A::Type(Some(k)), l.query.kind == Some(k));
                }
                m.sep();
                for (j, label) in PERIODS.iter().enumerate() {
                    m.choice(label, A::Period(j), l.period == j);
                }
                m.sep();
                for (sort, label) in SORTS {
                    m.choice(label, A::Sort(sort), l.query.sort == sort);
                }
            }
            A::SetTheme => {
                for (j, label) in THEMES.iter().enumerate() {
                    m.choice(label, A::Theme(j), self.cfg.theme == j);
                }
            }
            A::SetAccent => {
                for (j, label) in ACCENTS.iter().enumerate() {
                    m.choice(label, A::Accent(j), self.cfg.accent == j);
                }
            }
            A::Limit => {
                for max in [500, 1000, 5000, 10000, 20000, 50000, 100000, 0] {
                    m.choice(
                        &if max == 0 {
                            "无限制".into()
                        } else {
                            format!("{max} 条")
                        },
                        A::Max(max),
                        self.cfg.max_history == max,
                    );
                }
            }
            A::Size => {
                for mb in [1, 4, 8, 16, 32, 64, 128] {
                    m.choice(&format!("{mb} MB"), A::Mb(mb), self.cfg.max_mb == mb);
                }
            }
            _ => return,
        }
        if let Some(action) = m.show(v.h) {
            self.act(i, action);
        }
    }
    pub(super) fn act(&mut self, i: usize, a: A) {
        if let Err(e) = self.command(i, a) {
            self.notice(&format!("{e:#}"));
        }
    }
    fn command(&mut self, i: usize, a: A) -> Result<()> {
        let v = &mut self.views[i];
        let h = v.h;
        v.pressed = A::None;
        v.repaint();
        if v.saving && !matches!(a, A::Minimize | A::Maximize) {
            return Ok(());
        }
        if v.page.form()
            && !matches!(
                a,
                A::Close
                    | A::Save
                    | A::Back
                    | A::Audio
                    | A::Copy
                    | A::Minimize
                    | A::Maximize
                    | A::Menu
                    | A::None
                    | A::Quit
            )
        {
            v.hint("请先保存或关闭当前内容");
            return Ok(());
        }
        if self.isolated && matches!(a, A::Startup | A::Pause | A::Paste | A::Copy) {
            v.hint("隔离模式不操作系统剪贴板或启动项");
            return Ok(());
        }
        match a {
            A::Minimize => unsafe {
                ShowWindow(h, SW_MINIMIZE);
            },
            A::Maximize => unsafe {
                ShowWindow(
                    h,
                    if IsZoomed(h) != 0 {
                        SW_RESTORE
                    } else {
                        SW_MAXIMIZE
                    },
                );
            },
            A::Quit => unsafe {
                PostQuitMessage(0);
            },
            A::Close if v.page.form() => self.act(i, A::Back),
            A::Close => self.hide(i, true),
            A::Menu => {
                self.cfg.narrow = !self.cfg.narrow;
                v.animate(&self.cfg);
                self.persist();
            }
            A::Search => os::select_all(v.search),
            A::ClearSearch => {
                os::set_text(v.search, "");
                os::focus(v.search);
            }
            A::Quick => self.quick(0, Target::foreground()),
            A::Manager => self.manager(Page::List),
            A::Settings => self.manager(Page::Settings),
            A::Data => self.manager(Page::Data),
            A::Pause => {
                if !self.listening {
                    self.listening = unsafe { AddClipboardFormatListener(self.main()) != 0 };
                    ensure!(self.listening, "无法注册剪贴板监听");
                }
                self.paused = !self.paused;
                os::tray(self.main(), NIM_MODIFY, self.paused, "");
                self.notice(if self.paused {
                    "已暂停监听"
                } else {
                    "已恢复监听"
                });
            }
            A::More
            | A::Context
            | A::Move
            | A::Groups
            | A::Filter
            | A::Limit
            | A::Size
            | A::SetTheme
            | A::SetAccent => self.menu(i, a),
            A::Scope(scope) => {
                v.page = Page::List;
                v.list.set_scope(scope);
                v.list.set_period(0);
                v.layout();
                v.reload(&self.workers, true);
                os::focus(if i == QUICK { v.search } else { h });
            }
            A::Type(_) | A::Sort(_) | A::Period(_) | A::PinnedOnly => {
                let l = &mut v.list;
                match a {
                    A::Type(t) => {
                        l.query.kind = t;
                        if l.query.group.is_none() {
                            l.scope = t.map(Scope::Type).unwrap_or(if l.query.pinned {
                                Scope::Pinned
                            } else {
                                Scope::All
                            });
                        }
                    }
                    A::Period(n) => l.set_period(n),
                    A::Sort(s) => l.query.sort = s,
                    _ => {
                        l.query.pinned = !l.query.pinned;
                        if matches!(l.scope, Scope::Pinned | Scope::All) {
                            l.scope = if l.query.pinned {
                                Scope::Pinned
                            } else {
                                Scope::All
                            };
                        }
                    }
                }
                v.reload(&self.workers, true);
            }
            A::Back => {
                let recording = matches!(v.page, Page::Record(_));
                v.leave_form();
                self.stop_audio();
                if recording {
                    self.bind();
                }
                if self.views[i].page == Page::List {
                    self.views[i].reload(&self.workers, false);
                }
            }
            A::New => v.form(Page::New, "", "", true),
            A::NewGroup => v.form(Page::Group(None), "", "", false),
            A::Rename(id) => {
                if let Some(g) = self.groups.iter().find(|g| g.id == id) {
                    v.form(Page::Group(Some(id)), &g.name, "", false);
                }
            }
            A::Remove(id) => {
                if os::confirm(h, "删除这个分组？其中的记录将移回全部历史。") {
                    self.workers.run(move |s| {
                        s.remove_group(id)?;
                        Ok(Reply::Changed("已删除分组".into()))
                    });
                }
            }
            A::MoveTo(group) => {
                let ids = v.list.ids();
                self.workers.run(move |s| {
                    s.move_to(&ids, group)?;
                    Ok(Reply::Changed("已移动".into()))
                });
            }
            A::Delete => {
                let ids = v.list.ids();
                if ids.is_empty() {
                    return Ok(());
                }
                if (ids.len() > 1 || v.list.all_pinned())
                    && !os::confirm(h, &format!("确定删除选中的 {} 条记录？", ids.len()))
                {
                    return Ok(());
                }
                self.workers.run(move |s| {
                    s.delete(&ids)?;
                    Ok(Reply::Changed("已删除".into()))
                });
            }
            A::Pin => {
                let on = !v.list.all_pinned();
                let ids = v.list.ids();
                if ids.is_empty() {
                    return Ok(());
                }
                self.workers.run(move |s| {
                    s.pin(&ids, on)?;
                    Ok(Reply::Changed(
                        if on { "已置顶" } else { "已取消置顶" }.into(),
                    ))
                });
            }
            A::Edit | A::Preview => {
                if let Some(row) = v.list.current() {
                    let id = row.id;
                    v.waiting = Some((id, a == A::Preview));
                    self.workers.run(move |s| {
                        let clip = s.get(id)?;
                        let body = clip.preview_text();
                        Ok(Reply::Detail(i, id, clip, body))
                    });
                }
            }
            A::Save => self.save(i)?,
            A::Copy => {
                let ids = if let Page::Preview(id) = v.page {
                    vec![id]
                } else {
                    v.list.ids()
                };
                if !ids.is_empty() {
                    ensure!(self.workers.copy(ids), "剪贴板正忙，请重试");
                }
            }
            A::Paste if i == QUICK => {
                if v.list.searching {
                    v.list.enter_after_search = true;
                    v.reload(&self.workers, true);
                    return Ok(());
                }
                let Some(row) = v.list.current() else {
                    v.list.enter_after_search = !v.list.pending.is_empty();
                    return Ok(());
                };
                let id = row.id;
                let direct = self.cfg.direct && self.previous != Some(id);
                self.previous = Some(id);
                self.hide(QUICK, true);
                ensure!(
                    self.workers.paste(id, self.target, direct, self.cfg.bump),
                    "剪贴板正忙，请重试"
                );
            }
            A::Exclude => v.form(Page::Exclude, "", &self.cfg.exclude.join("\r\n"), true),
            A::Record(g) => {
                v.form(Page::Record(g), "", "", false);
                self.unbind();
            }
            A::Audio => self.play(i)?,
            A::Theme(_)
            | A::Accent(_)
            | A::Acrylic
            | A::Startup
            | A::Direct
            | A::Bump
            | A::HoverActions
            | A::Capture(_)
            | A::Max(_)
            | A::Mb(_) => {
                let c = &mut self.cfg;
                match a {
                    A::Theme(n) => c.theme = n,
                    A::Accent(n) => c.accent = n,
                    A::Acrylic => c.acrylic = !c.acrylic,
                    A::Startup => {
                        os::set_startup(!self.startup)?;
                        self.startup = os::startup();
                    }
                    A::Direct => c.direct = !c.direct,
                    A::Bump => c.bump = !c.bump,
                    A::HoverActions => c.hover_actions = !c.hover_actions,
                    A::Capture(n) => c.capture[n] = !c.capture[n],
                    A::Max(n) => c.max_history = n,
                    A::Mb(n) => c.max_mb = n,
                    _ => {}
                }
                if matches!(a, A::Theme(_) | A::Accent(_) | A::Acrylic) {
                    self.theme();
                }
                self.persist();
            }
            A::Folder => os::open_dir(h, &self.dir),
            A::Export => {
                if let Some(path) = os::choose_db(h, true) {
                    v.hint("正在导出备份…");
                    self.workers.run(move |s| {
                        s.backup(&path)?;
                        Ok(Reply::Notice("备份已导出".into()))
                    });
                }
            }
            A::Import(legacy) => {
                if let Some(path) = os::choose_db(h, false) {
                    v.hint("正在合并历史…");
                    self.workers.run(move |s| {
                        let n = if legacy {
                            s.import_legacy(&path)?
                        } else {
                            s.import(&path)?
                        };
                        Ok(Reply::Changed(format!("已合并 {n} 条记录")))
                    });
                }
            }
            A::Vacuum => {
                v.hint("正在压缩…");
                self.workers.run(|s| {
                    s.vacuum()?;
                    Ok(Reply::Changed("数据库压缩完成".into()))
                });
            }
            A::Clear
                if os::confirm(
                    h,
                    "确定永久删除当前数据库中的全部记录和分组？\n此操作不能撤销，建议先导出备份。",
                ) =>
            {
                self.thumbs.clear();
                self.fifo.clear();
                self.workers.run(|s| {
                    s.clear()?;
                    Ok(Reply::Changed("历史记录已清空".into()))
                });
            }
            _ => {}
        }
        Ok(())
    }
    fn save(&mut self, i: usize) -> Result<()> {
        let v = &mut self.views[i];
        let title = os::text(v.title).trim().to_string();
        let body = os::text(v.body);
        let max = self.cfg.max_history;
        let group = v.list.query.group;
        match v.page {
            Page::Exclude => {
                self.cfg.exclude = body
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                v.leave_form();
                self.persist();
                return Ok(());
            }
            Page::Group(id) => {
                ensure!(!title.is_empty(), "请填写分组名称");
                self.workers.run(move |s| {
                    if let Some(id) = id {
                        s.rename_group(id, &title)?;
                    } else {
                        s.add_group(&title)?;
                    }
                    Ok(Reply::Saved(i))
                });
            }
            Page::New | Page::Edit(_) => {
                let page = v.page;
                let editable = v.editing;
                if editable {
                    ensure!(!body.is_empty(), "请填写正文");
                    ensure!(body.encode_utf16().count() < 64 * 1024 * 1024, "正文过大");
                }
                self.workers.run(move |s| {
                    if let Page::Edit(id) = page {
                        s.edit(id, &title, editable.then_some(&body))?;
                    } else {
                        let mut clip = Clip::text(&body);
                        clip.source = "手动创建".into();
                        clip.title = title;
                        s.insert(&clip, group, max)?;
                    }
                    Ok(Reply::Saved(i))
                });
            }
            _ => return Ok(()),
        }
        v.saving = true;
        v.repaint();
        Ok(())
    }
    pub(super) fn stop_audio(&mut self) {
        if self.playing.take().is_some() {
            let _ = mci("close yuo_clip");
        }
        self.audio_file = None;
    }
    fn play(&mut self, i: usize) -> Result<()> {
        if self.playing.is_some() {
            self.stop_audio();
            return Ok(());
        }
        let v = &self.views[i];
        let Some(clip) = &v.clip else { return Ok(()) };
        let Some(f) = clip.formats.iter().find(|f| f.kind() == Kind::Audio) else {
            return Ok(());
        };
        let path = if f.data.starts_with(b"RIFF") && f.data.get(8..12) == Some(b"WAVE") {
            use std::io::Write;
            let mut file = tempfile::Builder::new().suffix(".wav").tempfile()?;
            file.write_all(&f.data)?;
            file.flush()?;
            let path = file.path().to_string_lossy().into_owned();
            self.audio_file = Some(file);
            path
        } else {
            let files = clip.paths();
            let path = files
                .first()
                .ok_or_else(|| anyhow::anyhow!("找不到音频文件"))?;
            ensure!(
                path.as_bytes().get(1..3) == Some(b":\\")
                    && !path.contains(['"', '\r', '\n'])
                    && path
                        .to_lowercase()
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| matches!(
                            ext,
                            "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "wma"
                        )),
                "无法播放此音频路径"
            );
            path.clone()
        };
        mci(&format!("open \"{path}\" alias yuo_clip"))?;
        self.playing = Some(v.list.current().map_or(0, |r| r.id));
        mci("play yuo_clip")
    }
}
fn mci(cmd: &str) -> Result<()> {
    let err = unsafe { mciSendStringW(os::wide(cmd).as_ptr(), null_mut(), 0, null_mut()) };
    ensure!(err == 0, "系统播放器无法播放该格式或文件已移走 ({err})");
    Ok(())
}
