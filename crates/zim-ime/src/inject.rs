//! Unicode text injection and key event helpers built on `SendInput`.

#![cfg(windows)]

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VK_BACK, VK_LEFT, VK_RIGHT,
};

fn key_event(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn push_vk(events: &mut Vec<INPUT>, vk: u16, extended: bool) {
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16 };
    let base = if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    events.push(key_event(vk, scan, base));
    events.push(key_event(vk, scan, base | KEYEVENTF_KEYUP));
}

fn push_text(events: &mut Vec<INPUT>, text: &str) {
    for unit in text.encode_utf16() {
        events.push(key_event(0, unit, KEYEVENTF_UNICODE));
        events.push(key_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
}

fn send(events: &[INPUT]) {
    if events.is_empty() {
        return;
    }
    unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

pub fn send_backspaces(count: usize) {
    let mut events = Vec::with_capacity(count * 2);
    for _ in 0..count {
        push_vk(&mut events, VK_BACK as u16, false);
    }
    send(&events);
}

pub fn send_text(text: &str) {
    let mut events = Vec::with_capacity(text.encode_utf16().count() * 2);
    push_text(&mut events, text);
    send(&events);
}

/// Insert text, then move the caret left by `left` characters (auto-pairing).
pub fn send_text_with_caret_back(text: &str, left: usize) {
    let mut events = Vec::new();
    push_text(&mut events, text);
    for _ in 0..left {
        push_vk(&mut events, VK_LEFT as u16, true);
    }
    send(&events);
}

/// Move the caret left/right by `count` characters.
pub fn send_caret_move(left: bool, count: usize) {
    if count == 0 {
        return;
    }
    let mut events = Vec::with_capacity(count * 2);
    let vk = if left { VK_LEFT } else { VK_RIGHT } as u16;
    for _ in 0..count {
        push_vk(&mut events, vk, true);
    }
    send(&events);
}

/// The host-owned preedit currently starts `old_caret` chars before the caret
/// and is `old_len` chars long. Move to its end, delete it, insert `text`, and
/// place the caret `caret_left` chars before the end of `text`.
pub fn replace_preedit(old_len: usize, old_caret: usize, text: &str, caret_left: usize) {
    let old_caret = old_caret.min(old_len);
    let mut events = Vec::new();
    let to_end = old_len - old_caret;
    for _ in 0..to_end {
        push_vk(&mut events, VK_RIGHT as u16, true);
    }
    for _ in 0..old_len {
        push_vk(&mut events, VK_BACK as u16, false);
    }
    push_text(&mut events, text);
    for _ in 0..caret_left {
        push_vk(&mut events, VK_LEFT as u16, true);
    }
    send(&events);
}
