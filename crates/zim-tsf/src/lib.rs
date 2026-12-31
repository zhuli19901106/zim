//! Zim TSF text service (in-proc COM DLL for Windows Text Services Framework).
//!
//! Register with `scripts/install-tsf.ps1`; the TIP CLSID/profile GUID below
//! are referenced by that script.

#![cfg(windows)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::rc::{Rc, Weak};
use windows::core::{implement, Error, GUID, HRESULT, Interface, Ref, Result};
use windows_core::BOOL;
use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId,
};
use windows::Win32::UI::TextServices::{
    ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
    ITfEditSession, ITfEditSession_Impl, ITfInputProcessorProfileMgr, ITfInsertAtSelection,
    ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfRange, ITfTextInputProcessor,
    ITfTextInputProcessor_Impl, ITfThreadMgr, GUID_TFCAT_TIP_KEYBOARD, INSERT_TEXT_AT_SELECTION_FLAGS,
    TF_AE_END, TF_AE_NONE, TF_ANCHOR_END, TF_ANCHOR_START, TF_DEFAULT_SELECTION, TF_ES_READWRITE,
    TF_ES_SYNC, TF_IAS_QUERYONLY, TF_INPUTPROCESSORPROFILE, TF_SELECTION, TF_SELECTIONSTYLE,
};
use zim_core::config::{parse_hotkey, Config, LanguageMode};
use zim_core::engine::{
    composition_caret_offset, format_composition, raw_commit_text, Candidate, EngineSettings,
    MatchQuality, PinyinEngine,
};
use zim_core::punctuation::{convert_symbol, to_full_width};
use zim_core::theme::ThemeName;
use zim_core::user_model::UserModel;
use zim_win::{
    close_old_status_bars_except, create_soft_keyboard, destroy_status_bar, destroy_window,
    hide_soft_keyboard, hide_status_bar, hide_window, is_window, launch_desktop_app,
    launch_voice_daemon, launch_voice_hold_keys, prepare_status_bar, send_virtual_key,
    set_candidate_click_handler, set_soft_key_handler, set_status_bar_handler,
    set_status_bar_visibility_check, set_symbol_handler, show_info_message, show_soft_keyboard,
    show_status_bar, show_symbol_palette, toggle_voice_toggle, update_soft_keyboard, update_window,
    update_window_at, CandidateView, SoftKey, StatusAction,
};

/// `{B5C3E2D1-7A4F-4E6B-9D2C-1F8A3B6C9D0E}`
pub const CLSID_ZIM_TEXT_SERVICE: GUID =
    GUID::from_u128(0xB5C3E2D1_7A4F_4E6B_9D2C_1F8A3B6C9D0E);
/// `{C4D5E6F7-8A9B-4C1D-A2E3-F4B5C6D7E8F9}`
pub const GUID_ZIM_PROFILE: GUID = GUID::from_u128(0xC4D5E6F7_8A9B_4C1D_A2E3_F4B5C6D7E8F9);
pub const ZIM_LANGID: u16 = 0x0804;

const VK_BACK: u32 = 0x08;
const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0D;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VK_0: u32 = 0x30;
const VK_9: u32 = 0x39;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_OEM_1: u32 = 0xBA;
const VK_OEM_PLUS: u32 = 0xBB;
const VK_OEM_COMMA: u32 = 0xBC;
const VK_OEM_MINUS: u32 = 0xBD;
const VK_OEM_PERIOD: u32 = 0xBE;
const VK_OEM_2: u32 = 0xBF;
const VK_OEM_3: u32 = 0xC0;
const VK_OEM_4: u32 = 0xDB;
const VK_OEM_5: u32 = 0xDC;
const VK_OEM_6: u32 = 0xDD;
const VK_OEM_7: u32 = 0xDE;

fn key_down(vk: u32) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// A panic must never unwind across a COM callback: TSF callbacks run inside
/// arbitrary host applications, and unwinding here aborts the whole app.
fn guard_bool(f: impl FnOnce() -> Result<BOOL>) -> Result<BOOL> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(_) => Ok(BOOL(0)),
    }
}

fn set_shift_down(state: &Rc<RefCell<State>>, vk: u32, down: bool) {
    if let Ok(mut st) = state.try_borrow_mut() {
        match vk {
            VK_LSHIFT => st.shift_left_down = down,
            VK_RSHIFT => st.shift_right_down = down,
            VK_SHIFT => {
                st.shift_left_down = down;
                st.shift_right_down = down;
            }
            _ => {}
        }
    }
}

fn hotkey_down(text: &str) -> bool {
    parse_hotkey(text).is_some_and(|spec| spec.matches_down(|vk| key_down(vk as u32)))
}

fn hotkey_involves(text: &str, vk: u32) -> bool {
    parse_hotkey(text).is_some_and(|spec| spec.involves_vk(vk as u16))
}

fn letter(vk: u32) -> Option<char> {
    if (0x41..=0x5A).contains(&vk) {
        Some((vk as u8 + 32) as char)
    } else {
        None
    }
}

fn prediction_index(vk: u32) -> Option<usize> {
    if (VK_0 + 1..=VK_9).contains(&vk) {
        Some((vk - VK_0 - 1) as usize)
    } else {
        None
    }
}

fn full_width_key_char(vk: u32, shift: bool) -> Option<char> {
    if let Some(ch) = letter(vk) {
        return Some(if shift { ch.to_ascii_uppercase() } else { ch });
    }
    if (0x30..=0x39).contains(&vk) {
        let index = (vk - 0x30) as usize;
        if shift {
            return ")!@#$%^&*(".chars().nth(index);
        }
        return Some((b'0' + index as u8) as char);
    }
    punctuation_char(vk, shift)
}

fn punctuation_char(vk: u32, shift: bool) -> Option<char> {
    match vk {
        VK_OEM_COMMA => Some(if shift { '<' } else { ',' }),
        VK_OEM_PERIOD => Some(if shift { '>' } else { '.' }),
        VK_OEM_2 => Some(if shift { '?' } else { '/' }),
        VK_OEM_1 => Some(if shift { ':' } else { ';' }),
        VK_OEM_4 => Some(if shift { '{' } else { '[' }),
        VK_OEM_6 => Some(if shift { '}' } else { ']' }),
        VK_OEM_7 => Some(if shift { '"' } else { '\'' }),
        VK_OEM_PLUS => Some(if shift { '+' } else { '=' }),
        VK_OEM_MINUS => Some(if shift { '_' } else { '-' }),
        VK_OEM_3 => Some(if shift { '~' } else { '`' }),
        VK_OEM_5 => Some(if shift { '|' } else { '\\' }),
        VK_9 if shift => Some('('),
        VK_0 if shift => Some(')'),
        _ => None,
    }
}

struct State {
    config: Config,
    engine: PinyinEngine,
    chinese: bool,
    composing: String,
    /// Caret position in `composing`, counted in chars (0..=len).
    cursor: usize,
    /// Partial long-input commits: (committed text, consumed pinyin letters).
    /// Backspace pops these to restore the previous composition state.
    partial_history: Vec<(String, String)>,
    candidates: Vec<Candidate>,
    selected: usize,
    page: usize,
    theme_mode: bool,
    /// Tab toggled person-name candidate batch for the current composition.
    name_mode: bool,
    composition: Option<ITfComposition>,
    window: isize,
    thread_mgr: Option<ITfThreadMgr>,
    keystroke_mgr: Option<ITfKeystrokeMgr>,
    client_id: u32,
    shift_used: bool,
    shift_left_down: bool,
    shift_right_down: bool,
    last_anchor: (i32, i32),
    anchor_known: bool,
    status_window: isize,
    symbol_window: isize,
    soft_keyboard_window: isize,
    config_stamp: Option<std::time::SystemTime>,
    last_context: Option<ITfContext>,
    voice_hold_latched: bool,
    voice_daemon_started: bool,
}

