#![cfg_attr(windows, windows_subsystem = "windows")]

mod text_field;

use gpui::prelude::*;
use gpui::{
    div, px, rgb, size, AnyElement, App, Application, Bounds, ClipboardItem, Context, Div, Entity,
    FocusHandle, FontWeight, KeyBinding, KeyDownEvent, Modifiers, ModifiersChangedEvent, Stateful,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use text_field::{FieldPalette, TextField};
use zim_core::config::{
    parse_hotkey, Config, LanguageMode, VoiceEngineKind, QWEN_API_DEFAULT_ENDPOINT,
    QWEN_API_DEFAULT_MODEL,
};
use zim_core::dict;
use zim_core::theme::{Theme, ThemeName};
use zim_core::user_model::UserModel;
use zim_voice::{summarize, transcribe_wav, Recorder, VoiceStore, NO_SPEECH_MESSAGE};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Input,
    Voice,
    Appearance,
    Hotkeys,
    Dictionary,
    About,
}

impl Page {
    const ALL: [Page; 6] = [
        Page::Input,
        Page::Voice,
        Page::Appearance,
        Page::Hotkeys,
        Page::Dictionary,
        Page::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Input => "输入",
            Page::Voice => "语音输入",
            Page::Appearance => "外观",
            Page::Hotkeys => "快捷键",
            Page::Dictionary => "词库",
            Page::About => "关于",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Page::Input => "⌨",
            Page::Voice => "🎙",
            Page::Appearance => "◐",
            Page::Hotkeys => "⌘",
            Page::Dictionary => "▤",
            Page::About => "ⓘ",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Page::Input => "设置拼音输入方式、候选与符号行为。",
            Page::Voice => "录音、转写与要点摘要。",
            Page::Appearance => "选择界面主题与强调色。",
            Page::Hotkeys => "设置全局语音快捷键。",
            Page::Dictionary => "查看内置词库与本地用户词频。",
            Page::About => "版本信息与产品说明。",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToggleKind {
    SymbolConvert,
    SymbolPair,
    UserModel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VoiceJobKind {
    Transcribe,
    Summary,
}

struct VoiceJobResult {
    session_id: String,
    kind: VoiceJobKind,
    result: Result<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    VoiceEndpoint,
    VoiceModel,
    VoiceApiKey,
    LlmEndpoint,
    LlmModel,
    LlmApiKey,
}

struct FormFields {
    voice_endpoint: Entity<TextField>,
    voice_model: Entity<TextField>,
    voice_api_key: Entity<TextField>,
    llm_endpoint: Entity<TextField>,
    llm_model: Entity<TextField>,
    llm_api_key: Entity<TextField>,
}

impl FormFields {
    fn entries(&self) -> Vec<(FieldKind, Entity<TextField>)> {
        vec![
            (FieldKind::VoiceEndpoint, self.voice_endpoint.clone()),
            (FieldKind::VoiceModel, self.voice_model.clone()),
            (FieldKind::VoiceApiKey, self.voice_api_key.clone()),
            (FieldKind::LlmEndpoint, self.llm_endpoint.clone()),
            (FieldKind::LlmModel, self.llm_model.clone()),
            (FieldKind::LlmApiKey, self.llm_api_key.clone()),
        ]
    }

    fn get(&self, kind: FieldKind) -> &Entity<TextField> {
        match kind {
            FieldKind::VoiceEndpoint => &self.voice_endpoint,
            FieldKind::VoiceModel => &self.voice_model,
            FieldKind::VoiceApiKey => &self.voice_api_key,
            FieldKind::LlmEndpoint => &self.llm_endpoint,
            FieldKind::LlmModel => &self.llm_model,
            FieldKind::LlmApiKey => &self.llm_api_key,
        }
    }
}

pub struct ZimApp {
    page: Page,
    config: Config,
    config_stamp: Option<std::time::SystemTime>,
    fields: FormFields,
    syncing_fields: bool,
    trial_field: Entity<TextField>,
    saved_note: bool,
    voice_store: VoiceStore,
    voice_recorder: Option<Recorder>,
    voice_level: f32,
    voice_elapsed: f32,
    voice_selected: Option<String>,
    voice_error: Option<String>,
    voice_busy: bool,
    voice_live_text: String,
    voice_live_busy: bool,
    voice_last_live: Instant,
    voice_live_job: Arc<Mutex<Option<Result<String, String>>>>,
    voice_job: Arc<Mutex<Option<VoiceJobResult>>>,
    hotkey_focus: FocusHandle,
    hotkey_capturing: bool,
    hotkey_capture_mods: Modifiers,
    hotkey_capture_error: Option<String>,
    shift_down: bool,
    shift_used: bool,
    shift_tap_start_language: Option<LanguageMode>,
    confirm_clear_user_model: bool,
}

impl ZimApp {
    fn new(cx: &mut Context<Self>, initial_page: Page) -> Self {
        let config = Config::load().normalized();
        let voice_store = VoiceStore::load();
        let voice_selected = voice_store.sessions.first().map(|s| s.id.clone());
        let palette = FieldPalette::from_theme(&config.theme.palette());
        let fields = FormFields {
            voice_endpoint: cx.new(|cx| {
                TextField::new(
                    cx,
                    QWEN_API_DEFAULT_ENDPOINT,
                    config.voice.endpoint.clone(),
                    false,
                    palette,
                )
            }),
            voice_model: cx.new(|cx| {
                TextField::new(
                    cx,
                    QWEN_API_DEFAULT_MODEL,
                    config.voice.model.clone(),
                    false,
                    palette,
                )
            }),
            voice_api_key: cx.new(|cx| {
                TextField::new(
                    cx,
                    "填写 API Key",
                    config.voice.api_key.clone(),
                    true,
                    palette,
                )
            }),
            llm_endpoint: cx.new(|cx| {
                TextField::new(
                    cx,
                    "https://api.example.com/v1",
                    config.llm.endpoint.clone(),
                    false,
                    palette,
                )
            }),
            llm_model: cx.new(|cx| {
                TextField::new(cx, "例如 deepseek-chat", config.llm.model.clone(), false, palette)
            }),
            llm_api_key: cx.new(|cx| {
                TextField::new(cx, "填写 API Key", config.llm.api_key.clone(), true, palette)
            }),
        };
        let trial_field = cx.new(|cx| TextField::new(cx, "输入文字…", "", false, palette));
        let hotkey_focus = cx.focus_handle();
        let field_entries = fields.entries();
        let config_stamp = Config::modified_stamp();
        let app = Self {
            page: initial_page,
            config,
            config_stamp,
            fields,
            syncing_fields: false,
            trial_field,
            saved_note: false,
            voice_store,
            voice_recorder: None,
            voice_level: 0.0,
            voice_elapsed: 0.0,
            voice_selected,
            voice_error: None,
            voice_busy: false,
            voice_live_text: String::new(),
            voice_live_busy: false,
            voice_last_live: Instant::now(),
            voice_live_job: Arc::new(Mutex::new(None)),
            voice_job: Arc::new(Mutex::new(None)),
            hotkey_focus,
            hotkey_capturing: false,
            hotkey_capture_mods: Modifiers::default(),
            hotkey_capture_error: None,
            shift_down: false,
            shift_used: false,
            shift_tap_start_language: None,
            confirm_clear_user_model: false,
        };
        for (kind, field) in field_entries {
            cx.observe(&field, move |this, _field, cx| this.on_field_changed(kind, cx))
                .detach();
        }
        let shift_executor = cx.background_executor().clone();
        cx.spawn(async move |entity, cx| loop {
            shift_executor.timer(Duration::from_millis(25)).await;
            let _ = entity.update(cx, |view, cx| view.poll_desktop_shift_tap(cx));
        })
        .detach();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |entity, cx| loop {
            executor.timer(Duration::from_millis(120)).await;
            if entity
                .update(cx, |view, cx| {
                    let mut changed = view.poll_voice_job();
                    if view.reload_external_config(cx) {
                        changed = true;
                    }
                    if view.voice_recorder.is_some() {
                        let now = Instant::now();
                        // Live preview reruns ASR every ~3.5s; only do that for the
                        // local engine so remote Qwen API users are not billed for
                        // partial snapshots.
                        let should_snapshot = view.config.voice.engine == VoiceEngineKind::SenseVoice
                            && view.voice_elapsed >= 0.8
                            && !view.voice_live_busy
                            && now.duration_since(view.voice_last_live) >= Duration::from_millis(3500);
                        let (level, elapsed, snapshot) = {
                            let recorder = view.voice_recorder.as_ref().expect("checked above");
                            (
                                recorder.level(),
                                recorder.elapsed_secs(),
                                if should_snapshot {
                                    Some(recorder.snapshot_wav())
                                } else {
                                    None
                                },
                            )
                        };
                        view.voice_level = level;
                        view.voice_elapsed = elapsed;
                        changed = true;
                        if let Some(wav) = snapshot {
                            view.voice_last_live = now;
                            if wav.is_empty() {
                                view.voice_live_busy = false;
                            } else {
                                view.voice_live_busy = true;
                                let config = view.config.clone();
                                let slot = Arc::clone(&view.voice_live_job);
                                std::thread::spawn(move || {
                                    let result = transcribe_wav(&config, &wav);
                                    if let Ok(mut guard) = slot.lock() {
                                        *guard = Some(result);
                                    }
                                });
                            }
                        }
                    }
                    let live_result = view
                        .voice_live_job
                        .lock()
                        .ok()
                        .and_then(|mut guard| guard.take());
                    if let Some(result) = live_result {
                        view.voice_live_busy = false;
                        if view.voice_recorder.is_some() {
                            if let Ok(text) = result {
                                if !text.is_empty() && text != view.voice_live_text {
                                    view.voice_live_text = text;
                                }
                            }
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        app
    }

    fn poll_voice_job(&mut self) -> bool {
        let job = self
            .voice_job
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        let Some(job) = job else {
            return false;
        };
        self.voice_busy = false;
        match job.result {
            Ok(text) => {
                if let Some(session) = self.voice_store.session_mut(&job.session_id) {
                    match job.kind {
                        VoiceJobKind::Transcribe => {
                            session.transcript = text;
                            session.status = "已完成".into();
                        }
                        VoiceJobKind::Summary => {
                            session.summary = text;
                        }
                    }
                }
                let _ = self.voice_store.save();
            }
            Err(error) => {
                let no_speech = job.kind == VoiceJobKind::Transcribe && error == NO_SPEECH_MESSAGE;
                if let Some(session) = self.voice_store.session_mut(&job.session_id) {
                    if job.kind == VoiceJobKind::Transcribe && session.transcript.is_empty() {
                        session.status = if no_speech {
                            "未检测到语音".into()
                        } else {
                            "转写失败".into()
                        };
                    }
                }
                let _ = self.voice_store.save();
                self.voice_error = if no_speech { None } else { Some(error) };
            }
        }
        true
    }

    fn start_voice_recording(&mut self, cx: &mut Context<Self>) {
        self.voice_error = None;
        match Recorder::start() {
            Ok(recorder) => {
                self.voice_recorder = Some(recorder);
                self.voice_level = 0.0;
                self.voice_elapsed = 0.0;
                self.voice_live_text.clear();
                self.voice_live_busy = false;
                self.voice_last_live = Instant::now();
                if let Ok(mut guard) = self.voice_live_job.lock() {
                    *guard = None;
                }
            }
            Err(error) => self.voice_error = Some(error),
        }
        cx.notify();
    }

    fn stop_voice_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = self.voice_recorder.take() else {
            return;
        };
        self.voice_level = 0.0;
        self.voice_elapsed = 0.0;
        self.voice_live_busy = false;
        if let Ok(mut guard) = self.voice_live_job.lock() {
            *guard = None;
        }
        let live_text = std::mem::take(&mut self.voice_live_text);
        match recorder.stop() {
            Ok(recording) => match self
                .voice_store
                .add_recording(&recording.wav, recording.duration_secs)
            {
                Ok(session) => {
                    let session_id = session.id.clone();
                    if !live_text.trim().is_empty() {
                        if let Some(stored) = self.voice_store.session_mut(&session_id) {
                            stored.transcript = live_text.trim().to_owned();
                            stored.status = "正在精转写".into();
                        }
                        let _ = self.voice_store.save();
                    }
                    self.voice_selected = Some(session_id.clone());
                    self.voice_busy = true;
                    self.voice_error = None;
                    let config = self.config.clone();
                    let wav = recording.wav;
                    let slot = Arc::clone(&self.voice_job);
                    std::thread::spawn(move || {
                        let result = transcribe_wav(&config, &wav);
                        if let Ok(mut guard) = slot.lock() {
                            *guard = Some(VoiceJobResult {
                                session_id,
                                kind: VoiceJobKind::Transcribe,
                                result,
                            });
                        }
                    });
                }
                Err(error) => self.voice_error = Some(error),
            },
            Err(error) => self.voice_error = Some(error),
        }
        cx.notify();
    }

    fn summarize_selected(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.voice_selected.clone() else {
            self.voice_error = Some("请先完成一次录音转写".into());
            cx.notify();
            return;
        };
        let Some(session) = self
            .voice_store
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .cloned()
        else {
            self.voice_error = Some("找不到所选录音".into());
            cx.notify();
            return;
        };
        if session.transcript.trim().is_empty() {
            self.voice_error = Some("该录音还没有转写内容".into());
            cx.notify();
            return;
        }
        if !self.config.llm.enabled || self.config.llm.endpoint.trim().is_empty() {
            self.voice_error = Some(
                "请先在下方“大模型整理”中填写服务地址、模型与 API Key，并打开启用开关后重试。"
                    .into(),
            );
            cx.notify();
            return;
        }
        self.voice_busy = true;
        self.voice_error = None;
        let config = self.config.clone();
        let transcript = session.transcript.clone();
        let slot = Arc::clone(&self.voice_job);
        std::thread::spawn(move || {
            let result = summarize(&config, &transcript);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(VoiceJobResult {
                    session_id,
                    kind: VoiceJobKind::Summary,
                    result,
                });
            }
        });
        cx.notify();
    }

    fn persist(&mut self) {
        let _ = self.config.save();
        self.config_stamp = Config::modified_stamp();
        #[cfg(windows)]
        zim_win::notify_config_changed();
        self.saved_note = true;
    }

    /// Pick up language/theme changes made by the input method itself (for
    /// example a Shift tap handled by the TSF DLL or the hook host).
    fn reload_external_config(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(stamp) = Config::modified_stamp() else {
            return false;
        };
        if self.config_stamp == Some(stamp) {
            return false;
        }
        self.config_stamp = Some(stamp);
        let fresh = Config::load().normalized();
        if fresh == self.config {
            return false;
        }
        let theme_changed = fresh.theme != self.config.theme;
        self.config = fresh;
        self.sync_fields(cx);
        if theme_changed {
            self.sync_field_palette(cx);
        }
        true
    }

    fn on_field_changed(&mut self, kind: FieldKind, cx: &mut Context<Self>) {
        if self.syncing_fields {
            return;
        }
        let value = self.fields.get(kind).read(cx).text();
        let changed = match kind {
            FieldKind::VoiceEndpoint => {
                if self.config.voice.endpoint != value {
                    self.config.voice.endpoint = value;
                    true
                } else {
                    false
                }
            }
            FieldKind::VoiceModel => {
                if self.config.voice.model != value {
                    self.config.voice.model = value;
                    true
                } else {
                    false
                }
            }
            FieldKind::VoiceApiKey => {
                if self.config.voice.api_key != value {
                    self.config.voice.api_key = value;
                    true
                } else {
                    false
                }
            }
            FieldKind::LlmEndpoint => {
                if self.config.llm.endpoint != value {
                    self.config.llm.endpoint = value;
                    true
                } else {
                    false
                }
            }
            FieldKind::LlmModel => {
                if self.config.llm.model != value {
                    self.config.llm.model = value;
                    true
                } else {
                    false
                }
            }
            FieldKind::LlmApiKey => {
                if self.config.llm.api_key != value {
                    self.config.llm.api_key = value;
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.voice_error = None;
            self.persist();
            cx.notify();
        }
    }

    fn sync_fields(&mut self, cx: &mut Context<Self>) {
        self.syncing_fields = true;
        let entries = self.fields.entries();
        for (kind, field) in entries {
            let value = match kind {
                FieldKind::VoiceEndpoint => self.config.voice.endpoint.clone(),
                FieldKind::VoiceModel => self.config.voice.model.clone(),
                FieldKind::VoiceApiKey => self.config.voice.api_key.clone(),
                FieldKind::LlmEndpoint => self.config.llm.endpoint.clone(),
                FieldKind::LlmModel => self.config.llm.model.clone(),
                FieldKind::LlmApiKey => self.config.llm.api_key.clone(),
            };
            field.update(cx, |field, cx| field.set_text(value, cx));
        }
        self.syncing_fields = false;
    }

    fn sync_field_palette(&mut self, cx: &mut Context<Self>) {
        let palette = FieldPalette::from_theme(&self.config.theme.palette());
        self.syncing_fields = true;
        for (_, field) in self.fields.entries() {
            field.update(cx, |field, cx| field.set_palette(palette, cx));
        }
        self.trial_field
            .update(cx, |field, cx| field.set_palette(palette, cx));
        self.syncing_fields = false;
    }

    fn set_voice_engine(&mut self, engine: VoiceEngineKind, cx: &mut Context<Self>) {
        let mut config = self.config.clone();
        config.voice.engine = engine;
        self.config = config.normalized();
        self.sync_fields(cx);
        self.voice_error = None;
        self.persist();
        cx.notify();
    }

    fn toggle(&mut self, kind: ToggleKind, cx: &mut Context<Self>) {
        match kind {
            ToggleKind::SymbolConvert => {
                self.config.symbol_auto_convert = !self.config.symbol_auto_convert
            }
            ToggleKind::SymbolPair => self.config.symbol_auto_pair = !self.config.symbol_auto_pair,
            ToggleKind::UserModel => self.config.use_user_model = !self.config.use_user_model,
        }
        self.persist();
        cx.notify();
    }

    fn toggle_value(&self, kind: ToggleKind) -> bool {
        match kind {
            ToggleKind::SymbolConvert => self.config.symbol_auto_convert,
            ToggleKind::SymbolPair => self.config.symbol_auto_pair,
            ToggleKind::UserModel => self.config.use_user_model,
        }
    }

    fn change_page_size(&mut self, delta: i32, cx: &mut Context<Self>) {
        let current = self.config.candidate_page_size as i32;
        self.config.candidate_page_size = (current + delta).clamp(3, 9) as usize;
        self.persist();
        cx.notify();
    }

    fn set_theme(&mut self, theme: ThemeName, cx: &mut Context<Self>) {
        self.config.theme = theme;
        self.sync_field_palette(cx);
        self.persist();
        cx.notify();
    }

    fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.config.language = match self.config.language {
            LanguageMode::Chinese => LanguageMode::English,
            LanguageMode::English => LanguageMode::Chinese,
        };
        self.persist();
        cx.notify();
    }

    fn clear_user_model(&mut self, cx: &mut Context<Self>) {
        let path = Config::user_model_path();
        let empty = UserModel::default();
        if let Err(error) = empty.save(&path) {
            eprintln!("failed to clear user model: {error}");
        }
        self.confirm_clear_user_model = false;
        // Saving the config changes its stamp and broadcasts a reload so every
        // running input-method process drops its in-memory learned words too.
        self.persist();
        cx.notify();
    }

    fn cancel_clear_user_model(&mut self, cx: &mut Context<Self>) {
        self.confirm_clear_user_model = false;
        cx.notify();
    }

    fn begin_hotkey_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hotkey_capturing = true;
        self.hotkey_capture_mods = Modifiers::default();
        self.hotkey_capture_error = None;
        window.focus(&self.hotkey_focus);
        cx.notify();
    }

    fn save_hotkey_text(&mut self, raw: &str, cx: &mut Context<Self>) -> bool {
        let Some(spec) = parse_hotkey(raw) else {
            self.hotkey_capture_error =
                Some("这个组合不可用，请用至少两个修饰键，或修饰键加一个普通按键".into());
            cx.notify();
            return false;
        };
        self.config.hotkeys.voice_input = spec.display();
        self.hotkey_capturing = false;
        self.hotkey_capture_mods = Modifiers::default();
        self.hotkey_capture_error = None;
        self.persist();
        cx.notify();
        true
    }

    fn on_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hotkey_capturing {
            let keystroke = &event.keystroke;
            if keystroke.key.eq_ignore_ascii_case("escape")
                && !keystroke.modifiers.modified()
            {
                self.hotkey_capturing = false;
                self.hotkey_capture_mods = Modifiers::default();
                self.hotkey_capture_error = None;
                cx.notify();
                return;
            }
            if let Some(text) = format_key_combo(keystroke.modifiers, &keystroke.key) {
                self.save_hotkey_text(&text, cx);
            } else {
                self.hotkey_capture_error =
                    Some("这个按键不支持，请换一个组合键，或按 Esc 取消".into());
                cx.notify();
            }
            return;
        }
        if self.shift_down {
            self.shift_used = true;
        }
    }

    fn on_root_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.modifiers;
        if self.hotkey_capturing {
            if mods.modified() {
                if mods.number_of_modifiers()
                    >= self.hotkey_capture_mods.number_of_modifiers()
                {
                    self.hotkey_capture_mods = mods;
                }
                self.hotkey_capture_error = None;
                cx.notify();
            } else if self.hotkey_capture_mods.modified() {
                let held = self.hotkey_capture_mods;
                self.hotkey_capture_mods = Modifiers::default();
                if let Some(text) = format_modifiers_only(held) {
                    self.save_hotkey_text(&text, cx);
                } else {
                    self.hotkey_capture_error =
                        Some("请同时按住至少两个修饰键，或修饰键加一个普通按键".into());
                    cx.notify();
                }
            }
            return;
        }

    }

    /// Shift tap-to-toggle for this GPUI/IMM32 window. Polled from Win32 key
    /// state so it does not depend on GPUI delivering modifier release events
    /// (which differ from ordinary Win32 edit controls).
    fn poll_desktop_shift_tap(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            if self.hotkey_capturing {
                return;
            }
            if !zim_win::foreground_is_current_process() {
                self.shift_down = false;
                self.shift_used = false;
                self.shift_tap_start_language = None;
                return;
            }
            let shift_now = zim_win::key_down(0x10)
                || zim_win::key_down(0xA0)
                || zim_win::key_down(0xA1);
            if shift_now {
                if !self.shift_down {
                    self.shift_down = true;
                    self.shift_used = false;
                    self.shift_tap_start_language = Some(self.config.language);
                }
                if any_other_key_down() {
                    self.shift_used = true;
                }
            } else if self.shift_down {
                self.shift_down = false;
                let used = self.shift_used;
                self.shift_used = false;
                if !used {
                    if let Some(start) = self.shift_tap_start_language.take() {
                        let disk = Config::load().normalized();
                        if disk.language != start {
                            self.config = disk;
                            self.config_stamp = Config::modified_stamp();
                            self.sync_fields(cx);
                            self.sync_field_palette(cx);
                            cx.notify();
                        } else if self.config.language == start {
                            self.toggle_language(cx);
                        }
                    }
                } else {
                    self.shift_tap_start_language = None;
                }
            }
        }
        #[cfg(not(windows))]
        let _ = cx;
    }
}

#[cfg(windows)]
fn any_other_key_down() -> bool {
    // Mouse buttons plus every non-Shift virtual key.
    for vk in 1..=6i32 {
        if zim_win::key_down(vk) {
            return true;
        }
    }
    for vk in 0x08..=0xFEi32 {
        if vk == 0x10 || vk == 0xA0 || vk == 0xA1 {
            continue;
        }
        if zim_win::key_down(vk) {
            return true;
        }
    }
    false
}

impl Render for ZimApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.config.theme.palette();
        let ink = rgb(theme.text);
        let muted = rgb(theme.muted);

        let sidebar = div()
            .w(px(216.))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.surface_alt))
            .border_r_1()
            .border_color(rgb(theme.border))
            .child(
                // Brand
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_5()
                    .pt_5()
                    .pb_4()
                    .child(
                        div()
                            .w(px(38.))
                            .h(px(38.))
                            .rounded_lg()
                            .bg(rgb(theme.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(theme.accent_ink))
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .child("Z"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(ink)
                                    .child("Zim 输入法"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child("轻量拼音输入法"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .flex_1()
                    .children(Page::ALL.into_iter().map(|page| {
                        let active = self.page == page;
                        sidebar_item(page, active, &theme, cx)
                    })),
            )
            .child(
                div()
                    .px_4()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("language-toggle")
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(rgb(theme.surface))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(muted)
                                    .child("输入模式"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme.accent))
                                    .child(match self.config.language {
                                        LanguageMode::Chinese => "中文",
                                        LanguageMode::English => "英文",
                                    }),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_language(cx))),
                    )
                    .child(
                        div()
                            .px_3()
                            .flex()
                            .justify_between()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child("v0.1.0")
                            .child("离线词库"),
                    ),
            );

        let header = div()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(self.page.label()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(self.page.subtitle()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .when(self.saved_note, |row| {
                        row.child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .bg(rgb(theme.selection))
                                .text_size(px(11.))
                                .text_color(rgb(theme.accent))
                                .child("已自动保存"),
                        )
                    }),
            );

        let content = match self.page {
            Page::Input => self.render_input(&theme, window, cx),
            Page::Voice => self.render_voice(&theme, cx),
            Page::Appearance => self.render_appearance(&theme, cx),
            Page::Hotkeys => self.render_hotkeys(&theme, cx),
            Page::Dictionary => self.render_dictionary(&theme, cx),
            Page::About => self.render_about(&theme),
        };

        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(theme.bg))
            .text_color(ink)
            .track_focus(&self.hotkey_focus)
            .on_key_down(cx.listener(Self::on_root_key_down))
            .on_modifiers_changed(cx.listener(Self::on_root_modifiers_changed))
            .child(sidebar)
            .child(
                div()
                    .id("page-scroll")
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px_8()
                    .py_6()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .child(header)
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(content),
                    ),
            )
    }
}

