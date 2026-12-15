//! Win32 clipboard I/O. Run capture, copy and paste on the clipboard worker:
//! even a single GetClipboardData call may wait for another app to render data.
mod formats;
mod input;
#[cfg(test)]
mod tests;

pub use input::{Target, paste};

use crate::model::{CaptureOptions, Clip, Format};
use anyhow::{Context, Result, bail, ensure};
use formats::{MARKER, MAX_BYTES, MAX_FORMATS, NATIVE, native_id};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{ptr, slice, thread, time::Duration};
use windows_sys::Win32::{
    Foundation::{GetLastError, GlobalFree, HGLOBAL, HWND, SetLastError},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
            GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
            RegisterClipboardFormatW, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

fn window_ids(window: HWND) -> (u32, u32) {
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(window, &mut pid) };
    (tid, pid)
}

fn source_app() -> Option<String> {
    let owner = unsafe { GetClipboardOwner() };
    if owner.is_null() {
        return None;
    }
    let (_, pid) = window_ids(owner);
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    // OpenProcess returned an owned, non-null process handle.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
    } == 0
    {
        return None;
    }
    let path = String::from_utf16(&path[..len as usize]).ok()?;
    Some(formats::process_name(&path).to_owned())
}

struct Clipboard;

impl Clipboard {
    fn open(owner: HWND) -> Result<Self> {
        for delay in [0, 5, 10, 20, 40] {
            if delay != 0 {
                thread::sleep(Duration::from_millis(delay));
            }
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
        }
        Err(io::Error::last_os_error()).context("无法打开剪贴板")
    }

    fn available(&self) -> Result<Vec<(u32, String)>> {
        let mut result = Vec::new();
        let mut id = 0;
        // Never read a partial enumeration: a privacy marker may come last.
        for _ in 0..=MAX_FORMATS {
            unsafe { SetLastError(0) };
            id = unsafe { EnumClipboardFormats(id) };
            if id == 0 {
                if unsafe { GetLastError() } != 0 {
                    return Err(io::Error::last_os_error()).context("无法枚举剪贴板格式");
                }
                return Ok(result);
            }
            if let Some(&(_, name)) = NATIVE.iter().find(|&&(n, _)| u32::from(n) == id) {
                result.push((id, name.to_owned()));
            } else if (0xc000..=0xffff).contains(&id) {
                let mut buf = [0u16; 256];
                let len =
                    unsafe { GetClipboardFormatNameW(id, buf.as_mut_ptr(), buf.len() as i32) };
                ensure!(len > 0, "无法读取剪贴板注册格式名");
                let name = String::from_utf16(&buf[..len as usize])?;
                // A registered string named "CF_HDROP" is not native CF_HDROP.
                if native_id(&name).is_none() {
                    result.push((id, name));
                }
            }
        }
        bail!("剪贴板格式数超过上限")
    }

    fn read(&self, id: u32, limit: usize) -> Option<Vec<u8>> {
        // The system owns this handle. No pointer may outlive the lock.
        let handle = unsafe { GetClipboardData(id) };
        if handle.is_null() {
            return None;
        }
        let mut size = unsafe { GlobalSize(handle) };
        if id == u32::from(CF_UNICODETEXT) {
            // Text is accepted only if its NUL is inside the bounded prefix.
            size = size.min(limit);
        }
        if size == 0 || size > limit {
            return None;
        }
        let lock = Lock::new(handle).ok()?;
        Some(unsafe { slice::from_raw_parts(lock.bytes, size) }.to_vec())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

struct Lock {
    handle: HGLOBAL,
    bytes: *mut u8,
}

impl Lock {
    fn new(handle: HGLOBAL) -> io::Result<Self> {
        let bytes = unsafe { GlobalLock(handle) }.cast::<u8>();
        if bytes.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { handle, bytes })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            GlobalUnlock(self.handle);
        }
    }
}

/// Ticket taken when the UI receives a notification or queues a user action.
/// Check it *under* OpenClipboard, since waiting for another owner can take time.
#[derive(Clone, Copy)]
pub struct Sequence(u32);
impl Sequence {
    pub fn current() -> Self {
        Self(unsafe { GetClipboardSequenceNumber() })
    }
    fn matches(self, now: Self) -> bool {
        self.0 == now.0
    }
}