impl State {
    fn new() -> Self {
        // Hide the dictionary cold-start behind a background prewarm as soon
        // as the text service is instantiated.
        zim_core::dict::prewarm();
        let config = Config::load().normalized();
        let config_stamp = Config::modified_stamp();
        let settings = EngineSettings {
            page_size: config.candidate_page_size,
            use_user_model: config.use_user_model,
            fuzzy_pinyin: config.fuzzy_pinyin,
            typo_tolerance: config.typo_tolerance,
            ..EngineSettings::default()
        };
        let user = if config.use_user_model {
            UserModel::load(&Config::user_model_path())
        } else {
            UserModel::default()
        };
        let engine = PinyinEngine::new(settings).with_user_model(user);
        let chinese = config.language == LanguageMode::Chinese;
        Self {
            config,
            engine,
            chinese,
            composing: String::new(),
            cursor: 0,
            partial_history: Vec::new(),
            candidates: Vec::new(),
            selected: 0,
            page: 0,
            theme_mode: false,
            name_mode: false,
            composition: None,
            window: 0,
            thread_mgr: None,
            keystroke_mgr: None,
            client_id: 0,
            shift_used: false,
            shift_left_down: false,
            shift_right_down: false,
            last_anchor: (360, 360),
            anchor_known: false,
            status_window: 0,
            symbol_window: 0,
            soft_keyboard_window: 0,
            config_stamp,
            last_context: None,
            voice_hold_latched: false,
            voice_daemon_started: false,
        }
    }

    fn reload_config_if_changed(&mut self) -> bool {
        let stamp = Config::modified_stamp();
        if stamp.is_none() || stamp == self.config_stamp {
            return false;
        }
        let fresh = Config::load().normalized();
        self.config_stamp = stamp;
        self.engine.set_settings(EngineSettings {
            page_size: fresh.candidate_page_size,
            use_user_model: fresh.use_user_model,
            fuzzy_pinyin: fresh.fuzzy_pinyin,
            typo_tolerance: fresh.typo_tolerance,
            ..EngineSettings::default()
        });
        // Reload learned preferences too: clearing them from the settings app
        // saves the config (new stamp) and must drop this process's old copy.
        let user = if fresh.use_user_model {
            UserModel::load(&Config::user_model_path())
        } else {
            UserModel::default()
        };
        *self.engine.user_model_mut() = user;
        if fresh.language != self.config.language {
            self.chinese = fresh.language == LanguageMode::Chinese;
            self.candidates.clear();
            self.selected = 0;
            self.theme_mode = false;
            self.partial_history.clear();
        }
        let changed = fresh != self.config;
        self.config = fresh;
        changed
    }

    fn page_size(&self) -> usize {
        self.config.candidate_page_size.max(3)
    }

    fn refresh_candidates(&mut self) {
        self.theme_mode = false;
        self.page = 0;
        if self.composing.is_empty() {
            self.name_mode = false;
            self.candidates.clear();
            self.selected = 0;
        } else if self.composing == "i" {
            // Sogou-style special `i` mode: raw literal first (Space commits
            // `i`), followed by the four theme choices.
            self.name_mode = false;
            self.theme_mode = true;
            let mut items = self.engine.candidates(&self.composing, Some(1));
            for name in ThemeName::ALL {
                items.push(Candidate {
                    text: name.label().to_owned(),
                    pinyin: String::new(),
                    weight: 0,
                    log_prior: 0,
                    quality: MatchQuality::Raw,
                    score: 0,
                    learned: false,
                    remaining: None,
                });
            }
            self.candidates = items;
            self.selected = 0;
        } else if self.name_mode {
            let names = self
                .engine
                .person_name_candidates(&self.composing, 180);
            if names.is_empty() {
                // No name-like parse (e.g. a single syllable): fall back to the
                // normal candidate pool and clear the mode label.
                self.name_mode = false;
                self.candidates = self.engine.candidate_pool(&self.composing, self.page_size());
            } else {
                self.candidates = names;
            }
            self.selected = 0;
        } else {
            self.candidates = self.engine.candidate_pool(&self.composing, self.page_size());
            self.selected = 0;
        }
    }

    fn save_user_model(&self) {
        if self.config.use_user_model {
            let path = Config::user_model_path();
            if !self.engine.user_model().save_async(&path) {
                let _ = self.engine.user_model().save(&path);
            }
        }
    }

    fn finish_commit(&mut self, input: &str, text: &str, rank: usize, from: Option<&str>) {
        let chain = self.partial_history.clone();
        // Learn the leaf text plus every local sub-chain association
        // (prefixes, suffixes and the complete phrase).
        self.engine.finish_chain(&chain, input, text, rank, from);
        self.save_user_model();
        self.composing.clear();
        self.cursor = 0;
        self.partial_history.clear();
        self.candidates.clear();
        self.selected = 0;
        self.page = 0;
        self.theme_mode = false;
        self.name_mode = false;
    }

    fn clear_pending(&mut self) {
        self.composing.clear();
        self.cursor = 0;
        self.partial_history.clear();
        self.candidates.clear();
        self.selected = 0;
        self.page = 0;
        self.theme_mode = false;
        self.name_mode = false;
    }

    fn cursor_byte(&self) -> usize {
        self.composing
            .char_indices()
            .nth(self.cursor)
            .map(|(byte, _)| byte)
            .unwrap_or(self.composing.len())
    }

    fn insert_at_cursor(&mut self, ch: char) {
        let byte = self.cursor_byte();
        self.composing.insert(byte, ch);
        self.cursor += 1;
    }

    fn backspace_at_cursor(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        let byte = self.cursor_byte();
        self.composing.remove(byte);
        true
    }

    fn move_cursor(&mut self, left: bool) -> bool {
        let len = self.composing.chars().count();
        if len == 0 {
            return false;
        }
        // Wrap around: Right at the rightmost position returns to the start;
        // Left at the leftmost position wraps to the end.
        let next = if left {
            if self.cursor == 0 {
                len
            } else {
                self.cursor - 1
            }
        } else if self.cursor >= len {
            0
        } else {
            self.cursor + 1
        };
        let changed = next != self.cursor;
        self.cursor = next;
        changed
    }

}

fn visible_absolute_index(state: &State, relative: usize) -> Option<usize> {
    let index = state.page * state.page_size() + relative;
    (index < state.candidates.len()).then_some(index)
}

