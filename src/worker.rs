//! Blocking clipboard I/O, SQLite and image decoding must never run in WM_PAINT.
use crate::config::Config;
use anyhow::{Result, ensure};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};
use yuoclip::{
    clipboard::{self, Sequence, Target},
    media::Frame,
    model::*,
    store::Store,
};

pub const READY: u32 = WM_APP + 1;
pub const PAGE: usize = 180;

pub enum Reply {
    Page {
        view: usize,
        generation: u64,
        offset: usize,
        rows: Vec<Row>,
        stats: Stats,
    },
    Groups(Vec<Group>),
    Changed(String),
    Detail(usize, i64, Clip, String),
    Photo(usize, i64, Result<Vec<Frame>>),
    Thumbnail(i64, Option<Frame>),
    Copied,
    Pasted(bool),
    Notice(String),
    Error(String),
    Saved(usize),
    Silent,
}
#[derive(Clone)]
struct Output {
    hwnd: isize,
    tx: Sender<Reply>,
}
impl Output {
    fn send(&self, r: Result<Reply>) {
        if matches!(r, Ok(Reply::Silent)) {
            return;
        }
        let reply = r.unwrap_or_else(|e| Reply::Error(format!("{e:#}")));
        if self.tx.send(reply).is_ok() {
            unsafe {
                PostMessageW(self.hwnd as HWND, READY, 0, 0);
            }
        }
    }
}
type Job = Box<dyn FnOnce(&mut Store) -> Result<Reply> + Send>;

enum Io {
    Capture(CaptureOptions, usize),
    Copy(Vec<i64>),
    Paste(i64, Target, bool, bool),
}

#[derive(Default)]
struct Requests {
    full: [Option<i64>; 2],
    visible: [Vec<i64>; 2],
    sent: std::collections::HashSet<i64>,
}
impl Requests {
    fn next(&mut self) -> Option<(usize, i64, bool)> {
        for (view, request) in self.full.iter_mut().enumerate().rev() {
            if let Some(id) = request.take() {
                return Some((view, id, true));
            }
        }
        for ids in self.visible.iter_mut().rev() {
            while let Some(id) = ids.pop() {
                if self.sent.insert(id) {
                    return Some((0, id, false));
                }
            }
        }
        None
    }
}
pub struct Workers {
    pub replies: Receiver<Reply>,
    store: Sender<Job>,
    io: SyncSender<(Sequence, Io)>,
    pictures: SyncSender<()>,
    requests: Arc<Mutex<Requests>>,
    generations: Arc<[AtomicU64; 2]>,
    joins: Vec<JoinHandle<()>>,
}

