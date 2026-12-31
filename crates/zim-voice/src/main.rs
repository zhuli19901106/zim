//! Push-to-talk voice input helper.
//!
//! Launched when the user holds Shift+Win (or toggles the toolbar microphone),
//! records while active, then stops, transcribes
//! and types the result into the currently focused application as soon as the
//! user lets go. The floating bar is display-only and never steals focus.

#![cfg(windows)]
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::cell::RefCell;
use std::collections::HashSet;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ResetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostQuitMessage, SetTimer, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use zim_core::config::{parse_hotkey, Config, HotkeySpec};
use zim_core::theme::Theme;
use zim_voice::{transcribe_wav, Recorder, VoiceStore, NO_SPEECH_MESSAGE};
use zim_win::{
    clear_voice_bar_tick_handler, create_voice_bar, hide_voice_bar, set_voice_bar_tick_handler,
    show_voice_bar, VoiceBarState,
};

const MAX_RECORDING_SECS: f32 = 120.0;
const MIN_RECORDING_SECS: f32 = 0.20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoldMode {
    /// Hold Shift+Win; release either key to finish.
    Keys,
    /// Toolbar/menu click: start immediately, stop on the second click.
    Toggle,
}

struct Ctx {
    config: Config,
    theme: Theme,
    store: VoiceStore,
    recorder: Option<Recorder>,
    job: Arc<Mutex<Option<Result<String, String>>>>,
    session_id: Option<String>,
    state: VoiceBarState,
    message: String,
    done_since: Option<Instant>,
    error_since: Option<Instant>,
    bar: isize,
    mode: HoldMode,
    hotkey: HotkeySpec,
    stop_event: HANDLE,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn hotkey_held(spec: &HotkeySpec) -> bool {
    spec.matches_down(key_down)
}

fn still_held(mode: HoldMode, hotkey: &HotkeySpec) -> bool {
    match mode {
        HoldMode::Keys => hotkey_held(hotkey),
        HoldMode::Toggle => true,
    }
}

fn input_event(vk: u16, scan: u16, flags: u32) -> INPUT {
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

fn inject_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let mut events = Vec::with_capacity(text.encode_utf16().count() * 2);
    for unit in text.encode_utf16() {
        events.push(input_event(0, unit, KEYEVENTF_UNICODE));
        events.push(input_event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

fn quit_now(ctx: &Ctx) {
    hide_voice_bar(ctx.bar);
    unsafe { PostQuitMessage(0) };
}

fn set_error(ctx: &mut Ctx, message: String) {
    ctx.state = VoiceBarState::Error;
    ctx.message = message;
    ctx.error_since = Some(Instant::now());
    ctx.done_since = None;
    let message = ctx.message.clone();
    show_voice_bar(ctx.bar, ctx.theme, VoiceBarState::Error, 0.0, 0.0, &message);
}

fn begin_transcription(ctx: &mut Ctx) {
    let Some(recorder) = ctx.recorder.take() else {
        return;
    };
    let recording = match recorder.stop() {
        Ok(recording) => recording,
        Err(error) => {
            if error.contains("没有采集到音频数据") {
                quit_now(ctx);
            } else {
                set_error(ctx, error);
            }
            return;
        }
    };
    // Ignore accidental taps so a quick brush of the shortcut does not flash
    // an error. A real hold keeps recording until release.
    if recording.duration_secs < MIN_RECORDING_SECS {
        quit_now(ctx);
        return;
    }
    let saved = ctx
        .store
        .add_recording(&recording.wav, recording.duration_secs);
    match saved {
        Ok(session) => {
            ctx.session_id = Some(session.id.clone());
            ctx.state = VoiceBarState::Transcribing;
            ctx.message.clear();
            ctx.done_since = None;
            ctx.error_since = None;
            show_voice_bar(
                ctx.bar,
                ctx.theme,
                VoiceBarState::Transcribing,
                0.0,
                0.0,
                "",
            );
            let config = ctx.config.clone();
            let slot = Arc::clone(&ctx.job);
            if let Ok(mut guard) = slot.lock() {
                *guard = None;
            }
            let wav = recording.wav;
            std::thread::spawn(move || {
                let result = transcribe_wav(&config, &wav);
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(result);
                }
            });
        }
        Err(error) => set_error(ctx, error),
    }
}

fn on_tick() {
    CTX.with(|cell| {
        let mut borrow = match cell.try_borrow_mut() {
            Ok(b) => b,
            Err(_) => return,
        };
        let Some(ctx) = borrow.as_mut() else {
            return;
        };

        if ctx.state == VoiceBarState::Recording {
            let elapsed = ctx
                .recorder
                .as_ref()
                .map(|r| r.elapsed_secs())
                .unwrap_or(0.0);
            let level = ctx.recorder.as_ref().map(|r| r.level()).unwrap_or(0.0);
            show_voice_bar(
                ctx.bar,
                ctx.theme,
                VoiceBarState::Recording,
                elapsed,
                level,
                "",
            );
            let released = match ctx.mode {
                HoldMode::Keys => !still_held(HoldMode::Keys, &ctx.hotkey),
                HoldMode::Toggle => {
                    !ctx.stop_event.is_null()
                        && unsafe { WaitForSingleObject(ctx.stop_event, 0) } == 0
                }
            };
            if elapsed >= MAX_RECORDING_SECS || released {
                begin_transcription(ctx);
            }
        }

        let result = ctx
            .job
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(result) = result {
            if let Some(session_id) = ctx.session_id.clone() {
                match result {
                    Ok(text) => {
                        if let Some(session) = ctx.store.session_mut(&session_id) {
                            session.transcript = text.clone();
                            session.status = "已完成".into();
                        }
                        let _ = ctx.store.save();
                        inject_text(&text);
                        quit_now(ctx);
                        return;
                    }
                    Err(error) => {
                        let no_speech = error == NO_SPEECH_MESSAGE;
                        if let Some(session) = ctx.store.session_mut(&session_id) {
                            session.status = if no_speech {
                                "未检测到语音".into()
                            } else {
                                "转写失败".into()
                            };
                        }
                        let _ = ctx.store.save();
                        if no_speech {
                            // Accidental tap or pure background noise: end quietly
                            // and never show a hallucinated transcript.
                            quit_now(ctx);
                            return;
                        }
                        set_error(ctx, error);
                    }
                }
            }
        }

        let timeout = match ctx.state {
            VoiceBarState::Done => Some(Duration::from_millis(100)),
            VoiceBarState::Error => Some(Duration::from_secs(3)),
            _ => None,
        };
        if let (Some(timeout), Some(since)) = (timeout, ctx.done_since.or(ctx.error_since)) {
            if since.elapsed() >= timeout {
                quit_now(ctx);
            }
        }
    });
}

static HOOK_LATCHED: AtomicBool = AtomicBool::new(false);
static PTT_KEYS: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
static PTT_CONFIG: OnceLock<Mutex<Option<(Instant, HotkeySpec)>>> = OnceLock::new();

fn default_hotkey() -> HotkeySpec {
    parse_hotkey("Shift+Win").expect("default hotkey parses")
}

fn current_ptt_hotkey() -> HotkeySpec {
    let guard = PTT_CONFIG.get_or_init(|| Mutex::new(None));
    let mut lock = guard.lock().unwrap_or_else(|error| error.into_inner());
    let stale = lock
        .as_ref()
        .map_or(true, |(at, _)| at.elapsed() >= Duration::from_millis(800));
    if stale {
        let config = Config::load().normalized();
        let spec = parse_hotkey(&config.hotkeys.voice_input).unwrap_or_else(default_hotkey);
        *lock = Some((Instant::now(), spec));
    }
    lock.as_ref().map(|(_, spec)| *spec).unwrap_or_else(default_hotkey)
}

fn spawn_hold_keys() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("--hold-keys").spawn();
    }
}

unsafe extern "system" fn ptt_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        if kb.flags & LLKHF_INJECTED == 0 {
            let vk = kb.vkCode;
            let is_down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let is_up = matches!(wparam as u32, WM_KEYUP | WM_SYSKEYUP);
            if is_down || is_up {
                let spec = current_ptt_hotkey();
                let held = {
                    let keys = PTT_KEYS.get_or_init(|| Mutex::new(HashSet::new()));
                    let mut keys = keys.lock().unwrap_or_else(|error| error.into_inner());
                    if is_down {
                        keys.insert(vk);
                    } else {
                        keys.remove(&vk);
                    }
                    spec.matches_down(|key| keys.contains(&(key as u32)))
                };
                if held {
                    if is_down && !HOOK_LATCHED.swap(true, Ordering::Relaxed) {
                        spawn_hold_keys();
                    }
                } else {
                    HOOK_LATCHED.store(false, Ordering::Relaxed);
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// Background push-to-talk hotkey monitor. One instance per desktop; it
/// watches Shift+Win globally so push-to-talk also works when TSF does not
/// deliver the Windows key to the text service.
fn run_ptt_daemon() {
    let mutex_name: Vec<u16> = "Local\\ZimVoicePttDaemon"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    // Sweep toolbars leaked by older TSF builds in long-lived host processes.
    // Only visible bars whose owning thread is not the foreground thread are
    // closed, so a legitimate toolbar and the hook host are never touched.
    std::thread::spawn(|| loop {
        zim_win::close_stale_status_bars();
        std::thread::sleep(Duration::from_millis(700));
    });
    unsafe {
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(ptt_keyboard_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        );
        if hook.is_null() {
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hook);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|arg| arg == "--cleanup-status-bars") {
        zim_win::close_stale_status_bars();
        return;
    }
    if args.iter().any(|arg| arg == "--ptt-daemon") {
        run_ptt_daemon();
        return;
    }
    let mode = if args.iter().any(|arg| arg == "--toggle") {
        HoldMode::Toggle
    } else {
        HoldMode::Keys
    };
    let config = Config::load().normalized();
    let hotkey = parse_hotkey(&config.hotkeys.voice_input).unwrap_or_else(default_hotkey);
    // Launch happens on key down; if the gesture is already over there is
    // nothing to record. Toggle mode starts immediately.
    if mode == HoldMode::Keys && !still_held(mode, &hotkey) {
        return;
    }

    // Auto-repeat or a second hotkey source can spawn more than one helper;
    // only the first one records.
    let mutex_text = if mode == HoldMode::Toggle {
        "Local\\ZimVoiceToggle"
    } else {
        "Local\\ZimVoiceHold"
    };
    let mutex_name: Vec<u16> = mutex_text
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    let stop_event = if mode == HoldMode::Toggle {
        let event_name: Vec<u16> = "Local\\ZimVoiceToggleStop"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, event_name.as_ptr()) };
        if !event.is_null() {
            unsafe {
                ResetEvent(event);
            }
        }
        event
    } else {
        std::ptr::null_mut()
    };

    let theme = config.theme.palette();
    let bar = match create_voice_bar() {
        Ok(handle) => handle,
        Err(_) => return,
    };
    let store = VoiceStore::load();
    let job: Arc<Mutex<Option<Result<String, String>>>> = Arc::new(Mutex::new(None));
    let (recorder, initial_error) = match Recorder::start() {
        Ok(recorder) => (Some(recorder), None),
        Err(error) => (None, Some(error)),
    };
    let state = if initial_error.is_some() {
        VoiceBarState::Error
    } else {
        VoiceBarState::Recording
    };
    let message = initial_error.clone().unwrap_or_default();
    let error_since = initial_error.as_ref().map(|_| Instant::now());
    CTX.with(|cell| {
        *cell.borrow_mut() = Some(Ctx {
            config,
            theme,
            store,
            recorder,
            job,
            session_id: None,
            state,
            message: message.clone(),
            done_since: None,
            error_since,
            bar,
            mode,
            hotkey,
            stop_event,
        });
    });
    set_voice_bar_tick_handler(on_tick);
    show_voice_bar(bar, theme, state, 0.0, 0.0, &message);
    unsafe {
        SetTimer(bar as _, 1, 50, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    clear_voice_bar_tick_handler();
    hide_voice_bar(bar);
}