fn show_window_for_state(state: &Rc<RefCell<State>>) {
    let (
        window,
        composing,
        candidates,
        selected,
        label,
        theme,
        anchor,
        anchor_known,
        preedit,
        preedit_caret,
    ) = {
        let st = match state.try_borrow() {
            Ok(st) => st,
            Err(_) => return,
        };
        let page_size = st.page_size();
        let start = st.page.saturating_mul(page_size);
        let end = (start + page_size).min(st.candidates.len());
        let items = if start < end {
            st.candidates[start..end]
                .iter()
                .map(|c| c.text.clone())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let pages = st.candidates.len().div_ceil(page_size);
        let label = if st.theme_mode {
            Some("主题".to_string())
        } else if st.name_mode {
            if pages > 1 {
                Some(format!("人名 {}/{}", st.page + 1, pages))
            } else {
                Some("人名".to_string())
            }
        } else if pages > 1 {
            Some(format!("{}/{}", st.page + 1, pages))
        } else {
            None
        };
        let composing = !st.composing.is_empty();
        let (preedit, preedit_caret) = if composing {
            let display = format_composition(&st.composing);
            let caret = composition_caret_offset(&st.composing, st.cursor, &display);
            (Some(display), caret)
        } else {
            (None, 0)
        };
        (
            st.window,
            composing,
            items,
            st.selected,
            label,
            st.config.theme.palette(),
            st.last_anchor,
            st.anchor_known,
            preedit,
            preedit_caret,
        )
    };
    if window == 0 {
        return;
    }
    if composing && !candidates.is_empty() {
        let view = CandidateView {
            items: &candidates,
            selected: selected.min(candidates.len().saturating_sub(1)),
            label: label.as_deref(),
            theme,
            preedit: preedit.as_deref(),
            preedit_caret,
        };
        if anchor_known {
            update_window_at(window, &view, anchor.0, anchor.1);
        } else {
            update_window(window, &view);
        }
    } else {
        hide_window(window);
    }
}

fn hide_for_state(state: &Rc<RefCell<State>>) {
    let window = state.borrow().window;
    hide_window(window);
}

fn anchor_from_range(context: &ITfContext, ec: u32, range: &ITfRange) -> Option<(i32, i32)> {
    let view = unsafe { context.GetActiveView().ok()? };
    let mut rect = RECT::default();
    let mut clipped = BOOL(0);
    unsafe { view.GetTextExt(ec, range, &mut rect, &mut clipped).ok()? };
    if rect.left == 0 && rect.top == 0 && rect.right == 0 && rect.bottom == 0 {
        return None;
    }
    Some((rect.left, rect.bottom + 10))
}

fn insertion_anchor(context: &ITfContext, ec: u32) -> Option<(i32, i32)> {
    if let Ok(range) = query_insertion_range(context, ec) {
        if let Some(anchor) = anchor_from_range(context, ec, &range) {
            return Some(anchor);
        }
    }
    let mut selection = [TF_SELECTION::default()];
    let mut fetched = 0u32;
    unsafe {
        context
            .GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)
            .ok()?;
    }
    if fetched == 0 {
        return None;
    }
    let range = unsafe { ManuallyDrop::take(&mut selection[0].range) }?;
    let anchor = anchor_from_range(context, ec, &range);
    drop(range);
    anchor
}

fn place_caret_at_range_end(context: &ITfContext, ec: u32, range: &ITfRange) {
    unsafe {
        if let Ok(caret) = range.Clone() {
            // Collapse the original range at its end. Collapsing at the start
            // first (as the offset helper does) would leave a zero-length
            // caret at the beginning of the committed text.
            if caret.Collapse(ec, TF_ANCHOR_END).is_ok() {
                set_caret_selection(context, ec, caret);
            }
        }
    }
}

fn set_caret_selection(context: &ITfContext, ec: u32, caret: ITfRange) {
    unsafe {
        let mut selection = [TF_SELECTION {
            range: ManuallyDrop::new(Some(caret)),
            style: TF_SELECTIONSTYLE {
                ase: TF_AE_END,
                fInterimChar: BOOL(0),
            },
        }];
        let _ = context.SetSelection(ec, &selection);
        let _ = ManuallyDrop::take(&mut selection[0].range);
    }
}

/// Ask the host for the insertion range at the current selection without
/// changing the document. Using `TF_IAS_QUERYONLY` (as Microsoft's TSF
/// samples do) gives a range with the host's own insertion gravity, which
/// keeps the caret moving correctly in packaged Notepad/RichEdit hosts.
fn query_insertion_range(context: &ITfContext, ec: u32) -> Result<ITfRange> {
    let insert: ITfInsertAtSelection = context.cast()?;
    // Pass a real NUL pointer even for the zero-length query: windows-rs maps
    // an empty slice to a dangling pointer that some COM hosts reject.
    let empty = [0u16; 1];
    let range =
        unsafe { insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &empty[..0])? };
    unsafe {
        let _ = range.Collapse(ec, TF_ANCHOR_END);
    }
    Ok(range)
}

#[derive(Clone)]
enum EditAction {
    /// Refresh the caret anchor and show our own candidate window (which also
    /// contains the composing line). The host document is never touched.
    UpdateComposition,
    Commit { text: Option<String> },
    Cancel,
    /// Undo the last partial long-input commit as one unit: remove the
    /// committed text before the caret and restore the pinyin composition.
    UndoPartial { committed_utf16: usize },
    InsertText { text: String, caret_back: usize },
}

#[implement(ITfEditSession)]
struct EditSession {
    state: Rc<RefCell<State>>,
    context: ITfContext,
    action: EditAction,
}

impl ITfEditSession_Impl for EditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        self.run_edit(ec)
    }
}

impl EditSession {
    fn run_edit(&self, ec: u32) -> Result<()> {
        match &self.action {
            EditAction::UpdateComposition => {
                if self.state.borrow().composing.is_empty() {
                    hide_for_state(&self.state);
                    return Ok(());
                }
                // The composing line lives in our own candidate window. The
                // host document is never modified until commit; only read its
                // current caret position so the popup follows it.
                let anchor = insertion_anchor(&self.context, ec);
                {
                    let mut st = self.state.borrow_mut();
                    if let Some(anchor) = anchor {
                        st.last_anchor = anchor;
                        st.anchor_known = true;
                    } else {
                        st.anchor_known = false;
                    }
                }
                show_window_for_state(&self.state);
            }
            EditAction::Commit { text } => {
                let composition = self.state.borrow_mut().composition.take();
                if let Some(composition) = composition {
                    let range = unsafe { composition.GetRange()? };
                    if let Some(text) = text {
                        let wide: Vec<u16> = text.encode_utf16().collect();
                        unsafe { range.SetText(ec, 0, &wide)? };
                    }
                    place_caret_at_range_end(&self.context, ec, &range);
                    unsafe { let _ = composition.EndComposition(ec); }
                    place_caret_at_range_end(&self.context, ec, &range);
                } else if let Some(text) = text {
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    let insert: ITfInsertAtSelection = self.context.cast()?;
                    if let Ok(inserted) = unsafe {
                        insert.InsertTextAtSelection(
                            ec,
                            INSERT_TEXT_AT_SELECTION_FLAGS(0),
                            &wide,
                        )
                    } {
                        place_caret_at_range_end(&self.context, ec, &inserted);
                    }
                }
                show_window_for_state(&self.state);
            }
            EditAction::Cancel => {
                let composition = self.state.borrow_mut().composition.take();
                if let Some(composition) = composition {
                    if let Ok(range) = unsafe { composition.GetRange() } {
                        let empty = [0u16; 1];
                        unsafe { let _ = range.SetText(ec, 0, &empty[..0]); }
                    }
                    unsafe { let _ = composition.EndComposition(ec); }
                }
                hide_for_state(&self.state);
            }
            EditAction::UndoPartial { committed_utf16 } => {
                let composition = self.state.borrow_mut().composition.take();
                if let Some(composition) = composition {
                    if let Ok(range) = unsafe { composition.GetRange() } {
                        let empty = [0u16; 1];
                        unsafe { let _ = range.SetText(ec, 0, &empty[..0]); }
                    }
                    unsafe { let _ = composition.EndComposition(ec); }
                }
                // Delete the whole previously committed segment (one selection,
                // which may contain several characters) as a unit.
                if *committed_utf16 > 0 {
                    if let Ok(range) = query_insertion_range(&self.context, ec) {
                        let _ = unsafe {
                            range.ShiftStart(
                                ec,
                                -(*committed_utf16 as i32),
                                std::ptr::null_mut(),
                                std::ptr::null(),
                            )
                        };
                        let empty = [0u16; 1];
                        let _ = unsafe { range.SetText(ec, 0, &empty[..0]) };
                        place_caret_at_range_end(&self.context, ec, &range);
                    }
                }
                let anchor = insertion_anchor(&self.context, ec);
                {
                    let mut st = self.state.borrow_mut();
                    if let Some(anchor) = anchor {
                        st.last_anchor = anchor;
                        st.anchor_known = true;
                    } else {
                        st.anchor_known = false;
                    }
                }
                show_window_for_state(&self.state);
            }
            EditAction::InsertText { text, caret_back } => {
                let wide: Vec<u16> = text.encode_utf16().collect();
                let insert: ITfInsertAtSelection = self.context.cast()?;
                let inserted =
                    unsafe { insert.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), &wide) };
                if let Ok(range) = inserted {
                    if *caret_back > 0 {
                        unsafe {
                            let _ = range.Collapse(ec, TF_ANCHOR_START);
                            let _ = range.ShiftEnd(
                                ec,
                                *caret_back as i32,
                                std::ptr::null_mut(),
                                std::ptr::null(),
                            );
                            let _ = range.Collapse(ec, TF_ANCHOR_END);
                            let mut selection = [TF_SELECTION {
                                range: ManuallyDrop::new(Some(range)),
                                style: TF_SELECTIONSTYLE {
                                    ase: TF_AE_NONE,
                                    fInterimChar: BOOL(0),
                                },
                            }];
                            let _ = self.context.SetSelection(ec, &selection);
                            let _ = ManuallyDrop::take(&mut selection[0].range);
                        }
                    } else {
                        place_caret_at_range_end(&self.context, ec, &range);
                    }
                }
                hide_for_state(&self.state);
            }
        }
        Ok(())
    }
}

