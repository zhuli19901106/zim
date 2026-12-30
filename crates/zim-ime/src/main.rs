//! Zim IME host: global low-level keyboard hook + candidate window.
//!
//! Usage:
//!   zim-ime              start the background IME (Shift toggles 中/英)
//!   zim-ime --selftest   print sample candidate queries without installing the hook
//!   zim-ime --help

#![cfg(windows)]

mod inject;
mod state;

use state::Runtime;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use zim_core::config::Config;
use zim_core::engine::PinyinEngine;

static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();

unsafe extern "system" fn keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        // Ignore our own injected keystrokes.
        if kb.flags & LLKHF_INJECTED == 0 {
            if let Some(lock) = RUNTIME.get() {
                if let Ok(mut runtime) = lock.lock() {
                    match wparam as u32 {
                        WM_KEYDOWN | WM_SYSKEYDOWN => {
                            if runtime.on_key_down(kb.vkCode) {
                                return 1;
                            }
                        }
                        WM_KEYUP | WM_SYSKEYUP => {
                            runtime.on_key_up(kb.vkCode);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

fn print_banner() {
    println!("Zim 输入法 · 轻量拼音");
    println!("  Shift        切换 中文 / English");
    println!("  Shift+Win    按住说话，松开识别");
    println!("  1-9 / 空格   选词；↑/↓ 翻候选；←/→ 移动拼音光标；Esc 取消；Enter 原文");
    println!("  Ctrl+C       退出");
}

fn run_selftest() {
    let engine = PinyinEngine::default();
    println!("dictionary entries: {}", zim_core::dict::dictionary().len());
    for input in ["women", "wj", "xi'an", "wom", "w", "nihao"] {
        let items: Vec<String> = engine
            .candidates(input, Some(9))
            .into_iter()
            .map(|c| format!("{}[{:?}]", c.text, c.quality))
            .collect();
        println!("{input:>8} -> {}", items.join(", "));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_banner();
        println!("  --selftest   运行内置候选自检");
        return;
    }
    if args.iter().any(|a| a == "--selftest") {
        run_selftest();
        return;
    }

    zim_core::dict::prewarm();
    let config = Config::load().normalized();
    let window = match zim_win::create() {
        Ok(hwnd) => hwnd,
        Err(error) => {
            eprintln!("无法创建候选窗：{error}");
            return;
        }
    };
    let status_window = zim_win::create_status_bar().unwrap_or(0);
    let symbol_window = zim_win::create_symbol_palette().unwrap_or(0);
    let keyboard_window = zim_win::create_soft_keyboard().unwrap_or(0);
    let runtime = Runtime::new(
        config,
        window,
        status_window,
        symbol_window,
        keyboard_window,
    );
    let _ = RUNTIME.set(Mutex::new(runtime));
    zim_win::set_status_bar_handler(|action| {
        if let Some(lock) = RUNTIME.get() {
            if let Ok(mut runtime) = lock.lock() {
                runtime.handle_status_action(action);
            }
        }
    });
    zim_win::set_symbol_handler(|symbol| {
        inject::send_text(symbol);
    });
    zim_win::set_soft_key_handler(|key| {
        if let Some(lock) = RUNTIME.get() {
            if let Ok(mut runtime) = lock.lock() {
                runtime.handle_soft_key(key);
            }
        }
    });
    zim_win::set_candidate_click_handler(|index| {
        if let Some(lock) = RUNTIME.get() {
            if let Ok(mut runtime) = lock.lock() {
                runtime.handle_candidate_click(index);
            }
        }
    });

    unsafe {
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        );
        if hook.is_null() {
            eprintln!("安装键盘钩子失败。");
            return;
        }
        let _ = zim_win::launch_voice_daemon();
        print_banner();

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        UnhookWindowsHookEx(hook);
    }
}
