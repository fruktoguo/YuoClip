use super::{Sequence, copy, formats, window_ids};
use crate::model::Clip;
use anyhow::{Result, bail};
use std::{mem::size_of, thread, time::Duration};
use windows_sys::Win32::{
    Foundation::HWND,
    System::DataExchange::GetClipboardOwner,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            KEYEVENTF_UNICODE, SendInput, VK_BACK, VK_CONTROL, VK_OEM_CLEAR, VK_V,
        },
        WindowsAndMessaging::{
            GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, GUITHREADINFO,
            GetForegroundWindow, GetGUIThreadInfo, IsIconic, SW_RESTORE, SetForegroundWindow,
            ShowWindowAsync,
        },
    },
};

/// A snapshot, not ownership of a window or permission to activate it later.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Target {
    window: isize,
    focus: isize,
    tid: u32,
    pid: u32,
}

impl Target {
    pub fn foreground() -> Self {
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return Self::default();
        }
        let (tid, pid) = window_ids(window);
        if tid == 0 || pid == 0 || pid == std::process::id() {
            return Self::default();
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(tid, &mut info) } == 0
            || info.hwndActive != window
            || info.hwndFocus.is_null()
            || info.flags
                & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)
                != 0
            || unsafe { GetForegroundWindow() } != window
        {
            return Self::default();
        }
        Self {
            window: window as isize,
            focus: info.hwndFocus as isize,
            tid,
            pid,
        }
    }

    /// UI thread only. Request activation once; do not attach input queues,
    /// force child focus or wait for the other application's message pump.
    pub fn restore(&self) -> bool {
        let window = self.window as HWND;
        if window.is_null() || window_ids(window) != (self.tid, self.pid) {
            return false;
        }
        let current = unsafe { GetForegroundWindow() };
        if current == window {
            return Self::foreground() == *self;
        }
        if !current.is_null() && window_ids(current).1 != std::process::id() {
            return false;
        }
        unsafe {
            if IsIconic(window) != 0 {
                ShowWindowAsync(window, SW_RESTORE);
            }
            SetForegroundWindow(window) != 0
        }
    }

    fn wait_ready(&self) -> bool {
        if self.window == 0 {
            return false;
        }
        let mut acquired = false;
        for attempt in 0..=40 {
            let now = Self::foreground();
            if now == *self {
                acquired = true;
                if keys_released() {
                    return true;
                }
            } else if acquired || now.window != 0 || attempt >= 8 {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn can_send(&self) -> bool {
        self.window != 0 && keys_released() && Self::foreground() == *self
    }
}

// Both the main and group shortcuts are configurable. Observe the high bit
// only; never synthesize key-ups for keys the user is still holding.
fn keys_released() -> bool {
    (VK_BACK..=VK_OEM_CLEAR).all(|key| unsafe { GetAsyncKeyState(i32::from(key)) >= 0 })
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn direct_inputs(clip: &Clip, direct: bool) -> Option<Vec<INPUT>> {
    let [text] = clip.formats.as_slice() else {
        return None;
    };
    if !direct
        || text.name != "CF_UNICODETEXT"
        || text.data.len() > 2 * (20 + 1)
        || !formats::valid(text)
    {
        return None;
    }
    let words = text.data[..text.data.len() - 2]
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]));
    // Newlines, Tab and other controls can navigate or submit a form.
    if !char::decode_utf16(words.clone()).all(|c| c.is_ok_and(|c| !c.is_control())) {
        return None;
    }
    Some(
        words
            .flat_map(|word| {
                [
                    key(0, word, KEYEVENTF_UNICODE),
                    key(0, word, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ]
            })
            .collect(),
    )
}

fn ctrl_v() -> [INPUT; 4] {
    [
        key(VK_CONTROL, 0, 0),
        key(VK_V, 0, 0),
        key(VK_V, 0, KEYEVENTF_KEYUP),
        key(VK_CONTROL, 0, KEYEVENTF_KEYUP),
    ]
}

fn inject(events: &[INPUT], shortcut: bool) -> Result<bool> {
    let send = |events: &[INPUT]| unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    };
    let sent = send(events);
    if sent == events.len() {
        return Ok(true);
    }
    if sent == 0 {
        return Ok(false);
    }
    // Do not replay partially inserted text. Release only our unmatched downs.
    if shortcut {
        send(&events[if sent == 2 { 2 } else { 3 }..]);
    } else if sent % 2 != 0 {
        send(&events[sent..sent + 1]);
    }
    bail!("仅发送了部分按键，已停止粘贴")
}

