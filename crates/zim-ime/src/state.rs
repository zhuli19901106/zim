//! IME state machine: Shift toggle, composition, candidate selection and prediction.

#![cfg(windows)]

use zim_win::{
    hide_soft_keyboard, hide_window, launch_desktop_app, launch_voice_hold_keys, send_virtual_key,
    show_info_message, show_soft_keyboard, show_status_bar, show_symbol_palette, toggle_voice_toggle,
    update_soft_keyboard, update_window, CandidateView, SoftKey, StatusAction,
};
use crate::inject::{
    replace_preedit, send_backspaces, send_caret_move, send_text, send_text_with_caret_back,
};
use zim_core::config::{parse_hotkey, Config, LanguageMode};
use zim_core::engine::{
    composition_caret_offset, format_composition, raw_commit_text, Candidate, EngineSettings,
    MatchQuality, PinyinEngine,
};
use zim_core::punctuation::{convert_symbol, to_full_width};
use zim_core::theme::ThemeName;
use zim_core::user_model::UserModel;

const VK_BACK: u32 = 0x08;
const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_UP: u32 = 0x26;
const VK_DOWN: u32 = 0x28;
const VK_LEFT: u32 = 0x25;
const VK_RIGHT: u32 = 0x27;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_SHIFT: u32 = 0x10;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_OEM_1: u32 = 0xBA; // ; :
const VK_OEM_PLUS: u32 = 0xBB; // = +
const VK_OEM_COMMA: u32 = 0xBC; // , <
const VK_OEM_MINUS: u32 = 0xBD; // - _
const VK_OEM_PERIOD: u32 = 0xBE; // . >
const VK_OEM_2: u32 = 0xBF; // / ?
const VK_OEM_3: u32 = 0xC0; // ` ~
const VK_OEM_4: u32 = 0xDB; // [ {
const VK_OEM_5: u32 = 0xDC; // \ |
const VK_OEM_6: u32 = 0xDD; // ] }
const VK_OEM_7: u32 = 0xDE; // ' "
const VK_0: u32 = 0x30;
const VK_9: u32 = 0x39;

fn config_theme(config: &Config) -> zim_core::theme::Theme {
    config.theme.palette()
}

fn key_down(vk: u32) -> bool {
    unsafe {
        (windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32) as u16
            & 0x8000)
            != 0
    }
}

fn foreground_window() -> isize {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() as isize }
}

fn is_voice_modifier(vk: u32) -> bool {
    matches!(
        vk,
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_LWIN | VK_RWIN
    )
}

fn hotkey_down(text: &str) -> bool {
    parse_hotkey(text).is_some_and(|spec| spec.matches_down(|vk| key_down(vk as u32)))
}

pub struct Runtime {
    pub config: Config,
    engine: PinyinEngine,
    chinese: bool,
    pub active: bool,
    composing: String,
    /// Caret position in `composing`, counted in chars (0..=len).
    cursor: usize,
    composition_display: String,
    /// Caret position inside `composition_display`, counted in chars.
    display_caret: usize,
    /// Partial long-input commits: (committed text, consumed pinyin letters).
    /// Backspace pops these to restore the previous composition state.
    partial_history: Vec<(String, String)>,
    candidates: Vec<Candidate>,
    selected: usize,
    page: usize,
    theme_mode: bool,
    /// Tab toggled person-name candidate batch for the current composition.
    name_mode: bool,
    shift_down: bool,
    shift_left_down: bool,
    shift_right_down: bool,
    shift_used: bool,
    window: isize,
    status_window: isize,
    symbol_window: isize,
    keyboard_window: isize,
    composition_fg: isize,
    config_stamp: Option<std::time::SystemTime>,
    voice_hold_latched: bool,
}