fn sidebar_item(
    page: Page,
    active: bool,
    theme: &Theme,
    cx: &mut Context<ZimApp>,
) -> AnyElement {
    let base = div()
        .id(("nav", page as usize))
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .py_2p5()
        .rounded_lg()
        .cursor_pointer()
        .text_size(px(14.))
        .text_color(if active {
            rgb(theme.accent_ink)
        } else {
            rgb(theme.text)
        })
        .when(active, |item| item.bg(rgb(theme.accent)))
        .when(!active, |item| {
            item.hover(|style| style.bg(rgb(theme.surface)))
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.page = page;
            cx.notify();
        }))
        .child(
            div()
                .w(px(18.))
                .flex()
                .justify_center()
                .text_size(px(14.))
                .child(page.glyph()),
        )
        .child(div().child(page.label()));
    base.into_any_element()
}

fn card(theme: &Theme) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.border))
        .rounded_lg()
        .px_5()
        .py_4()
        .gap_3()
}

fn section_title(text: &str, theme: &Theme) -> Div {
    div()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme.text))
        .child(text.to_owned())
}

fn form_field(
    label: &str,
    hint: Option<&str>,
    field: Entity<TextField>,
    theme: &Theme,
) -> Div {
    let mut column = div()
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(theme.text))
                .child(label.to_owned()),
        );
    if let Some(hint) = hint {
        column = column.child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(hint.to_owned()),
        );
    }
    column.child(field)
}