impl Workers {
    pub fn start(hwnd: HWND, path: &Path, mut db: Store) -> Result<Self> {
        let (tx, replies) = mpsc::channel();
        let output = Output {
            hwnd: hwnd as isize,
            tx,
        };
        let (store, work) = mpsc::channel::<Job>();
        let out = output.clone();
        let writer = thread::Builder::new()
            .name("history".into())
            .spawn(move || {
                for task in work {
                    out.send(task(&mut db));
                }
            })?;
        // Separate connections let Ctrl+V and previews continue during a big import (WAL).
        let mut reader = Store::open(path)?;
        let (io, requests) = mpsc::sync_channel(12);
        let out = output.clone();
        let write = store.clone();
        let clipboard = thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                for (sequence, request) in requests {
                    let result = (|| -> Result<Reply> {
                        match request {
                            Io::Capture(options, max) => {
                                if let Some(clip) = clipboard::capture(&options, sequence)? {
                                    // Limit retained blobs: wait for insertion before accepting another capture.
                                    let (done, wait) = mpsc::channel();
                                    write
                                        .send(Box::new(move |s| {
                                            let result = s.insert(&clip, None, max);
                                            let _ = done.send(());
                                            result?;
                                            Ok(Reply::Changed(String::new()))
                                        }))
                                        .map_err(|_| anyhow::anyhow!("历史记录服务已结束"))?;
                                    wait.recv()?;
                                }
                                Ok(Reply::Silent)
                            }
                            Io::Copy(ids) => {
                                let clip = selection(&mut reader, &ids)?;
                                clipboard::copy(out.hwnd, &clip, sequence)?;
                                Ok(Reply::Copied)
                            }
                            Io::Paste(id, target, direct, bump) => {
                                let clip = reader.get(id)?;
                                let sent =
                                    clipboard::paste(out.hwnd, &clip, target, direct, sequence)?;
                                if sent {
                                    let _ = write.send(Box::new(move |s| {
                                        s.touch(id, bump)?;
                                        Ok(Reply::Changed(String::new()))
                                    }));
                                }
                                Ok(Reply::Pasted(sent))
                            }
                        }
                    })();
                    out.send(result);
                }
            })?;
        let (pictures, queue) = mpsc::sync_channel(1);
        let requests = Arc::new(Mutex::new(Requests::default()));
        let pending = requests.clone();
        let mut images = Store::open(path)?;
        let decoder = thread::Builder::new()
            .name("preview".into())
            .spawn(move || {
                for () in queue {
                    loop {
                        let job = pending.lock().unwrap().next();
                        let Some((v, id, full)) = job else { break };
                        let frames = images.picture(id, full);
                        output.send(if full {
                            Ok(Reply::Photo(v, id, frames))
                        } else {
                            Ok(Reply::Thumbnail(
                                id,
                                frames.ok().and_then(|v| v.into_iter().next()),
                            ))
                        });
                    }
                }
            })?;
        Ok(Self {
            replies,
            store,
            io,
            pictures,
            requests,
            generations: Arc::default(),
            joins: vec![writer, clipboard, decoder],
        })
    }
    pub fn run(&self, f: impl FnOnce(&mut Store) -> Result<Reply> + Send + 'static) {
        let _ = self.store.send(Box::new(f));
    }
    pub fn groups(&self) {
        self.run(|s| Ok(Reply::Groups(s.groups()?)));
    }
    pub fn list(&self, view: usize, generation: u64, query: Query, offset: usize) {
        let current = self.generations.clone();
        current[view].store(generation, Ordering::Relaxed);
        self.run(move |s| {
            if current[view].load(Ordering::Relaxed) != generation {
                return Ok(Reply::Silent);
            }
            let (rows, stats) = s.card_page(&query, offset, PAGE)?;
            Ok(Reply::Page {
                view,
                generation,
                offset,
                rows,
                stats,
            })
        });
    }
    pub fn capture(&self, c: &Config) -> bool {
        self.io
            .try_send((Sequence::current(), Io::Capture(c.options(), c.max_history)))
            .is_ok()
    }
    pub fn copy(&self, ids: Vec<i64>) -> bool {
        self.io
            .try_send((Sequence::current(), Io::Copy(ids)))
            .is_ok()
    }
    pub fn paste(&self, id: i64, target: Target, direct: bool, bump: bool) -> bool {
        self.io
            .try_send((Sequence::current(), Io::Paste(id, target, direct, bump)))
            .is_ok()
    }
    pub fn picture(&self, view: usize, id: i64) {
        self.requests.lock().unwrap().full[view] = Some(id);
        let _ = self.pictures.try_send(());
    }
    pub fn thumbnails(&self, view: usize, ids: Vec<i64>) {
        let wake = !ids.is_empty();
        self.requests.lock().unwrap().visible[view] = ids;
        if wake {
            let _ = self.pictures.try_send(());
        }
    }
    pub fn received(&self, id: i64) {
        self.requests.lock().unwrap().sent.remove(&id);
    }
    pub fn close(self) {
        drop(self.io);
        drop(self.store);
        *self.requests.lock().unwrap() = Requests::default();
        drop(self.pictures);
        for t in self.joins {
            let _ = t.join();
        }
    }
}

fn selection(db: &mut Store, ids: &[i64]) -> Result<Clip> {
    let Some(&id) = ids.first() else {
        anyhow::bail!("未选择记录")
    };
    let first = db.get(id)?;
    if ids.len() == 1 {
        return Ok(first);
    }
    if let Some(mut text) = first.plain() {
        for id in &ids[1..] {
            let Some(part) = db.get(*id)?.plain() else {
                return Ok(first);
            };
            ensure!(text.len() + part.len() < 64 * 1024 * 1024, "合并文本过大");
            text.push_str("\r\n");
            text.push_str(&part);
        }
        return Ok(Clip::text(&text));
    }
    let mut paths = first.paths();
    if !paths.is_empty() {
        for id in &ids[1..] {
            let extra = db.get(*id)?.paths();
            if extra.is_empty() {
                return Ok(first);
            }
            paths.extend(extra);
        }
        return Ok(Clip {
            formats: vec![Format::files(&paths)],
            ..Default::default()
        });
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picture_queue_prioritizes_previews_and_skips_stale_or_shared_cards() {
        let mut q = Requests {
            visible: [vec![1, 2], vec![3, 2]],
            full: [Some(10), Some(11)],
            ..Default::default()
        };
        assert_eq!(q.next(), Some((1, 11, true)));
        assert_eq!(q.next(), Some((0, 10, true)));
        assert_eq!(q.next(), Some((0, 2, false)));
        q.visible[1] = vec![4];
        assert_eq!(q.next(), Some((0, 4, false)));
        assert_eq!(q.next(), Some((0, 1, false)));
        assert_eq!(q.next(), None);
    }
    #[test]
    fn multiselect_preserves_view_order() {
        let temp = tempfile::tempdir().unwrap();
        let mut s = Store::open(&temp.path().join("test.db")).unwrap();
        let a = s.insert(&Clip::text("甲"), None, 0).unwrap();
        let b = s.insert(&Clip::text("乙"), None, 0).unwrap();
        assert_eq!(
            selection(&mut s, &[b, a]).unwrap().plain().unwrap(),
            "乙\r\n甲"
        );
    }
}