impl Runtime {
    pub fn new(
        config: Config,
        window: isize,
        status_window: isize,
        symbol_window: isize,
        keyboard_window: isize,
    ) -> Self {
        let config = config.normalized();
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
        let runtime = Self {
            config,
            engine,
            chinese,
            active: true,
            composing: String::new(),
            cursor: 0,
            composition_display: String::new(),
            display_caret: 0,
            partial_history: Vec::new(),
            candidates: Vec::new(),
            selected: 0,
            page: 0,
            theme_mode: false,
            name_mode: false,
            shift_down: false,
            shift_left_down: false,
            shift_right_down: false,
            shift_used: false,
            window,
            status_window,
            symbol_window,
            keyboard_window,
            composition_fg: 0,
            config_stamp: Config::modified_stamp(),
            voice_hold_latched: false,
        };
        let theme = config_theme(&runtime.config);
        show_status_bar(
            status_window,
            theme,
            runtime.chinese,
            runtime.config.full_width,
        );
        runtime
    }

    fn show_bar(&self) {
        let theme = self.config.theme.palette();
        update_soft_keyboard(self.keyboard_window, theme, self.chinese);
        show_status_bar(
            self.status_window,
            theme,
            self.chinese,
            self.config.full_width,
        );
    }

    fn full_width_char(&self, vk: u32) -> Option<char> {
        if let Some(letter) = Self::letter(vk) {
            return Some(if self.shift_down {
                letter.to_ascii_uppercase()
            } else {
                letter
            });
        }
        if (VK_0..=VK_9).contains(&vk) {
            let index = (vk - VK_0) as usize;
            if self.shift_down {
                return ")!@#$%^&*(".chars().nth(index);
            }
            return Some((b'0' + index as u8) as char);
        }
        punctuation_char(vk, self.shift_down)
    }

    fn page_size(&self) -> usize {
        self.config.candidate_page_size
    }

    fn show(&self) {
        if self.window == 0 {
            return;
        }
        let theme = self.config.theme.palette();
        if !self.composing.is_empty() && !self.candidates.is_empty() {
            let page_size = self.page_size().max(1);
            let start = self.page.saturating_mul(page_size);
            let end = (start + page_size).min(self.candidates.len());
            let items: Vec<String> = if start < end {
                self.candidates[start..end]
                    .iter()
                    .map(|c| c.text.clone())
                    .collect()
            } else {
                Vec::new()
            };
            if items.is_empty() {
                hide_window(self.window);
                return;
            }
            let pages = self.candidates.len().div_ceil(page_size);
            let label = if self.theme_mode {
                Some("主题".to_string())
            } else if self.name_mode {
                if pages > 1 {
                    Some(format!("人名 {}/{}", self.page + 1, pages))
                } else {
                    Some("人名".to_string())
                }
            } else if pages > 1 {
                Some(format!("{}/{}", self.page + 1, pages))
            } else {
                None
            };
            update_window(
                self.window,
                &CandidateView {
                    items: &items,
                    selected: self.selected.min(items.len().saturating_sub(1)),
                    label: label.as_deref(),
                    theme,
                    preedit: None,
                    preedit_caret: 0,
                },
            );
        } else {
            hide_window(self.window);
        }
    }

    fn visible_absolute_index(&self, relative: usize) -> Option<usize> {
        let index = self.page * self.page_size().max(1) + relative;
        (index < self.candidates.len()).then_some(index)
    }

    fn visible_len(&self) -> usize {
        let page_size = self.page_size().max(1);
        let start = self.page.saturating_mul(page_size);
        self.candidates.len().saturating_sub(start).min(page_size)
    }

    fn hide(&self) {
        if self.window != 0 {
            hide_window(self.window);
        }
    }