fn toggle_switch(on: bool, theme: &Theme) -> Div {
    div()
        .w(px(40.))
        .h(px(22.))
        .rounded_full()
        .flex()
        .items_center()
        .px(px(3.))
        .justify_start()
        .when(on, |track| track.bg(rgb(theme.accent)).justify_end())
        .when(!on, |track| track.bg(rgb(theme.border)))
        .child(
            div()
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(rgb(0xFFFFFF))
                .shadow_sm(),
        )
}

impl ZimApp {
    fn render_input(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = rgb(theme.muted);
        let input_ink = rgb(theme.text);

        let toggles: [(ToggleKind, &str, &str); 3] = [
            (ToggleKind::SymbolConvert, "符号自动转换", "中文模式下将常用标点自动转为全角"),
            (ToggleKind::SymbolPair, "符号自动补全", "输入左括号或引号时自动补全右半边"),
            (ToggleKind::UserModel, "用户词频学习", "根据选词习惯调整候选顺序"),
        ];
        let options = card(theme)
            .child(section_title("智能输入", theme))
            .children(toggles.into_iter().map(|(kind, title, desc)| {
                let value = self.toggle_value(kind);
                div()
                    .id(("toggle", kind as usize))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .py_1()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(kind, cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(input_ink)
                                    .child(title),
                            )
                            .child(div().text_size(px(11.)).text_color(muted).child(desc)),
                    )
                    .child(toggle_switch(value, theme))
            }))
            .child(div().h_px().bg(rgb(theme.border)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(input_ink)
                                    .child("候选词个数"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child("每页显示 3–9 个候选词"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                step_button("−", "page-minus", theme)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.change_page_size(-1, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .w(px(22.))
                                    .text_center()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(14.))
                                    .child(self.config.candidate_page_size.to_string()),
                            )
                            .child(
                                step_button("+", "page-plus", theme).on_click(cx.listener(
                                    |this, _, _, cx| this.change_page_size(1, cx),
                                )),
                            ),
                    ),
            );

        // Plain editable text box. All input methods (including Zim itself)
        // work here exactly as they do in any other application.
        let trial_card = card(theme)
            .child(section_title("试打", theme))
            .child(self.trial_field.clone());


        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(options)
            .child(trial_card)
            .into_any_element()
    }