pub fn capture(options: &CaptureOptions, expected: Sequence) -> Result<Option<Clip>> {
    if options.max_bytes == 0 {
        return Ok(None);
    }
    let clipboard = Clipboard::open(ptr::null_mut())?;
    if !expected.matches(Sequence::current()) {
        return Ok(None);
    }
    let source = source_app().unwrap_or_default();
    if formats::excluded(&source, &options.excluded) {
        return Ok(None);
    }
    let formats = formats::select(options, clipboard.available()?, |id, limit| {
        clipboard.read(id, limit)
    });
    Ok((!formats.is_empty()).then_some(Clip {
        source,
        formats,
        ..Default::default()
    }))
}

fn format_id(name: &str) -> Result<u32> {
    if let Some(id) = native_id(name) {
        return Ok(id);
    }
    ensure!(
        !name.is_empty() && !name.contains('\0') && name.encode_utf16().count() <= 255,
        "无效的剪贴板格式名"
    );
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    let id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    if !(0xc000..=0xffff).contains(&id) {
        return Err(io::Error::last_os_error()).context("无法注册剪贴板格式");
    }
    Ok(id)
}

/// Owns the allocation until SetClipboardData succeeds, including on early returns.
struct Pending {
    id: u32,
    handle: HGLOBAL,
}

impl Pending {
    fn new(id: u32, bytes: &[u8]) -> Result<Self> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error()).context("无法分配剪贴板内存");
        }
        let block = Self { id, handle };
        let lock = Lock::new(handle)?;
        // Fresh allocation is at least bytes.len() and does not alias bytes.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), lock.bytes, bytes.len()) };
        Ok(block)
    }

    fn publish(self, _clipboard: &Clipboard) -> Result<()> {
        if unsafe { SetClipboardData(self.id, self.handle) }.is_null() {
            return Err(io::Error::last_os_error())
                .with_context(|| format!("无法写入剪贴板格式 {}", self.id));
        }
        std::mem::forget(self); // Ownership transferred to Windows.
        Ok(())
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.handle);
        }
    }
}

pub fn copy(owner: isize, clip: &Clip, expected: Sequence) -> Result<()> {
    let owner = owner as HWND;
    ensure!(
        !owner.is_null() && window_ids(owner).1 == std::process::id(),
        "剪贴板所有者窗口无效"
    );
    ensure!(
        (1..=MAX_FORMATS).contains(&clip.formats.len()),
        "剪贴板格式数无效"
    );
    // Validate, decode and allocate before touching the previous clipboard.
    let mut remaining = MAX_BYTES;
    let mut blocks = vec![Pending::new(format_id(MARKER)?, &1u32.to_le_bytes())?];
    for format in &clip.formats {
        if !formats::publishable(format) {
            continue;
        }
        ensure!(format.data.len() <= remaining, "剪贴板内容过大");
        remaining -= format.data.len();
        ensure!(formats::valid(format), "剪贴板格式数据无效");
        let id = format_id(&format.name)?;
        ensure!(!blocks.iter().any(|b| b.id == id), "重复的剪贴板格式");
        blocks.push(Pending::new(id, &format.data)?);
    }
    ensure!(blocks.len() > 1, "记录中没有可复制的格式");
    if blocks.iter().any(|b| b.id == u32::from(CF_HDROP)) {
        blocks.push(Pending::new(
            format_id("Preferred DropEffect")?,
            &DROPEFFECT_COPY.to_le_bytes(),
        )?);
    }
    // Keep the original encoded stream even if the compatibility DIB cannot be made.
    if !blocks
        .iter()
        .any(|b| b.id == u32::from(CF_DIB) || b.id == u32::from(CF_DIBV5))
        && let Some(image) = clip
            .formats
            .iter()
            .find(|f| formats::encoded_image(&f.name.to_ascii_lowercase()))
        && let Ok(bytes) = crate::media::to_dib(image)
    {
        let dib = Format::new("CF_DIB", bytes);
        if formats::valid(&dib)
            && let Ok(block) = Pending::new(CF_DIB.into(), &dib.data)
        {
            blocks.push(block);
        }
    }

    let clipboard = Clipboard::open(owner)?;
    ensure!(
        expected.matches(Sequence::current()),
        "剪贴板已有新内容，已取消写入"
    );
    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error()).context("无法清空剪贴板");
    }
    // Publish the marker first so even a partially failed write cannot be captured.
    for block in blocks {
        block.publish(&clipboard)?;
    }
    Ok(())
}