    fn refresh(&mut self) {
        self.theme_mode = false;
        self.page = 0;
        if self.composing.is_empty() {
            self.name_mode = false;
            self.candidates.clear();
            self.selected = 0;
        } else if self.composing == "i" {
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
        self.show();
    }

    fn apply_theme(&mut self, theme: ThemeName) {
        self.config.theme = theme;
        let _ = self.config.save();
        self.show_bar();
    }

    fn choose_theme_mode_candidate(&mut self, index: usize) {
        let len = self.candidates.len();
        if index == 0 || index >= len {
            self.commit_candidate(0);
            return;
        }
        if let Some(theme) = ThemeName::ALL.get(index - 1).copied() {
            self.apply_theme(theme);
        }
        self.cancel_composition();
    }

    /// Replace the text currently shown in the target app (the automatically
    /// segmented preedit) with the new display text, preserving the caret
    /// position inside the preedit.
    fn replace_display(&mut self) {
        let old_len = self.composition_display.chars().count();
        let old_caret = self.display_caret.min(old_len);
        if self.composing.is_empty() {
            replace_preedit(old_len, old_caret, "", 0);
            self.composition_display.clear();
            self.display_caret = 0;
            return;
        }
        let display = format_composition(&self.composing);
        let new_len = display.chars().count();
        let caret_chars = composition_caret_offset(&self.composing, self.cursor, &display);
        replace_preedit(
            old_len,
            old_caret,
            &display,
            new_len.saturating_sub(caret_chars),
        );
        self.composition_display = display;
        self.display_caret = caret_chars;
    }

    fn insert_at_cursor(&mut self, ch: char) {
        let byte = self
            .composing
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.composing.len());
        self.composing.insert(byte, ch);
        self.cursor += 1;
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
        self.composition_display.clear();
        self.display_caret = 0;
        self.partial_history.clear();
        self.candidates.clear();
        self.selected = 0;
        self.page = 0;
        self.theme_mode = false;
        self.name_mode = false;
        self.show();
    }

    fn commit_candidate(&mut self, index: usize) {
        let Some(candidate) = self.candidates.get(index).cloned() else {
            return;
        };
        let remaining = candidate
            .remaining
            .clone()
            .filter(|rest| !rest.is_empty());
        let input = if remaining.is_some() && !candidate.pinyin.is_empty() {
            candidate.pinyin.clone()
        } else {
            self.composing.clone()
        };
        let from = if index > 0 {
            self.candidates.first().map(|c| c.text.clone())
        } else {
            None
        };
        let old_len = self.composition_display.chars().count();
        let old_caret = self.display_caret.min(old_len);
        let prev_letters: String = self
            .composing
            .chars()
            .filter(|ch| *ch != '\'')
            .collect();
        let theme_mode = self.theme_mode;
        if let Some(rest) = remaining {
            // Partial long-input candidate (first word / first character):
            // keep the remaining pinyin as the active preedit so the user can
            // continue choosing e.g. 梁 + wenfeng.
            let consumed = if prev_letters.len() >= rest.len()
                && prev_letters.ends_with(rest.as_str())
            {
                prev_letters[..prev_letters.len() - rest.len()].to_string()
            } else {
                candidate.pinyin.chars().filter(|ch| *ch != '\'').collect()
            };
            self.engine
                .commit_with_context(&input, &candidate.text, index, from.as_deref());
            self.save_user_model();
            self.partial_history
                .push((candidate.text.clone(), consumed));
            let prefix_chain = self.partial_history.clone();
            self.engine
                .learn_partial_prefix(&prefix_chain, index, from.as_deref());
            self.save_user_model();
            let display = format_composition(&rest);
            replace_preedit(old_len, old_caret, &format!("{}{}", candidate.text, display), 0);
            self.composing = rest;
            self.cursor = self.composing.chars().count();
            self.display_caret = display.chars().count();
            self.composition_display = display;
            self.refresh();
            return;
        }
        // Full commit: remove the displayed preedit (with automatic apostrophe
        // separators), then insert the selected text.
        let _ = (prev_letters, theme_mode);
        replace_preedit(old_len, old_caret, &candidate.text, 0);
        // Completed input: clear all composition history. Backspace afterwards
        // is normal text editing in the host application.
        self.finish_commit(&input, &candidate.text, index, from.as_deref());
    }

    fn commit_raw(&mut self) {
        if self.composing.is_empty() {
            return;
        }
        let old_len = self.composition_display.chars().count();
        let old_caret = self.display_caret.min(old_len);
        // Typed letters only: display-only syllable separators never commit.
        let raw = raw_commit_text(&self.composing);
        replace_preedit(old_len, old_caret, &raw, 0);
        self.composing.clear();
        self.cursor = 0;
        self.composition_display.clear();
        self.display_caret = 0;
        self.partial_history.clear();
        self.name_mode = false;
        self.candidates.clear();
        self.selected = 0;
        self.page = 0;
        self.theme_mode = false;
        self.hide();
    }