fn execute_edit(state: &Rc<RefCell<State>>, context: &ITfContext, action: EditAction) {
    let tid = state.borrow().client_id;
    let session: ITfEditSession = EditSession {
        state: Rc::clone(state),
        context: context.clone(),
        action,
    }
    .into();
    // Ask for an immediate synchronous edit session so space-selection turns
    // into Chinese before OnKeyDown returns. Some hosts reject synchronous
    // locks with TF_E_SYNCHRONOUS; in that case fall back to the asynchronous
    // path instead of blocking. Candidate-window painting no longer holds the
    // RENDER lock across UpdateWindow, so synchronous painting cannot deadlock.
    let request = unsafe {
        context.RequestEditSession(tid, &session, TF_ES_SYNC | TF_ES_READWRITE)
    };
    let accepted_sync = matches!(&request, Ok(hr) if hr.is_ok());
    if !accepted_sync {
        let _ = unsafe { context.RequestEditSession(tid, &session, TF_ES_READWRITE) };
    }
}

#[implement(ITfCompositionSink)]
struct CompositionSink {
    state: Weak<RefCell<State>>,
}

impl ITfCompositionSink_Impl for CompositionSink_Impl {
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        _pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        if let Some(state) = self.state.upgrade() {
            let external = {
                let mut st = state.borrow_mut();
                if st.composition.is_none() {
                    // We already took the composition in Commit/Cancel/Undo:
                    // this notification is from our own EndComposition and
                    // must not wipe the follow-up composition state.
                    false
                } else {
                    st.composition = None;
                    st.clear_pending();
                    true
                }
            };
            if external {
                hide_for_state(&state);
            }
        }
        Ok(())
    }
}

fn commit_candidate(state: &Rc<RefCell<State>>, context: &ITfContext, index: usize) {
    let (text, partial) = {
        let mut st = state.borrow_mut();
        let Some(candidate) = st.candidates.get(index).cloned() else {
            return;
        };
        let remaining = candidate
            .remaining
            .clone()
            .filter(|rest| !rest.is_empty());
        let input = if remaining.is_some() && !candidate.pinyin.is_empty() {
            candidate.pinyin.clone()
        } else {
            st.composing.clone()
        };
        let from = if index > 0 {
            st.candidates.first().map(|c| c.text.clone())
        } else {
            None
        };
        let prev_letters: String = st.composing.chars().filter(|ch| *ch != '\'').collect();
        let theme_mode = st.theme_mode;
        if let Some(rest) = remaining {
            // Pinyin letters consumed by this selection, used to restore the
            // composition when Backspace undoes the committed segment.
            let consumed = if prev_letters.len() >= rest.len()
                && prev_letters.ends_with(rest.as_str())
            {
                prev_letters[..prev_letters.len() - rest.len()].to_string()
            } else {
                candidate.pinyin.chars().filter(|ch| *ch != '\'').collect()
            };
            st.engine
                .commit_with_context(&input, &candidate.text, index, from.as_deref());
            st.save_user_model();
            st.candidates.clear();
            st.selected = 0;
            st.page = 0;
            st.theme_mode = false;
            st.partial_history
                .push((candidate.text.clone(), consumed));
            let prefix_chain = st.partial_history.clone();
            st.engine
                .learn_partial_prefix(&prefix_chain, index, from.as_deref());
            st.save_user_model();
            st.composing = rest;
            st.cursor = st.composing.chars().count();
            st.refresh_candidates();
            (candidate.text, true)
        } else {
            let _ = (prev_letters, theme_mode);
            // Finishing the input clears the composition, candidates and undo
            // history; Backspace afterwards belongs to the host document.
            st.finish_commit(&input, &candidate.text, index, from.as_deref());
            (candidate.text, false)
        }
    };
    execute_edit(
        state,
        context,
        EditAction::Commit { text: Some(text) },
    );
    if partial {
        execute_edit(state, context, EditAction::UpdateComposition);
    }
}

fn commit_raw(state: &Rc<RefCell<State>>, context: &ITfContext) {
    // Commit the typed letters without the display-only apostrophe separators.
    let raw = raw_commit_text(&state.borrow().composing);
    {
        let mut st = state.borrow_mut();
        st.clear_pending();
        st.engine.clear_context();
    }
    let action = if raw.is_empty() {
        EditAction::Commit { text: None }
    } else {
        EditAction::Commit { text: Some(raw) }
    };
    execute_edit(state, context, action);
}

fn apply_theme(state: &Rc<RefCell<State>>, theme: ThemeName) {
    {
        let mut st = state.borrow_mut();
        st.config.theme = theme;
        let _ = st.config.save();
    }
    refresh_status_bar(state);
}

fn choose_theme_mode_candidate(
    state: &Rc<RefCell<State>>,
    context: &ITfContext,
    index: usize,
) {
    let len = state.borrow().candidates.len();
    if index == 0 || index >= len {
        commit_candidate(state, context, 0);
        return;
    }
    let Some(theme) = ThemeName::ALL.get(index - 1).copied() else {
        commit_candidate(state, context, 0);
        return;
    };
    apply_theme(state, theme);
    cancel_composition(state, context);
}

fn cancel_composition(state: &Rc<RefCell<State>>, context: &ITfContext) {
    {
        let mut st = state.borrow_mut();
        st.clear_pending();
    }
    execute_edit(state, context, EditAction::Cancel);
}

fn current_context(state: &Rc<RefCell<State>>) -> Option<ITfContext> {
    let st = state.borrow();
    st.thread_mgr.clone().and_then(|thread_mgr| unsafe {
        thread_mgr
            .GetFocus()
            .ok()
            .and_then(|doc| doc.GetTop().ok())
    })
}

fn active_context(state: &Rc<RefCell<State>>) -> Option<ITfContext> {
    current_context(state).or_else(|| state.borrow().last_context.clone())
}