    fn render_voice(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let muted = rgb(theme.muted);
        let text = rgb(theme.text);
        let voice = &self.config.voice;
        let recording = self.voice_recorder.is_some();
        let busy = self.voice_busy;

        let mut record_card = card(theme)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_title("录音转写", theme))
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(if recording { theme.selection } else { theme.bg }))
                            .text_size(px(11.))
                            .text_color(if recording { rgb(theme.accent) } else { muted })
                            .child(if recording {
                                "录音中"
                            } else if busy {
                                "处理中"
                            } else {
                                "就绪"
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("用于会议、访谈和临时听写。录音会先保存到本机，停止后自动转写为文字，可继续生成要点摘要。"),
            );

        if recording {
            record_card = record_card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_4()
                    .py_1()
                    .child(
                        action_button("voice-stop", "停止并转写", true, theme)
                            .bg(rgb(theme.danger))
                            .on_click(cx.listener(|this, _, _, cx| this.stop_voice_recording(cx))),
                    )
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child(format_duration(self.voice_elapsed)),
                    )
                    .child(
                        div()
                            .w(px(140.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(rgb(theme.border))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .w(px((136.0 * self.voice_level.clamp(0.0, 1.0)).max(4.0)))
                                    .h(px(8.))
                                    .rounded_full()
                                    .bg(rgb(theme.accent)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child("正在采集麦克风声音"),
                    ),
            );
            record_card = record_card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child(match voice.engine {
                                VoiceEngineKind::SenseVoice => "实时转写（预览，停止后精转写）",
                                VoiceEngineKind::QwenApi => "远程转写（停止后整段提交）",
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.))
                            .min_h(px(48.))
                            .p_3()
                            .rounded_lg()
                            .overflow_hidden()
                            .bg(rgb(theme.bg))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .text_size(px(13.))
                            .whitespace_normal()
                            .text_color(if self.voice_live_text.is_empty() { muted } else { text })
                            .child(if self.voice_live_text.is_empty() {
                                if self.voice_live_busy {
                                    "正在识别…".to_string()
                                } else if voice.engine == VoiceEngineKind::QwenApi {
                                    "停止录音后整段发送到 Qwen3-ASR API".to_string()
                                } else {
                                    "请开始说话，这里会显示实时转写预览".to_string()
                                }
                            } else {
                                self.voice_live_text.clone()
                            }),
                    ),
            );
        } else {
            let engine_label = match voice.engine {
                VoiceEngineKind::SenseVoice => "本地 SenseVoiceSmall",
                VoiceEngineKind::QwenApi => "Qwen3-ASR API",
            };
            let service_detail = match voice.engine {
                VoiceEngineKind::SenseVoice => "本地 CPU 推理 · 模型自动加载".to_string(),
                VoiceEngineKind::QwenApi => format!(
                    "{} · {}",
                    voice.resolved_model(),
                    voice.resolved_endpoint()
                ),
            };
            record_card = record_card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .py_1()
                    .child(
                        action_button(
                            "voice-start",
                            if busy { "正在处理中…" } else { "开始录音" },
                            true,
                            theme,
                        )
                        .when(busy, |button| button.opacity(0.5))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.voice_busy && this.voice_recorder.is_none() {
                                this.start_voice_recording(cx);
                            }
                        })),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child(format!("识别服务：{} · {}", engine_label, service_detail)),
                    ),
            );
        }

        if let Some(error) = &self.voice_error {
            record_card = record_card.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .overflow_hidden()
                    .bg(rgb(theme.bg))
                    .text_size(px(12.))
                    .whitespace_normal()
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }

        let selected = self
            .voice_selected
            .as_ref()
            .and_then(|id| self.voice_store.sessions.iter().find(|s| &s.id == id));

        let mut result_card = card(theme).child(section_title("转写结果", theme));
        if let Some(session) = selected {
            let transcript = session.transcript.clone();
            let has_transcript = !transcript.is_empty();
            result_card = result_card
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text)
                                .child(format!(
                                    "{} · {}",
                                    session.title,
                                    format_duration(session.duration_secs)
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(session.status.clone()),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .p_4()
                        .rounded_lg()
                        .overflow_hidden()
                        .bg(rgb(theme.bg))
                        .border_1()
                        .border_color(rgb(theme.border))
                        .min_h(px(72.))
                        .text_size(px(13.))
                        .whitespace_normal()
                        .text_color(if has_transcript { text } else { muted })
                        .child(if has_transcript {
                            transcript.clone()
                        } else if session.status == "未检测到语音" {
                            "未检测到有效语音，已忽略这次录音。".to_string()
                        } else if session.status == "转写失败" {
                            "转写失败，请检查语音识别服务配置后重试。".to_string()
                        } else {
                            "正在转写，请稍候…".to_string()
                        }),
                );
            if has_transcript {
                let copy_text = transcript.clone();
                result_card = result_card.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(
                            action_button("voice-copy", "复制文字", false, theme).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                                    this.saved_note = true;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            action_button(
                                "voice-summarize",
                                if busy { "整理中…" } else { "生成要点摘要" },
                                false,
                                theme,
                            )
                            .when(busy, |button| button.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.voice_busy {
                                    this.summarize_selected(cx);
                                }
                            })),
                        ),
                );
            }
            if !session.summary.is_empty() {
                result_card = result_card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text)
                                .child("要点摘要"),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .p_4()
                                .rounded_lg()
                                .overflow_hidden()
                                .bg(rgb(theme.selection))
                                .text_size(px(12.))
                                .whitespace_normal()
                                .text_color(text)
                                .child(session.summary.clone()),
                        ),
                );
            }
        } else {
            result_card = result_card.child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("还没有录音记录。点击「开始录音」开始会议记录或语音听写。"),
            );
        }

        let mut history_card = card(theme).child(section_title("录音历史", theme));
        if self.voice_store.sessions.is_empty() {
            history_card = history_card.child(
                div()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child("暂无历史录音"),
            );
        } else {
            for (index, session) in self.voice_store.sessions.iter().take(8).enumerate() {
                let id = session.id.clone();
                let active = self.voice_selected.as_deref() == Some(session.id.as_str());
                let preview: String = if session.transcript.is_empty() {
                    session.status.clone()
                } else {
                    session.transcript.chars().take(42).collect()
                };
                history_card = history_card.child(
                    div()
                        .id(("voice-session", index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(active, |row| row.bg(rgb(theme.selection)))
                        .when(!active, |row| {
                            row.border_1()
                                .border_color(rgb(theme.border))
                                .hover(|style| style.bg(rgb(theme.bg)))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.voice_selected = Some(id.clone());
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_3()
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(text)
                                        .child(format!(
                                            "{} · {}",
                                            session.title,
                                            format_duration(session.duration_secs)
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .whitespace_normal()
                                        .child(preview),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(session.status.clone()),
                        ),
                );
            }
        }

        let engine = self.config.voice.engine;
        let mut service_card = card(theme)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(section_title("语音识别", theme))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child("修改后自动保存"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .children(
                        [VoiceEngineKind::SenseVoice, VoiceEngineKind::QwenApi]
                            .into_iter()
                            .map(|candidate| {
                                let active = engine == candidate;
                                let label = match candidate {
                                    VoiceEngineKind::SenseVoice => "本地 SenseVoiceSmall",
                                    VoiceEngineKind::QwenApi => "Qwen3-ASR API",
                                };
                                div()
                                    .id(("voice-engine", candidate as usize))
                                    .flex_1()
                                    .px_4()
                                    .py_2p5()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(if active {
                                        rgb(theme.accent)
                                    } else {
                                        rgb(theme.border)
                                    })
                                    .bg(if active {
                                        rgb(theme.selection)
                                    } else {
                                        rgb(theme.surface)
                                    })
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .text_color(if active {
                                        rgb(theme.accent)
                                    } else {
                                        text
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_voice_engine(candidate, cx);
                                    }))
                                    .child(label)
                                    .into_any_element()
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(match engine {
                        VoiceEngineKind::SenseVoice => {
                            "默认引擎。SenseVoiceSmall 在本机 CPU 上离线运行，不产生网络请求。"
                        }
                        VoiceEngineKind::QwenApi => {
                            "通过硅基流动等 OpenAI 兼容接口远程识别 Qwen3-ASR，在下方表单填写并自动保存。"
                        }
                    }),
            )
            .child(div().h_px().bg(rgb(theme.border)));

        match engine {
            VoiceEngineKind::SenseVoice => {
                let (ready, detail) = match zim_voice::sensevoice::resolve_model(&self.config.voice) {
                    Ok((model, _)) => (
                        true,
                        format!(
                            "{} · 静音/噪音自动忽略",
                            model
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("model.int8.onnx")
                        ),
                    ),
                    Err(_) => (
                        false,
                        "未找到本地模型，请重新运行安装程序部署语音识别模型".to_string(),
                    ),
                };
                service_card = service_card.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .p_4()
                        .rounded_lg()
                        .bg(rgb(theme.bg))
                        .border_1()
                        .border_color(rgb(theme.border))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(text)
                                        .child("SenseVoiceSmall（CPU 离线）"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(muted)
                                        .child(detail),
                                ),
                        )
                        .child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .bg(rgb(theme.selection))
                                .text_size(px(11.))
                                .text_color(if ready {
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.danger)
                                })
                                .child(if ready { "已就绪" } else { "未安装" }),
                        ),
                );
            }
            VoiceEngineKind::QwenApi => {
                service_card = service_card
                    .child(form_field(
                        "服务地址",
                        Some("留空使用硅基流动默认地址 https://api.siliconflow.cn/v1"),
                        self.fields.voice_endpoint.clone(),
                        theme,
                    ))
                    .child(form_field(
                        "模型",
                        Some("默认 Qwen/Qwen3-ASR-0.6B，可填写你账号可用的模型"),
                        self.fields.voice_model.clone(),
                        theme,
                    ))
                    .child(form_field(
                        "API Key",
                        Some("仅保存在本机；输入时显示明文，移开焦点后隐藏"),
                        self.fields.voice_api_key.clone(),
                        theme,
                    ));
            }
        }

        service_card = service_card
            .child(div().h_px().bg(rgb(theme.border)))
            .child(section_title("大模型整理（可选）", theme))
            .child(
                div()
                    .id("llm-enabled")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .py_1()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.config.llm.enabled = !this.config.llm.enabled;
                        this.voice_error = None;
                        this.persist();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(text)
                                    .child("启用大模型整理"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child("用于把转写结果整理成会议要点；关闭时不影响语音识别与本地规则清理。"),
                            ),
                    )
                    .child(toggle_switch(self.config.llm.enabled, theme)),
            )
            .child(
                form_field(
                    "服务地址",
                    Some("OpenAI 兼容接口地址，例如 https://api.deepseek.com/v1"),
                    self.fields.llm_endpoint.clone(),
                    theme,
                ),
            )
            .child(form_field(
                "模型",
                Some("例如 deepseek-chat"),
                self.fields.llm_model.clone(),
                theme,
            ))
            .child(form_field(
                "API Key",
                Some("仅保存在本机；免鉴权的本地服务可留空"),
                self.fields.llm_api_key.clone(),
                theme,
            ));

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(record_card)
            .child(result_card)
            .child(history_card)
            .child(service_card)
            .into_any_element()
    }

    fn render_appearance(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.config.theme;
        let cards = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_4()
            .children(ThemeName::ALL.into_iter().map(|name| {
                let palette = name.palette();
                let active = name == selected;
                div()
                    .id(("theme", name as usize))
                    .w(px(230.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(if active { rgb(theme.accent) } else { rgb(theme.border) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_theme(name, cx)))
                    .child(
                        div()
                            .h(px(84.))
                            .rounded_lg()
                            .bg(rgb(palette.bg))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap_2()
                            .px_4()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(28.))
                                            .h(px(28.))
                                            .rounded_md()
                                            .bg(rgb(palette.accent)),
                                    )
                                    .child(
                                        div()
                                            .w(px(28.))
                                            .h(px(28.))
                                            .rounded_md()
                                            .bg(rgb(palette.surface))
                                            .border_1()
                                            .border_color(rgb(palette.border)),
                                    )
                                    .child(
                                        div()
                                            .w(px(28.))
                                            .h(px(28.))
                                            .rounded_md()
                                            .bg(rgb(palette.surface_alt)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.text))
                                    .child(match name {
                                        ThemeName::Green => "1 我就  2 玩家  3 王佳",
                                        ThemeName::Red => "1 我就  2 玩家  3 王佳",
                                        ThemeName::Silver => "1 我就  2 玩家  3 王佳",
                                        ThemeName::Black => "1 我就  2 玩家  3 王佳",
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme.text))
                                            .child(name.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme.muted))
                                            .child(match name {
                                                ThemeName::Green => "清新自然",
                                                ThemeName::Red => "温暖醒目",
                                                ThemeName::Silver => "克制冷静",
                                                ThemeName::Black => "深色护眼",
                                            }),
                                    ),
                            )
                            .when(active, |row| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .bg(rgb(theme.accent))
                                        .text_size(px(10.))
                                        .text_color(rgb(theme.accent_ink))
                                        .child("当前"),
                                )
                            }),
                    )
                    .into_any_element()
            }));

        let preview = card(theme)
            .child(section_title("候选栏预览", theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .mr_3()
                            .text_size(px(12.))
                            .text_color(rgb(theme.muted))
                            .child("候选"),
                    )
                    .children(
                        ["我就", "玩家", "王佳", "忘记", "我家", "文件"]
                            .into_iter()
                            .enumerate()
                            .map(|(index, word)| {
                                div()
                                    .px_3()
                                    .py_1p5()
                                    .rounded_md()
                                    .text_size(px(14.))
                                    .when(index == 0, |chip| {
                                        chip.bg(rgb(theme.accent))
                                            .text_color(rgb(theme.accent_ink))
                                    })
                                    .when(index != 0, |chip| {
                                        chip.text_color(rgb(theme.text))
                                    })
                                    .child(format!("{} {}", index + 1, word))
                            }),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(cards)
            .child(preview)
            .into_any_element()
    }

    fn render_hotkeys(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = rgb(theme.text);
        let muted = rgb(theme.muted);
        let capturing = self.hotkey_capturing;
        let key_label = if capturing {
            format_modifiers_only(self.hotkey_capture_mods)
                .map(|combo| format!("{combo}…"))
                .unwrap_or_else(|| "请按下组合键…".to_string())
        } else {
            self.config.hotkeys.voice_input.clone()
        };
        let hint = if capturing {
            self.hotkey_capture_error
                .clone()
                .unwrap_or_else(|| "按住修饰键或组合键后松开自动保存，Esc 取消".to_string())
        } else {
            "全局语音快捷键：按住说话、松开识别。点击右侧按键后按下新的组合键即可自动保存。"
                .to_string()
        };
        card(theme)
            .child(section_title("快捷键", theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .py_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(text)
                                    .child("语音输入"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(hint),
                            ),
                    )
                    .child(
                        div()
                            .id("hotkey-capture-button")
                            .px_3()
                            .py_1p5()
                            .rounded_md()
                            .bg(rgb(if capturing { theme.selection } else { theme.bg }))
                            .border_1()
                            .border_color(rgb(if capturing {
                                theme.accent
                            } else {
                                theme.border
                            }))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if capturing {
                                rgb(theme.accent)
                            } else {
                                text
                            })
                            .child(key_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.begin_hotkey_capture(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_dictionary(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = rgb(theme.text);
        let muted = rgb(theme.muted);
        let user_model = UserModel::load(&Config::user_model_path());
        let entries = dict::dictionary().len();
        let phrases = dict::dictionary()
            .entries
            .iter()
            .filter(|entry| entry.syllable_count > 1)
            .count();

        let stats = div()
            .flex()
            .flex_row()
            .gap_4()
            .child(stat_card("内置词条", entries, "离线词库", theme))
            .child(stat_card("多字词语", phrases, "词语与短语", theme))
            .child(stat_card("已学习词", user_model.len(), "用户词频", theme));

        let samples = card(theme)
            .child(section_title("输入示例", theme))
            .children(
                [
                    ("全拼", "women", "我们"),
                    ("简拼", "wj", "我就 · 玩家 · 我家 · 文件"),
                    ("分音节", "xi'an", "西安"),
                    ("补全", "wom", "我们"),
                ]
                .into_iter()
                .map(|(kind, input, result)| {
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_4()
                        .py_1()
                        .child(
                            div()
                                .w(px(58.))
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(kind),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme.accent))
                                .child(input),
                        )
                        .child(div().text_size(px(13.)).text_color(text).child(result))
                }),
            );

        let actions = card(theme)
            .child(section_title("用户词频", theme))
            .child(if self.confirm_clear_user_model {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(theme.danger))
                            .whitespace_normal()
                            .child("确认清空全部用户词频？此操作会删除所有已学习的偏好词，且无法恢复。"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                action_button("confirm-clear-cancel", "取消", false, theme)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_clear_user_model(cx)
                                    })),
                            )
                            .child(
                                action_button("confirm-clear-ok", "确认清空", false, theme)
                                    .bg(rgb(theme.danger))
                                    .text_color(rgb(theme.accent_ink))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_user_model(cx)
                                    })),
                            ),
                    )
            } else {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(format!("已记录 {} 个偏好词", user_model.len())),
                    )
                    .child(
                        div()
                            .id("clear-user-model")
                            .px_4()
                            .py_1p5()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(theme.border))
                            .text_size(px(12.))
                            .text_color(text)
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(theme.bg)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_clear_user_model = true;
                                cx.notify();
                            }))
                            .child("清空用户词频"),
                    )
            });

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(stats)
            .child(samples)
            .child(actions)
            .into_any_element()
    }

    fn render_about(&self, theme: &Theme) -> AnyElement {
        let text = rgb(theme.text);
        let muted = rgb(theme.muted);
        card(theme)
            .items_center()
            .py_8()
            .gap_4()
            .child(
                div()
                    .w(px(84.))
                    .h(px(84.))
                    .rounded_lg()
                    .bg(rgb(theme.accent))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(theme.accent_ink))
                    .text_size(px(52.))
                    .font_weight(FontWeight::BOLD)
                    .child("Z"),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text)
                    .child("Zim 输入法"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("版本 0.1.0 · MIT 许可证"),
            )
            .child(
                div()
                    .max_w(px(520.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("· 轻量拼音输入法，主窗口用于设置与试打。")
                    .child("· 支持全拼、简拼、分音节与用户词频。")
                    .child("· 支持中文标点自动转换与符号补全。")
                    .child("· 提供青绿、朱红、银白、墨黑四套主题。")
                    .child("· 词库数据来自开源项目，采用 MIT 许可证。"),
            )
            .into_any_element()
    }
}