    fn commit_raw_if_needed(&mut self) {
        if !self.composing.is_empty() {
            if self.candidates.is_empty() {
                self.commit_raw();
            } else {
                let selected = self.selected;
                self.commit_candidate(selected);
            }
        }
    }

    fn cancel_composition(&mut self) {
        let old_len = self.composition_display.chars().count();
        let old_caret = self.display_caret.min(old_len);
        replace_preedit(old_len, old_caret, "", 0);
        self.composing.clear();
        self.cursor = 0;
        self.composition_display.clear();
        self.display_caret = 0;
        self.partial_history.clear();
        self.candidates.clear();
        self.selected = 0;
        self.page = 0;
        self.theme_mode = false;
        self.name_mode = false;
        self.hide();
    }

    fn start_composition(&mut self, letter: char) {
        if self.composing.is_empty() {
            self.composition_fg = foreground_window();
            self.name_mode = false;
            self.partial_history.clear();
            self.cursor = 0;
        }
        self.insert_at_cursor(letter);
        self.replace_display();
        self.refresh();
    }

    fn prediction_index(vk: u32) -> Option<usize> {
        if (VK_0 + 1..=VK_9).contains(&vk) {
            Some((vk - VK_0 - 1) as usize)
        } else {
            None
        }
    }

    fn letter(vk: u32) -> Option<char> {
        if (0x41..=0x5A).contains(&vk) {
            Some((vk as u8 + 32) as char)
        } else {
            None
        }
    }