/// Worker thread only, after Target::restore. False means the clipboard is
/// populated but no keys were sent. Never activate a window from this thread.
pub fn paste(
    owner: isize,
    clip: &Clip,
    target: Target,
    direct: bool,
    expected: Sequence,
) -> Result<bool> {
    paste_with(
        clip,
        direct,
        target.wait_ready(),
        || target.can_send(),
        || {
            copy(owner, clip, expected)?;
            Ok(unsafe { GetClipboardOwner() } as isize == owner)
        },
        inject,
    )
}

// Keep the decision to send, retry via Ctrl+V or just copy independent of
// the desktop. Once a target check fails, this operation must not send keys.
fn paste_with(
    clip: &Clip,
    direct: bool,
    mut ready: bool,
    mut can_send: impl FnMut() -> bool,
    copy_and_check_owner: impl FnOnce() -> Result<bool>,
    mut send: impl FnMut(&[INPUT], bool) -> Result<bool>,
) -> Result<bool> {
    if ready && let Some(events) = direct_inputs(clip, direct) {
        ready = can_send();
        if ready && send(&events, false)? {
            return Ok(true);
        }
    }
    // Decoding or opening the clipboard may have taken time. Recheck both
    // clipboard ownership and the exact foreground control before Ctrl+V.
    if !copy_and_check_owner()? || !ready || !can_send() {
        return Ok(false);
    }
    send(&ctrl_v(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Format;

    #[test]
    fn failed_focus_or_ownership_only_copies() {
        for (ready, focused, owner, direct) in [
            (false, true, true, true),
            (true, false, true, true),
            (true, false, true, false),
            (true, true, false, false),
        ] {
            let mut copied = false;
            let sent = paste_with(
                &Clip::text("hi"),
                direct,
                ready,
                || focused,
                || {
                    copied = true;
                    Ok(owner)
                },
                |_, _| panic!("must not inject"),
            )
            .unwrap();
            assert!(copied && !sent);
        }
    }

    #[test]
    fn direct_success_skips_copy_and_repeated_selection_uses_ctrl_v() {
        for (direct, accepted) in [(true, true), (true, false), (false, true)] {
            let mut copied = false;
            let mut shortcuts = Vec::new();
            let sent = paste_with(
                &Clip::text("hi"),
                direct,
                true,
                || true,
                || {
                    copied = true;
                    Ok(true)
                },
                |_, shortcut| {
                    shortcuts.push(shortcut);
                    Ok(shortcut || accepted)
                },
            )
            .unwrap();
            assert!(sent);
            assert_eq!(copied, !direct || !accepted);
            let expected: &[bool] = match (direct, accepted) {
                (true, true) => &[false],
                (true, false) => &[false, true],
                (false, _) => &[true],
            };
            assert_eq!(shortcuts, expected);
        }
    }

    #[test]
    fn direct_is_single_format_and_counts_utf16_units() {
        let short = Clip::text(&"🍉".repeat(10));
        let events = direct_inputs(&short, true).unwrap();
        assert_eq!(events.len(), 40);
        // These INPUTs were constructed with the keyboard union member.
        for (pair, word) in events.chunks_exact(2).zip("🍉".repeat(10).encode_utf16()) {
            for (event, flags) in pair
                .iter()
                .zip([KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP])
            {
                let key = unsafe { event.Anonymous.ki };
                assert_eq!((key.wVk, key.wScan, key.dwFlags), (0, word, flags));
            }
        }
        assert!(direct_inputs(&short, false).is_none());
        let mut mixed = short;
        mixed.formats.push(Format::new("HTML Format", vec![1]));
        assert!(direct_inputs(&mixed, true).is_none());
        for text in ["", "\n", "a\rb", "a\tb", "a\0b", "1234567890123456789🍉"] {
            assert!(direct_inputs(&Clip::text(text), true).is_none());
        }
    }

    #[test]
    fn paste_chord_releases_both_keys() {
        let keys = ctrl_v().map(|event| {
            let key = unsafe { event.Anonymous.ki };
            (key.wVk, key.dwFlags)
        });
        assert_eq!(
            keys,
            [
                (VK_CONTROL, 0),
                (VK_V, 0),
                (VK_V, KEYEVENTF_KEYUP),
                (VK_CONTROL, KEYEVENTF_KEYUP)
            ]
        );
    }
}