fn insert_symbol(state: &Rc<RefCell<State>>, symbol: &str) {
    let context = active_context(state);
    if let Some(context) = context {
        execute_edit(
            state,
            &context,
            EditAction::InsertText {
                text: symbol.to_owned(),
                caret_back: 0,
            },
        );
    }
}

fn handle_candidate_click(state: &Rc<RefCell<State>>, index: usize) {
    let Some(context) = active_context(state) else {
        return;
    };
    let theme_mode = state.borrow().theme_mode;
    if theme_mode {
        choose_theme_mode_candidate(state, &context, index);
    } else {
        let absolute = {
            let st = state.borrow();
            visible_absolute_index(&st, index)
        };
        if let Some(absolute) = absolute {
            commit_candidate(state, &context, absolute);
        }
    }
}

/// True only when the foreground window belongs to this exact TSF client
/// thread. A process can host several UI threads (Explorer is the extreme
/// case); checking only the process id lets every thread's toolbar stay
/// visible at once.
fn foreground_matches_thread(client_id: u32, status_window: isize) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return false;
    }
    let mut fg_pid = 0u32;
    let fg_tid = unsafe { GetWindowThreadProcessId(fg, Some(&mut fg_pid)) };
    // Prefer the status window's own owning thread: it is exactly the thread
    // whose message loop drives the toolbar timer, independent of how the host
    // populates the TSF client id.
    if status_window != 0 {
        let mut own_pid = 0u32;
        let own_tid = unsafe {
            GetWindowThreadProcessId(HWND(status_window as *mut c_void), Some(&mut own_pid))
        };
        if own_pid != 0 {
            return fg_pid == own_pid && fg_tid == own_tid;
        }
    }
    client_id != 0 && fg_pid == std::process::id() && fg_tid == client_id
}

fn zim_profile_active(state: &Rc<RefCell<State>>) -> bool {
    let (thread_mgr, client_id, status_window) = match state.try_borrow() {
        Ok(st) => (st.thread_mgr.clone(), st.client_id, st.status_window),
        Err(_) => return false,
    };
    if !foreground_matches_thread(client_id, status_window) {
        return false;
    }
    let Some(thread_mgr) = thread_mgr else {
        return false;
    };
    let Ok(profile_mgr) = thread_mgr.cast::<ITfInputProcessorProfileMgr>() else {
        return true;
    };
    let mut profile = TF_INPUTPROCESSORPROFILE::default();
    match unsafe { profile_mgr.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut profile) } {
        Ok(()) => profile.clsid == CLSID_ZIM_TEXT_SERVICE,
        Err(_) => true,
    }
}

/// Recreate the toolbar if an older activation in this process closed it or
/// it was destroyed. Creating a fresh one also closes stale toolbars left by
/// older DLL builds loaded in the same host process after an upgrade.
fn ensure_status_window(state: &Rc<RefCell<State>>) -> isize {
    let existing = state.borrow().status_window;
    if existing != 0 && is_window(existing) {
        return existing;
    }
    let fresh = zim_win::create_status_bar().unwrap_or(0);
    if fresh != 0 {
        close_old_status_bars_except(fresh);
        let mut st = state.borrow_mut();
        st.status_window = fresh;
    }
    fresh
}

fn refresh_status_bar(state: &Rc<RefCell<State>>) {
    let status_window = ensure_status_window(state);
    let (keyboard_window, theme, chinese, full_width) = {
        let st = state.borrow();
        (
            st.soft_keyboard_window,
            st.config.theme.palette(),
            st.chinese,
            st.config.full_width,
        )
    };
    update_soft_keyboard(keyboard_window, theme, chinese);
    if status_window == 0 {
        return;
    }
    // Always arm the timer and cache the latest theme/mode. If the foreground
    // window is momentarily the IME switcher overlay during Activate, the
    // window stays hidden but the timer can show it as soon as focus settles.
    prepare_status_bar(status_window, theme, chinese, full_width);
    if !zim_profile_active(state) {
        hide_status_bar(status_window);
        return;
    }
    show_status_bar(status_window, theme, chinese, full_width);
}

fn maybe_reload_config(state: &Rc<RefCell<State>>) {
    let changed = {
        let mut st = state.borrow_mut();
        st.reload_config_if_changed()
    };
    if changed {
        refresh_status_bar(state);
    }
}

fn handle_status_action(state: &Rc<RefCell<State>>, action: StatusAction) {
    match action {
        StatusAction::ToggleLanguage => {
            {
                let mut st = state.borrow_mut();
                st.partial_history.clear();
                st.chinese = !st.chinese;
                st.config.language = if st.chinese {
                    LanguageMode::Chinese
                } else {
                    LanguageMode::English
                };
                let _ = st.config.save();
            }
            zim_win::notify_config_changed();
            refresh_status_bar(state);
        }
        StatusAction::ToggleFullWidth => {
            {
                let mut st = state.borrow_mut();
                st.config.full_width = !st.config.full_width;
                let _ = st.config.save();
            }
            refresh_status_bar(state);
        }
        StatusAction::SetTheme(name) => {
            {
                let mut st = state.borrow_mut();
                st.config.theme = name;
                let _ = st.config.save();
            }
            refresh_status_bar(state);
        }
        StatusAction::CycleTheme => {
            {
                let mut st = state.borrow_mut();
                let next = st.config.theme.next();
                st.config.theme = next;
                let _ = st.config.save();
            }
            refresh_status_bar(state);
        }
        StatusAction::OpenSymbols => {
            // Remember the text context before the palette takes the click;
            // the palette is no-activate, but some hosts still drop focus.
            if let Some(context) = current_context(state) {
                if let Ok(mut st) = state.try_borrow_mut() {
                    st.last_context = Some(context);
                }
            }
            let (symbol_window, theme) = {
                let st = state.borrow();
                (st.symbol_window, st.config.theme.palette())
            };
            show_symbol_palette(symbol_window, theme);
        }
        StatusAction::OpenSettings => {
            if !launch_desktop_app(false, false) {
                show_info_message("Zim 输入法", "未找到 Zim 设置程序，请重新运行安装脚本。");
            }
        }
        StatusAction::OpenVoice => {
            if !toggle_voice_toggle() {
                show_info_message("Zim 输入法", "未找到语音输入程序，请重新运行安装脚本。");
            }
        }
        StatusAction::OpenVoiceDesk => {
            if !launch_desktop_app(true, false) {
                show_info_message("Zim 输入法", "未找到语音转写程序，请重新运行安装脚本。");
            }
        }
        StatusAction::OpenSoftKeyboard => {
            if let Some(context) = current_context(state) {
                if let Ok(mut st) = state.try_borrow_mut() {
                    st.last_context = Some(context);
                }
            }
            let (keyboard_window, theme, chinese) = {
                let st = state.borrow();
                (
                    st.soft_keyboard_window,
                    st.config.theme.palette(),
                    st.chinese,
                )
            };
            show_soft_keyboard(keyboard_window, theme, chinese);
        }
        StatusAction::ShowAbout => {
            let _ = launch_desktop_app(false, true);
        }
        StatusAction::ReloadConfig => {
            let changed = {
                let mut st = state.borrow_mut();
                st.reload_config_if_changed()
            };
            if changed {
                refresh_status_bar(state);
            }
        }
    }
}