    /// Handle a key-down event. Returns true when the key must be swallowed.
    fn reload_config_if_changed(&mut self) {
        let stamp = Config::modified_stamp();
        if stamp.is_none() || stamp == self.config_stamp {
            return;
        }
        let fresh = Config::load().normalized();
        self.config_stamp = stamp;
        let settings = EngineSettings {
            page_size: fresh.candidate_page_size,
            use_user_model: fresh.use_user_model,
            fuzzy_pinyin: fresh.fuzzy_pinyin,
            typo_tolerance: fresh.typo_tolerance,
            ..EngineSettings::default()
        };
        self.engine.set_settings(settings);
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
            self.page = 0;
            self.theme_mode = false;
            self.partial_history.clear();
            self.name_mode = false;
            self.hide();
        }
        let changed = fresh != self.config;
        self.config = fresh;
        if changed {
            self.show_bar();
        }
    }

    pub fn on_key_down(&mut self, vk: u32) -> bool {
        self.reload_config_if_changed();
        let hotkey = parse_hotkey(&self.config.hotkeys.voice_input);
        let combo_held = hotkey_down(&self.config.hotkeys.voice_input);
        let involved = hotkey.is_some_and(|spec| spec.involves_vk(vk as u16));
        if !combo_held {
            self.voice_hold_latched = false;
        }
        if vk == VK_LSHIFT || vk == VK_SHIFT {
            self.shift_left_down = true;
        }
        if vk == VK_RSHIFT || vk == VK_SHIFT {
            self.shift_right_down = true;
        }
        self.shift_down = self.shift_left_down || self.shift_right_down;
        // Push-to-talk: hold Shift+Win. The background monitor normally starts
        // the recorder; this is a fallback when the monitor is not running.
        // Do not swallow the modifier at the low-level hook: the recorder
        // polls the physical key state and needs both keys to read as down.
        if self.active && involved && combo_held {
            self.shift_used = true;
            if !self.voice_hold_latched {
                self.voice_hold_latched = true;
                if !launch_voice_hold_keys() {
                    show_info_message("Zim 输入法", "未找到语音输入程序，请重新运行安装脚本。");
                }
            }
            return false;
        }
        // Shift bookkeeping for tap-to-toggle.
        if vk == VK_LSHIFT || vk == VK_RSHIFT || vk == VK_SHIFT {
            return false;
        }
        if self.shift_down {
            self.shift_used = true;
        }
        if !self.active {
            return false;
        }
        // Never interfere with shortcuts.
        if key_down(VK_CONTROL) || key_down(VK_MENU) || key_down(VK_LWIN) || key_down(VK_RWIN) {
            return false;
        }

        // Foreground changed mid-composition: abandon safely.
        if !self.composing.is_empty() && foreground_window() != self.composition_fg {
            self.composing.clear();
            self.cursor = 0;
            self.composition_display.clear();
            self.display_caret = 0;
            self.partial_history.clear();
            self.name_mode = false;
            self.candidates.clear();
            self.selected = 0;
            self.page = 0;
            self.theme_mode = false;
            self.hide();
        }

        if !self.chinese {
            if self.composing.is_empty() {
                self.partial_history.clear();
                self.name_mode = false;
            }
            if self.config.full_width {
                if let Some(ch) = self.full_width_char(vk) {
                    if let Some(full) = to_full_width(ch) {
                        send_text(&full.to_string());
                        return true;
                    }
                }
            }
            return false;
        }

        if self.composing.is_empty() {
            // Completed input: no buffer may leak into a later Backspace.
            if vk == VK_BACK {
                return false;
            }
            self.partial_history.clear();
            self.name_mode = false;
            self.name_mode = false;
        }

        // Shift+letter produces uppercase English and finishes any composition.
        if self.shift_down && Self::letter(vk).is_some() {
            if !self.composing.is_empty() {
                self.commit_raw_if_needed();
            }
            return false;
        }

        if !self.composing.is_empty() {
            return self.handle_composing_key(vk);
        }

        // Not composing: start pinyin or convert punctuation.
        if let Some(letter) = Self::letter(vk) {
            self.start_composition(letter);
            return true;
        }
        if let Some(ch) = punctuation_char(vk, self.shift_down) {
            if let Some(out) = convert_symbol(ch, true, self.config.symbol_auto_pair) {
                if out.cursor_back > 0 {
                    send_text_with_caret_back(&out.text, out.cursor_back);
                } else {
                    send_text(&out.text);
                }
                return true;
            }
        }
        if self.config.full_width {
            if let Some(ch) = self.full_width_char(vk) {
                if let Some(full) = to_full_width(ch) {
                    send_text(&full.to_string());
                    return true;
                }
            }
        }
        false
    }

    fn handle_composing_key(&mut self, vk: u32) -> bool {
        if let Some(letter) = Self::letter(vk) {
            if !self.shift_down {
                self.start_composition(letter);
                return true;
            }
            return false;
        }
        if vk == VK_TAB {
            if !self.theme_mode {
                // One-key toggle between normal candidates and the person-name
                // candidate batch for the current composition.
                self.name_mode = !self.name_mode;
                self.refresh();
            }
            return true;
        }
        match vk {
            VK_OEM_7 if !self.shift_down => {
                self.start_composition('\'');
                true
            }
            VK_BACK => {
                // Backspace at the end first undoes the last partial
                // selection as one unit (restoring its pinyin). While the
                // caret is in the middle it edits the letter before the caret.
                let at_end = self.cursor >= self.composing.chars().count();
                if at_end {
                    if let Some((committed, pinyin)) = self.partial_history.pop() {
                        let old_len = self.composition_display.chars().count();
                        let old_caret = self.display_caret.min(old_len);
                        replace_preedit(old_len, old_caret, "", 0);
                        let committed_len = committed.chars().count();
                        if committed_len > 0 {
                            send_backspaces(committed_len);
                        }
                        self.composing = format!("{pinyin}{}", self.composing);
                        self.cursor = self.composing.chars().count();
                        let display = format_composition(&self.composing);
                        let display_len = display.chars().count();
                        send_text(&display);
                        self.composition_display = display;
                        self.display_caret = display_len;
                        self.refresh();
                        return true;
                    }
                }
                if self.cursor == 0 {
                    return true;
                }
                self.cursor -= 1;
                let byte = self
                    .composing
                    .char_indices()
                    .nth(self.cursor)
                    .map(|(index, _)| index)
                    .unwrap_or(self.composing.len());
                self.composing.remove(byte);
                self.replace_display();
                if self.composing.is_empty() {
                    self.candidates.clear();
                    self.selected = 0;
                    self.theme_mode = false;
                    self.name_mode = false;
                    self.hide();
                } else {
                    self.refresh();
                }
                true
            }
            VK_OEM_MINUS | VK_OEM_PLUS if !self.shift_down => {
                let page_size = self.page_size().max(1);
                let pages = self.candidates.len().div_ceil(page_size);
                if vk == VK_OEM_MINUS {
                    if self.page > 0 {
                        self.page -= 1;
                        self.selected = 0;
                    }
                } else if self.page + 1 < pages {
                    self.page += 1;
                    self.selected = 0;
                }
                self.show();
                true
            }
            VK_SPACE => {
                if self.candidates.is_empty() {
                    self.commit_raw();
                } else {
                    let selected = self.selected;
                    if self.theme_mode {
                        self.choose_theme_mode_candidate(selected);
                    } else if let Some(absolute) = self.visible_absolute_index(selected) {
                        self.commit_candidate(absolute);
                    } else {
                        self.commit_raw();
                    }
                }
                true
            }
            VK_RETURN => {
                if self.theme_mode {
                    self.choose_theme_mode_candidate(0);
                } else {
                    self.commit_raw();
                }
                true
            }
            VK_ESCAPE => {
                self.cancel_composition();
                true
            }
            VK_UP => {
                let len = self.visible_len();
                if len > 0 {
                    self.selected = (self.selected + len - 1) % len;
                    self.show();
                }
                true
            }
            VK_DOWN => {
                let len = self.visible_len();
                if len > 0 {
                    self.selected = (self.selected + 1) % len;
                    self.show();
                }
                true
            }
            VK_LEFT | VK_RIGHT => {
                // Left/Right move the caret inside the pinyin so a mistyped
                // letter can be corrected before committing, wrapping around
                // at both ends (Right at the end returns to the start).
                let len = self.composing.chars().count();
                let next = if len == 0 {
                    self.cursor
                } else if vk == VK_LEFT {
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
                if next != self.cursor {
                    self.cursor = next;
                    let new_caret = composition_caret_offset(
                        &self.composing,
                        self.cursor,
                        &self.composition_display,
                    );
                    if new_caret > self.display_caret {
                        send_caret_move(false, new_caret - self.display_caret);
                    } else if new_caret < self.display_caret {
                        send_caret_move(true, self.display_caret - new_caret);
                    }
                    self.display_caret = new_caret;
                }
                true
            }
            _ => {
                if let Some(index) = Self::prediction_index(vk) {
                    if self.theme_mode {
                        if index < self.candidates.len() {
                            self.choose_theme_mode_candidate(index);
                            return true;
                        }
                    } else if let Some(absolute) = self.visible_absolute_index(index) {
                        self.commit_candidate(absolute);
                        return true;
                    }
                }
                // Any other key commits the current choice and passes through.
                if self.theme_mode {
                    let selected = self.selected;
                    self.choose_theme_mode_candidate(selected);
                } else {
                    self.commit_raw_if_needed();
                }
                false
            }
        }
    }

    /// Handle key-up. Returns nothing; key-ups are never swallowed.
    pub fn on_key_up(&mut self, vk: u32) {
        if is_voice_modifier(vk) {
            self.voice_hold_latched = false;
        }
        if vk != VK_LSHIFT && vk != VK_RSHIFT && vk != VK_SHIFT {
            return;
        }
        if vk == VK_LSHIFT || vk == VK_SHIFT {
            self.shift_left_down = false;
        }
        if vk == VK_RSHIFT || vk == VK_SHIFT {
            self.shift_right_down = false;
        }
        let other_down = self.shift_left_down || self.shift_right_down;
        let was_down = self.shift_down;
        self.shift_down = other_down;
        if other_down {
            self.shift_used = true;
            return;
        }
        if was_down && !self.shift_used && self.active {
            if !self.composing.is_empty() {
                self.cancel_composition();
            }
            self.hide();
            self.chinese = !self.chinese;
            self.partial_history.clear();
            self.name_mode = false;
            self.candidates.clear();
            self.config.language = if self.chinese {
                LanguageMode::Chinese
            } else {
                LanguageMode::English
            };
            let _ = self.config.save();
            self.config_stamp = Config::modified_stamp();
            zim_win::notify_config_changed();
            self.show_bar();
            println!(
                "[zim] mode: {}",
                if self.chinese { "中文" } else { "English" }
            );
        }
        self.shift_used = false;
    }

    pub fn handle_candidate_click(&mut self, index: usize) {
        if !self.composing.is_empty() {
            if self.theme_mode {
                self.choose_theme_mode_candidate(index);
            } else if let Some(absolute) = self.visible_absolute_index(index) {
                self.commit_candidate(absolute);
            }
        }
    }

    pub fn handle_status_action(&mut self, action: StatusAction) {
        match action {
            StatusAction::ToggleLanguage => {
                if !self.composing.is_empty() {
                    self.cancel_composition();
                }
                self.hide();
                self.partial_history.clear();
                self.name_mode = false;
                self.candidates.clear();
                self.chinese = !self.chinese;
                self.config.language = match self.config.language {
                    LanguageMode::Chinese => LanguageMode::English,
                    LanguageMode::English => LanguageMode::Chinese,
                };
                let _ = self.config.save();
                self.show_bar();
            }
            StatusAction::ToggleFullWidth => {
                self.config.full_width = !self.config.full_width;
                let _ = self.config.save();
                self.show_bar();
            }
            StatusAction::SetTheme(name) => self.apply_theme(name),
            StatusAction::CycleTheme => {
                let next = self.config.theme.next();
                self.apply_theme(next);
            }
            StatusAction::OpenSymbols => {
                show_symbol_palette(self.symbol_window, self.config.theme.palette());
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
                show_soft_keyboard(
                    self.keyboard_window,
                    self.config.theme.palette(),
                    self.chinese,
                );
            }
            StatusAction::ShowAbout => {
                let _ = launch_desktop_app(false, true);
            }
            StatusAction::ReloadConfig => {
                self.reload_config_if_changed();
                self.show_bar();
            }
        }
    }

    pub fn handle_soft_key(&mut self, key: SoftKey) {
        if key == SoftKey::Close {
            hide_soft_keyboard(self.keyboard_window);
            return;
        }
        if key == SoftKey::ToggleLanguage {
            self.handle_status_action(StatusAction::ToggleLanguage);
            return;
        }
        match key {
            SoftKey::Char(ch) if ch.is_ascii_alphanumeric() => {
                let vk = ch.to_ascii_uppercase() as u32;
                if !self.on_key_down(vk) {
                    let text = if self.config.full_width {
                        to_full_width(ch)
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| ch.to_string())
                    } else {
                        ch.to_string()
                    };
                    send_text(&text);
                }
            }
            SoftKey::Char(ch) => {
                if !self.composing.is_empty() {
                    let selected = self.selected;
                    if self.theme_mode {
                        self.choose_theme_mode_candidate(selected);
                    } else if let Some(absolute) = self.visible_absolute_index(selected) {
                        self.commit_candidate(absolute);
                    }
                }
                let mut text = String::new();
                let mut caret_back = 0usize;
                if self.chinese {
                    if let Some(out) = convert_symbol(ch, true, self.config.symbol_auto_pair) {
                        text = out.text;
                        caret_back = out.cursor_back;
                    }
                }
                if text.is_empty() {
                    if self.config.full_width {
                        if let Some(full) = to_full_width(ch) {
                            text.push(full);
                        }
                    }
                    if text.is_empty() {
                        text.push(ch);
                    }
                }
                if caret_back > 0 {
                    send_text_with_caret_back(&text, caret_back);
                } else {
                    send_text(&text);
                }
            }
            SoftKey::Backspace | SoftKey::Space | SoftKey::Enter | SoftKey::Escape => {
                let vk = match key {
                    SoftKey::Backspace => VK_BACK,
                    SoftKey::Space => VK_SPACE,
                    SoftKey::Enter => VK_RETURN,
                    SoftKey::Escape => VK_ESCAPE,
                    _ => 0,
                };
                if !self.on_key_down(vk) {
                    if key == SoftKey::Space {
                        send_text(" ");
                    } else {
                        send_virtual_key(vk as u16);
                    }
                }
            }
            SoftKey::ToggleLanguage | SoftKey::Close => {}
        }
    }

}

/// Map US-layout punctuation keys to ASCII characters (with Shift).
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
        // Shift+9 / Shift+0 produce parentheses on a US keyboard.
        VK_9 if shift => Some('('),
        VK_0 if shift => Some(')'),
        _ => None,
    }
}