fn format_duration(secs: f32) -> String {
    let total = secs.max(0.0).round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn action_button(
    id: &'static str,
    label: impl Into<String>,
    primary: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    let hover_bg = if primary {
        rgb(theme.accent_hover)
    } else {
        rgb(theme.bg)
    };
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded_lg()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .when(primary, |button| {
            button
                .bg(rgb(theme.accent))
                .text_color(rgb(theme.accent_ink))
        })
        .when(!primary, |button| {
            button
                .bg(rgb(theme.surface))
                .border_1()
                .border_color(rgb(theme.border))
                .text_color(rgb(theme.text))
        })
        .hover(move |style| style.bg(hover_bg))
        .child(label)
}

fn step_button(label: &str, id: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(26.))
        .h(px(26.))
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.surface))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(14.))
        .text_color(rgb(theme.text))
        .hover(|style| style.bg(rgb(theme.bg)))
        .child(label.to_owned())
}

fn format_modifiers_only(mods: Modifiers) -> Option<String> {
    let mut parts = Vec::new();
    if mods.control {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.platform {
        parts.push("Win");
    }
    if parts.len() < 2 {
        return None;
    }
    parse_hotkey(&parts.join("+")).map(|spec| spec.display())
}

fn capture_key_token(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let lower = key.to_ascii_lowercase();
    let token = match lower.as_str() {
        "space" => "Space".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "escape" | "esc" => "Esc".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" | "del" => "Delete".to_string(),
        "insert" | "ins" => "Insert".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" | "prior" => "PageUp".to_string(),
        "pagedown" | "next" => "PageDown".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        "minus" => "-".to_string(),
        "equal" | "equals" => "=".to_string(),
        "comma" => ",".to_string(),
        "period" => ".".to_string(),
        "slash" => "/".to_string(),
        "semicolon" => ";".to_string(),
        "quote" => "'".to_string(),
        "bracketleft" => "[".to_string(),
        "bracketright" => "]".to_string(),
        "backslash" => "\\".to_string(),
        "backquote" => "`".to_string(),
        _ if lower.starts_with('f')
            && lower.len() > 1
            && lower[1..].parse::<u8>().is_ok() =>
        {
            lower.to_ascii_uppercase()
        }
        _ if key.chars().count() == 1 => {
            let c = key.chars().next()?;
            if c == '+' {
                return None;
            }
            c.to_ascii_uppercase().to_string()
        }
        _ => return None,
    };
    Some(token)
}

fn format_key_combo(mods: Modifiers, key: &str) -> Option<String> {
    let token = capture_key_token(key)?;
    let mut parts = Vec::new();
    if mods.control {
        parts.push("Ctrl".to_string());
    }
    if mods.alt {
        parts.push("Alt".to_string());
    }
    if mods.shift {
        parts.push("Shift".to_string());
    }
    if mods.platform {
        parts.push("Win".to_string());
    }
    parts.push(token);
    parse_hotkey(&parts.join("+")).map(|spec| spec.display())
}

fn stat_card(label: &str, value: usize, hint: &str, theme: &Theme) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .gap_1()
        .px_5()
        .py_4()
        .rounded_lg()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.border))
        .child(div().text_size(px(11.)).text_color(rgb(theme.muted)).child(label.to_owned()))
        .child(
            div()
                .text_size(px(26.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.text))
                .child(value.to_string()),
        )
        .child(div().text_size(px(11.)).text_color(rgb(theme.muted)).child(hint.to_owned()))
        .into_any_element()
}