fn install_ui_handlers(state: &Rc<RefCell<State>>) {
    let weak = Rc::downgrade(state);
    set_status_bar_visibility_check(move || {
        weak.upgrade().map_or(false, |state| zim_profile_active(&state))
    });
    let weak = Rc::downgrade(state);
    set_status_bar_handler(move |action| {
        if let Some(state) = weak.upgrade() {
            handle_status_action(&state, action);
        }
    });
    let weak = Rc::downgrade(state);
    set_symbol_handler(move |symbol| {
        if let Some(state) = weak.upgrade() {
            insert_symbol(&state, symbol);
        }
    });
    let weak = Rc::downgrade(state);
    set_candidate_click_handler(move |index| {
        if let Some(state) = weak.upgrade() {
            handle_candidate_click(&state, index);
        }
    });
    let weak = Rc::downgrade(state);
    set_soft_key_handler(move |key| {
        if let Some(state) = weak.upgrade() {
            handle_soft_key(&state, key);
        }
    });
}

fn should_eat(state: &Rc<RefCell<State>>, vk: u32) -> bool {
    let st = match state.try_borrow() {
        Ok(st) => st,
        Err(_) => return false,
    };
    let shift = key_down(VK_SHIFT);
    if !st.chinese {
        return st.config.full_width && full_width_key_char(vk, shift).is_some();
    }
    if !st.composing.is_empty() {
        if letter(vk).is_some() {
            return !shift;
        }
        match vk {
            VK_BACK | VK_TAB | VK_SPACE | VK_RETURN | VK_ESCAPE | VK_UP | VK_DOWN | VK_LEFT
            | VK_RIGHT => return true,
            VK_OEM_7 if !shift => return true,
            VK_OEM_MINUS | VK_OEM_PLUS if !shift => return true,
            _ => {}
        }
        if let Some(index) = prediction_index(vk) {
            return index < st.candidates.len();
        }
        false
    } else {
        if letter(vk).is_some() {
            return !shift;
        }
        if let Some(ch) = punctuation_char(vk, shift) {
            if convert_symbol(ch, true, st.config.symbol_auto_pair).is_some() {
                return true;
            }
        }
        if st.config.full_width && full_width_key_char(vk, shift).is_some() {
            return true;
        }
        false
    }
}

fn handle_key_down(state: &Rc<RefCell<State>>, context: &ITfContext, vk: u32) -> bool {
    handle_key_down_with_shift(state, context, vk, key_down(VK_SHIFT))
}

fn handle_key_down_with_shift(
    state: &Rc<RefCell<State>>,
    context: &ITfContext,
    vk: u32,
    shift: bool,
) -> bool {
    maybe_reload_config(state);

    let chinese = state.borrow().chinese;
    if !chinese {
        if state.borrow().composing.is_empty() {
            state.borrow_mut().partial_history.clear();
        }
        let full_width = state.borrow().config.full_width;
        if full_width {
            if let Some(ch) = full_width_key_char(vk, shift) {
                if let Some(full) = to_full_width(ch) {
                    execute_edit(
                        state,
                        context,
                        EditAction::InsertText {
                            text: full.to_string(),
                            caret_back: 0,
                        },
                    );
                    return true;
                }
            }
        }
        return false;
    }

    let composing_now = !state.borrow().composing.is_empty();
    if !composing_now {
        // A completed input has no composition/candidates/undo history left.
        // Backspace now passes through to the host document as normal editing.
        if vk == VK_BACK {
            return false;
        }
        state.borrow_mut().partial_history.clear();
    }
    if composing_now {
        if let Some(ch) = letter(vk) {
            if shift {
                return false;
            }
            {
                let mut st = state.borrow_mut();
                st.insert_at_cursor(ch);
                st.refresh_candidates();
            }
            execute_edit(state, context, EditAction::UpdateComposition);
            return true;
        }
        match vk {
            VK_TAB => {
                {
                    let mut st = state.borrow_mut();
                    if !st.theme_mode {
                        // One-key switch between normal candidates and the
                        // person-name candidate batch.
                        st.name_mode = !st.name_mode;
                        st.refresh_candidates();
                    }
                }
                show_window_for_state(state);
                return true;
            }
            VK_OEM_7 if !shift => {
                {
                    let mut st = state.borrow_mut();
                    st.insert_at_cursor('\'');
                    st.refresh_candidates();
                }
                execute_edit(state, context, EditAction::UpdateComposition);
                return true;
            }
            VK_BACK => {
                let undo = {
                    let mut st = state.borrow_mut();
                    let at_end = st.cursor >= st.composing.chars().count();
                    if at_end {
                        if let Some((committed, pinyin)) = st.partial_history.pop() {
                            st.composing = format!("{pinyin}{}", st.composing);
                            st.cursor = st.composing.chars().count();
                            st.refresh_candidates();
                            Some(committed)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(committed) = undo {
                    execute_edit(
                        state,
                        context,
                        EditAction::UndoPartial {
                            committed_utf16: committed.encode_utf16().count(),
                        },
                    );
                    return true;
                }
                // No selected segment left to undo: delete the letter before
                // the caret (not necessarily the last letter of the input).
                let removed = {
                    let mut st = state.borrow_mut();
                    st.backspace_at_cursor()
                };
                if !removed {
                    return true;
                }
                let empty = {
                    let mut st = state.borrow_mut();
                    if st.composing.is_empty() {
                        st.candidates.clear();
                        st.selected = 0;
                        true
                    } else {
                        st.refresh_candidates();
                        false
                    }
                };
                if empty {
                    cancel_composition(state, context);
                } else {
                    execute_edit(state, context, EditAction::UpdateComposition);
                }
                return true;
            }
            VK_OEM_MINUS | VK_OEM_PLUS if !shift => {
                let mut st = state.borrow_mut();
                let page_size = st.page_size();
                let pages = st.candidates.len().div_ceil(page_size);
                if vk == VK_OEM_MINUS {
                    if st.page > 0 {
                        st.page -= 1;
                        st.selected = 0;
                    }
                } else if st.page + 1 < pages {
                    st.page += 1;
                    st.selected = 0;
                }
                drop(st);
                show_window_for_state(state);
                return true;
            }
            VK_SPACE => {
                let (len, selected, theme_mode) = {
                    let st = state.borrow();
                    (st.candidates.len(), st.selected, st.theme_mode)
                };
                let absolute = {
                    let st = state.borrow();
                    visible_absolute_index(&st, selected)
                };
                if len == 0 {
                    commit_raw(state, context);
                } else if theme_mode {
                    choose_theme_mode_candidate(state, context, selected);
                } else if let Some(absolute) = absolute {
                    commit_candidate(state, context, absolute);
                } else {
                    commit_raw(state, context);
                }
                return true;
            }
            VK_RETURN => {
                let theme_mode = state.borrow().theme_mode;
                if theme_mode {
                    choose_theme_mode_candidate(state, context, 0);
                } else {
                    commit_raw(state, context);
                }
                return true;
            }
            VK_ESCAPE => {
                cancel_composition(state, context);
                return true;
            }
            VK_LEFT | VK_RIGHT => {
                // Move the caret inside our own preedit line and repaint the
                // candidate window; the host document is not involved at all.
                {
                    let mut st = state.borrow_mut();
                    st.move_cursor(vk == VK_LEFT);
                }
                show_window_for_state(state);
                return true;
            }
            VK_UP | VK_DOWN => {
                let mut st = state.borrow_mut();
                let page_size = st.page_size();
                let start = st.page.saturating_mul(page_size);
                let len = st.candidates.len().saturating_sub(start).min(page_size);
                if len > 0 {
                    if vk == VK_UP {
                        st.selected = (st.selected + len - 1) % len;
                    } else {
                        st.selected = (st.selected + 1) % len;
                    }
                }
                drop(st);
                show_window_for_state(state);
                return true;
            }
            _ => {
                if let Some(index) = prediction_index(vk) {
                    let (theme_mode, theme_len, absolute) = {
                        let st = state.borrow();
                        (
                            st.theme_mode,
                            st.candidates.len(),
                            visible_absolute_index(&st, index),
                        )
                    };
                    if theme_mode {
                        if index < theme_len {
                            choose_theme_mode_candidate(state, context, index);
                            return true;
                        }
                    } else if let Some(absolute) = absolute {
                        commit_candidate(state, context, absolute);
                        return true;
                    }
                }
                let (len, selected, theme_mode, absolute) = {
                    let st = state.borrow();
                    let absolute = visible_absolute_index(&st, st.selected);
                    (st.candidates.len(), st.selected, st.theme_mode, absolute)
                };
                if len == 0 {
                    commit_raw(state, context);
                } else if theme_mode {
                    choose_theme_mode_candidate(state, context, selected);
                } else if let Some(absolute) = absolute {
                    commit_candidate(state, context, absolute);
                } else {
                    commit_raw(state, context);
                }
                return false;
            }
        }
    }

    // Not composing.
    if let Some(ch) = letter(vk) {
        if shift {
            return false;
        }
        {
            let mut st = state.borrow_mut();
            st.cursor = 0;
            st.insert_at_cursor(ch);
            st.refresh_candidates();
        }
        execute_edit(state, context, EditAction::UpdateComposition);
        return true;
    }
    if let Some(ch) = punctuation_char(vk, shift) {
        let converted = {
            let st = state.borrow();
            convert_symbol(ch, true, st.config.symbol_auto_pair)
        };
        if let Some(out) = converted {
            execute_edit(
                state,
                context,
                EditAction::InsertText {
                    text: out.text,
                    caret_back: out.cursor_back,
                },
            );
            return true;
        }
    }
    let full_width = state.borrow().config.full_width;
    if full_width {
        if let Some(ch) = full_width_key_char(vk, shift) {
            if let Some(full) = to_full_width(ch) {
                execute_edit(
                    state,
                    context,
                    EditAction::InsertText {
                        text: full.to_string(),
                        caret_back: 0,
                    },
                );
                return true;
            }
        }
    }
    false
}

fn insert_plain_text(
    state: &Rc<RefCell<State>>,
    context: &ITfContext,
    text: &str,
    caret_back: usize,
) {
    if text.is_empty() {
        return;
    }
    execute_edit(
        state,
        context,
        EditAction::InsertText {
            text: text.to_owned(),
            caret_back,
        },
    );
}

fn handle_soft_key(state: &Rc<RefCell<State>>, key: SoftKey) {
    if key == SoftKey::Close {
        let hwnd = state.borrow().soft_keyboard_window;
        hide_soft_keyboard(hwnd);
        return;
    }
    if key == SoftKey::ToggleLanguage {
        handle_status_action(state, StatusAction::ToggleLanguage);
        return;
    }
    let Some(context) = active_context(state) else {
        return;
    };
    match key {
        SoftKey::Char(ch) if ch.is_ascii_alphanumeric() => {
            let lower = ch.to_ascii_lowercase();
            let vk = lower.to_ascii_uppercase() as u32;
            let handled = handle_key_down_with_shift(state, &context, vk, false);
            if !handled {
                let full_width = state.borrow().config.full_width;
                let text = if full_width {
                    to_full_width(ch)
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| ch.to_string())
                } else {
                    ch.to_string()
                };
                insert_plain_text(state, &context, &text, 0);
            }
        }
        SoftKey::Char(ch) => {
            // Punctuation commits the current candidate first, then inserts
            // the converted Chinese/full-width punctuation at the caret.
            let (composing, selected, theme_mode) = {
                let st = state.borrow();
                (!st.composing.is_empty(), st.selected, st.theme_mode)
            };
            if composing {
                let absolute = {
                    let st = state.borrow();
                    visible_absolute_index(&st, selected)
                };
                if theme_mode {
                    choose_theme_mode_candidate(state, &context, selected);
                } else if let Some(absolute) = absolute {
                    commit_candidate(state, &context, absolute);
                }
            }
            let (chinese, full_width, auto_pair) = {
                let st = state.borrow();
                (
                    st.chinese,
                    st.config.full_width,
                    st.config.symbol_auto_pair,
                )
            };
            let mut text = String::new();
            let mut caret_back = 0usize;
            if chinese {
                if let Some(out) = convert_symbol(ch, true, auto_pair) {
                    text = out.text;
                    caret_back = out.cursor_back;
                }
            }
            if text.is_empty() {
                if full_width {
                    if let Some(full) = to_full_width(ch) {
                        text.push(full);
                    }
                }
                if text.is_empty() {
                    text.push(ch);
                }
            }
            insert_plain_text(state, &context, &text, caret_back);
        }
        SoftKey::Backspace | SoftKey::Space | SoftKey::Enter | SoftKey::Escape => {
            let vk = match key {
                SoftKey::Backspace => VK_BACK,
                SoftKey::Space => VK_SPACE,
                SoftKey::Enter => VK_RETURN,
                SoftKey::Escape => VK_ESCAPE,
                _ => 0,
            };
            let handled = handle_key_down_with_shift(state, &context, vk, false);
            if !handled {
                if key == SoftKey::Space {
                    insert_plain_text(state, &context, " ", 0);
                } else {
                    send_virtual_key(vk as u16);
                }
            }
        }
        SoftKey::ToggleLanguage | SoftKey::Close => {}
    }
}

#[implement(ITfKeyEventSink)]
struct KeySink {
    state: Rc<RefCell<State>>,
}

impl ITfKeyEventSink_Impl for KeySink_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> Result<()> {
        maybe_reload_config(&self.state);
        if fforeground.0 != 0 {
            if let Some(context) = current_context(&self.state) {
                if let Ok(mut st) = self.state.try_borrow_mut() {
                    st.last_context = Some(context);
                }
            }
        }
        {
            let mut st = self.state.borrow_mut();
            st.clear_pending();
            st.anchor_known = false;
            st.shift_used = false;
            st.shift_left_down = false;
            st.shift_right_down = false;
        }
        hide_for_state(&self.state);
        if fforeground.0 != 0 {
            refresh_status_bar(&self.state);
        } else if zim_profile_active(&self.state) {
            // Clicking our own toolbar/menu or another window on the same
            // foreground thread must not hide the toolbar.
            refresh_status_bar(&self.state);
        } else {
            let status_window = self.state.borrow().status_window;
            hide_status_bar(status_window);
        }
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        maybe_reload_config(&self.state);
        let vk = wparam.0 as u32;
        if let Some(context) = pic.cloned() {
            if let Ok(mut st) = self.state.try_borrow_mut() {
                st.last_context = Some(context);
            }
        }
        // Push-to-talk: hold the configured global hotkey. Auto-repeat is
        // debounced with a latch.
        let (combo_held, involved) = match self.state.try_borrow() {
            Ok(st) => {
                let text = &st.config.hotkeys.voice_input;
                (hotkey_down(text), hotkey_involves(text, vk))
            }
            Err(_) => (false, false),
        };
        if !combo_held {
            if let Ok(mut st) = self.state.try_borrow_mut() {
                st.voice_hold_latched = false;
            }
        }
        if involved && combo_held {
            // Holding a hotkey that includes Shift must not also toggle
            // Chinese/English when Shift is released.
            if key_down(VK_SHIFT) {
                if let Ok(mut st) = self.state.try_borrow_mut() {
                    st.shift_used = true;
                }
            }
            return Ok(BOOL(1));
        }
        if vk == VK_LSHIFT || vk == VK_RSHIFT || vk == VK_SHIFT {
            set_shift_down(&self.state, vk, true);
            return Ok(BOOL(0));
        }
        if key_down(VK_SHIFT) {
            self.state.borrow_mut().shift_used = true;
        }
        if key_down(VK_CONTROL) || key_down(VK_MENU) || key_down(VK_LWIN) || key_down(VK_RWIN) {
            return Ok(BOOL(0));
        }
        Ok(BOOL(if should_eat(&self.state, vk) { 1 } else { 0 }))
    }

    fn OnTestKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        let vk = wparam.0 as u32;
        Ok(BOOL(if vk == VK_LSHIFT || vk == VK_RSHIFT || vk == VK_SHIFT {
            1
        } else {
            0
        }))
    }

    fn OnKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        guard_bool(|| {
        let vk = wparam.0 as u32;
        if vk == VK_LSHIFT || vk == VK_RSHIFT || vk == VK_SHIFT {
            set_shift_down(&self.state, vk, true);
        }
        let (combo_held, involved) = {
            let st = self.state.borrow();
            let text = &st.config.hotkeys.voice_input;
            (hotkey_down(text), hotkey_involves(text, vk))
        };
        if involved && combo_held {
            let should_launch = {
                let Ok(mut st) = self.state.try_borrow_mut() else {
                    return Ok(BOOL(1));
                };
                if st.voice_hold_latched {
                    false
                } else {
                    st.voice_hold_latched = true;
                    true
                }
            };
            if should_launch && !launch_voice_hold_keys() {
                show_info_message("Zim 输入法", "未找到语音输入程序，请重新运行安装脚本。");
            }
            // Let the physical key through; the recorder polls
            // GetAsyncKeyState for release.
            return Ok(BOOL(0));
        }
        if key_down(VK_CONTROL) || key_down(VK_MENU) || key_down(VK_LWIN) || key_down(VK_RWIN) {
            return Ok(BOOL(0));
        }
        let Some(context) = pic.cloned() else {
            return Ok(BOOL(0));
        };
        Ok(BOOL(if handle_key_down(&self.state, &context, vk) {
            1
        } else {
            0
        }))
        })
    }

    fn OnKeyUp(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        guard_bool(|| {
        let vk = wparam.0 as u32;
        if vk != VK_LSHIFT && vk != VK_RSHIFT && vk != VK_SHIFT {
            return Ok(BOOL(0));
        }
        // Track left/right Shift from key events instead of polling
        // GetAsyncKeyState during WM_KEYUP: at that point the released Shift
        // can still read as down, which previously swallowed every tap.
        set_shift_down(&self.state, vk, false);
        let other_shift_down = {
            let mut st = self.state.borrow_mut();
            let other = st.shift_left_down || st.shift_right_down;
            if other {
                st.shift_used = true;
            }
            other
        };
        if other_shift_down {
            return Ok(BOOL(1));
        }
        let toggle = {
            let mut st = self.state.borrow_mut();
            let was_used = st.shift_used;
            st.shift_used = false;
            !was_used
        };
        if toggle {
            let has_composition = {
                let st = self.state.borrow();
                st.composition.is_some() || !st.composing.is_empty()
            };
            if has_composition {
                if let Some(context) = pic.cloned() {
                    cancel_composition(&self.state, &context);
                }
            }
            {
                let mut st = self.state.borrow_mut();
                st.chinese = !st.chinese;
                st.config.language = if st.chinese {
                    LanguageMode::Chinese
                } else {
                    LanguageMode::English
                };
                st.partial_history.clear();
                st.shift_used = false;
            }
            let _ = self.state.borrow().config.save();
            zim_win::notify_config_changed();
            refresh_status_bar(&self.state);
            hide_for_state(&self.state);
        }
        Ok(BOOL(1))
        })
    }

    fn OnPreservedKey(
        &self,
        _pic: Ref<'_, ITfContext>,
        _rguid: *const GUID,
    ) -> Result<BOOL> {
        Ok(BOOL(0))
    }
}