fn main() {
    // Persist any future panic message to a log so a GUI crash is diagnosable.
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let path = Config::config_dir().join("desktop-panic.log");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{info}");
        }
    }));
    zim_core::dict::prewarm();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let initial_page = if args.iter().any(|a| a == "--voice") {
        Page::Voice
    } else if args.iter().any(|a| a == "--about") {
        Page::About
    } else {
        Page::Input
    };
    Application::new().run(move |cx: &mut App| {
        let field_context = Some("ZimTextField");
        cx.bind_keys([
            KeyBinding::new("backspace", text_field::Backspace, field_context),
            KeyBinding::new("delete", text_field::Delete, field_context),
            KeyBinding::new("left", text_field::Left, field_context),
            KeyBinding::new("right", text_field::Right, field_context),
            KeyBinding::new("shift-left", text_field::SelectLeft, field_context),
            KeyBinding::new("shift-right", text_field::SelectRight, field_context),
            KeyBinding::new("secondary-a", text_field::SelectAll, field_context),
            KeyBinding::new("home", text_field::Home, field_context),
            KeyBinding::new("end", text_field::End, field_context),
            KeyBinding::new("secondary-v", text_field::Paste, field_context),
            KeyBinding::new("secondary-c", text_field::Copy, field_context),
            KeyBinding::new("secondary-x", text_field::Cut, field_context),
        ]);
        let bounds = Bounds::centered(None, size(px(940.), px(680.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(780.), px(560.))),
                window_background: gpui::WindowBackgroundAppearance::Opaque,
                titlebar: Some(TitlebarOptions {
                    title: Some("Zim 输入法".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            |_window, cx| cx.new(|cx| ZimApp::new(cx, initial_page)),
        )
        .expect("failed to open Zim window");
    });
}