#[implement(ITfTextInputProcessor)]
struct ZimTextService {
    state: Rc<RefCell<State>>,
}

impl ITfTextInputProcessor_Impl for ZimTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        let thread_mgr = ptim
            .cloned()
            .ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let keystroke_mgr: ITfKeystrokeMgr = thread_mgr.cast()?;
        let key_sink: ITfKeyEventSink = KeySink {
            state: Rc::clone(&self.state),
        }
        .into();
        unsafe { keystroke_mgr.AdviseKeyEventSink(tid, &key_sink, true)? };
        let window = zim_win::create().unwrap_or(0);
        let symbol_window = zim_win::create_symbol_palette().unwrap_or(0);
        let soft_keyboard_window = create_soft_keyboard().unwrap_or(0);
        let mut st = self.state.borrow_mut();
        st.thread_mgr = Some(thread_mgr);
        st.keystroke_mgr = Some(keystroke_mgr);
        st.client_id = tid;
        st.window = window;
        st.status_window = 0;
        st.symbol_window = symbol_window;
        st.soft_keyboard_window = soft_keyboard_window;
        let start_daemon = !st.voice_daemon_started;
        st.voice_daemon_started = true;
        drop(st);
        install_ui_handlers(&self.state);
        refresh_status_bar(&self.state);
        if start_daemon {
            let _ = launch_voice_daemon();
        }
        Ok(())
    }

    fn Deactivate(&self) -> Result<()> {
        let (tid, keystroke, window, status_window, symbol_window, soft_keyboard_window) = {
            let mut st = self.state.borrow_mut();
            st.clear_pending();
            st.anchor_known = false;
            st.composition = None;
            st.last_context = None;
            (
                st.client_id,
                st.keystroke_mgr.take(),
                st.window,
                st.status_window,
                st.symbol_window,
                st.soft_keyboard_window,
            )
        };
        if let Some(keystroke) = keystroke {
            unsafe { let _ = keystroke.UnadviseKeyEventSink(tid); }
        }
        // Destroy rather than hide: every TSF activation otherwise leaves a
        // permanent window set behind in the host process, and topmost
        // toolbars from previous activations pile up on the desktop.
        destroy_window(window);
        destroy_status_bar(status_window);
        destroy_window(symbol_window);
        destroy_window(soft_keyboard_window);
        let mut st = self.state.borrow_mut();
        st.thread_mgr = None;
        st.window = 0;
        st.status_window = 0;
        st.symbol_window = 0;
        st.soft_keyboard_window = 0;
        Ok(())
    }
}

#[implement(IClassFactory)]
struct ZimClassFactory;

impl IClassFactory_Impl for ZimClassFactory_Impl {
    fn CreateInstance(
        &self,
        _punkouter: Ref<'_, windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        let service: ITfTextInputProcessor = ZimTextService {
            state: Rc::new(RefCell::new(State::new())),
        }
        .into();
        let unknown: windows::core::IUnknown = service.cast()?;
        let hr = unsafe { unknown.query(riid, ppvobject) };
        hr.ok()
    }

    fn LockServer(&self, _flock: BOOL) -> Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    if *rclsid != CLSID_ZIM_TEXT_SERVICE {
        return HRESULT(0x80040111u32 as i32); // CLASS_E_CLASSNOTAVAILABLE
    }
    let factory: IClassFactory = ZimClassFactory.into();
    let unknown: windows::core::IUnknown = match factory.cast() {
        Ok(unknown) => unknown,
        Err(error) => return error.code(),
    };
    unknown.query(riid, ppv)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    // The service lives inside host applications; keeping the DLL loaded until
    // the host exits avoids unloading while TSF still holds interface pointers.
    HRESULT(1) // S_FALSE
}
