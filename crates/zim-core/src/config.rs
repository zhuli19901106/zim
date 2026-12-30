//! Application configuration persisted as YAML under the user's config dir.

use crate::theme::ThemeName;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InputSchema {
    /// Full pinyin with abbreviation and mixed input support.
    #[default]
    Pinyin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LanguageMode {
    #[default]
    Chinese,
    English,
}

/// SiliconFlow's OpenAI-compatible API base used by Qwen3-ASR.
pub const QWEN_API_DEFAULT_ENDPOINT: &str = "https://api.siliconflow.cn/v1";
/// Default remote Qwen3-ASR model.
pub const QWEN_API_DEFAULT_MODEL: &str = "Qwen/Qwen3-ASR-0.6B";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceEngineKind {
    /// Embedded SenseVoiceSmall running locally on CPU through sherpa-onnx.
    #[default]
    #[serde(rename = "sense_voice", alias = "whisper_cpp", alias = "openai_compatible")]
    SenseVoice,
    /// Qwen3-ASR through an OpenAI-compatible HTTP API (SiliconFlow by default).
    QwenApi,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    pub enabled: bool,
    /// OpenAI-compatible chat completions endpoint (full URL or base ending in /v1).
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: String::new(),
            model: String::new(),
            api_key: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    pub enabled: bool,
    pub engine: VoiceEngineKind,
    /// Qwen3-ASR API base/full URL. Empty uses SiliconFlow; ignored by local SenseVoice.
    pub endpoint: String,
    /// Qwen3-ASR model id. Empty uses `Qwen/Qwen3-ASR-0.6B`; ignored by local SenseVoice.
    pub model: String,
    /// API key for the remote engine. Empty falls back to `SILICONFLOW_API_KEY`.
    pub api_key: String,
    /// `zh`, `en`, `yue`, `ja`, `ko`, or `auto`.
    pub language: String,
    /// Optional local SenseVoice model directory (or .onnx file) containing
    /// `model.int8.onnx` / `model.onnx` and `tokens.txt`.
    pub runtime_path: String,
    /// Apply lightweight rule-based transcript cleanup (fillers, repeats,
    /// spoken self-corrections, paragraph grouping).
    pub post_process: bool,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            engine: VoiceEngineKind::SenseVoice,
            endpoint: String::new(),
            model: String::new(),
            api_key: String::new(),
            language: "zh".into(),
            runtime_path: String::new(),
            post_process: true,
        }
    }
}

impl VoiceConfig {
    /// Effective HTTP endpoint for the remote Qwen3-ASR engine.
    pub fn resolved_endpoint(&self) -> String {
        let configured = self.endpoint.trim().trim_end_matches('/');
        if !configured.is_empty() {
            return configured.to_owned();
        }
        if let Ok(env) = std::env::var("SILICONFLOW_BASE_URL") {
            let env = env.trim().trim_end_matches('/');
            if !env.is_empty() {
                return env.to_owned();
            }
        }
        QWEN_API_DEFAULT_ENDPOINT.to_owned()
    }

    /// Effective model id for the remote Qwen3-ASR engine.
    pub fn resolved_model(&self) -> String {
        let configured = self.model.trim();
        if configured.is_empty() {
            QWEN_API_DEFAULT_MODEL.to_owned()
        } else {
            configured.to_owned()
        }
    }

    /// Effective API key for the remote engine (config first, then env).
    pub fn resolved_api_key(&self) -> String {
        let configured = self.api_key.trim();
        if !configured.is_empty() {
            return configured.to_owned();
        }
        std::env::var("SILICONFLOW_API_KEY")
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    }

    pub fn is_local(&self) -> bool {
        self.engine == VoiceEngineKind::SenseVoice
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    /// The only global hotkey: hold Shift+Win to talk.
    pub voice_input: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            voice_input: "Shift+Win".into(),
        }
    }
}

/// Parsed push-to-talk hotkey. `key == None` means a modifiers-only chord
/// such as Shift+Win; otherwise it is a Windows virtual-key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: Option<u16>,
}

impl HotkeySpec {
    pub fn modifier_count(&self) -> u8 {
        self.ctrl as u8 + self.alt as u8 + self.shift as u8 + self.win as u8
    }

    pub fn is_valid(&self) -> bool {
        let modifiers = self.modifier_count();
        match self.key {
            Some(_) => modifiers >= 1,
            None => modifiers >= 2,
        }
    }

    /// True when every required modifier (and optional main key) is down.
    /// `down` is supplied by the caller (GetAsyncKeyState in the hosts, a
    /// tracked key set in the low-level hook).
    pub fn matches_down(&self, mut down: impl FnMut(u16) -> bool) -> bool {
        let any = |keys: &[u16], down: &mut dyn FnMut(u16) -> bool| keys.iter().any(|k| down(*k));
        if self.ctrl && !any(&[0x11, 0xA2, 0xA3], &mut down) {
            return false;
        }
        if self.alt && !any(&[0x12, 0xA4, 0xA5], &mut down) {
            return false;
        }
        if self.shift && !any(&[0x10, 0xA0, 0xA1], &mut down) {
            return false;
        }
        if self.win && !any(&[0x5B, 0x5C], &mut down) {
            return false;
        }
        if let Some(key) = self.key {
            if !down(key) {
                return false;
            }
        }
        true
    }

    pub fn involves_vk(&self, vk: u16) -> bool {
        let modifier = match vk {
            0x10 | 0xA0 | 0xA1 => self.shift,
            0x11 | 0xA2 | 0xA3 => self.ctrl,
            0x12 | 0xA4 | 0xA5 => self.alt,
            0x5B | 0x5C => self.win,
            _ => false,
        };
        modifier || self.key == Some(vk)
    }

    pub fn display(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        if let Some(vk) = self.key {
            parts.push(hotkey_key_label(vk));
        }
        parts.join("+")
    }
}

fn hotkey_key_label(vk: u16) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk as u32)
            .map(|c| c.to_string())
            .unwrap_or_default(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x1B => "Esc".into(),
        0x08 => "Backspace".into(),
        0x2E => "Delete".into(),
        0x2D => "Insert".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x26 => "Up".into(),
        0x28 => "Down".into(),
        0x25 => "Left".into(),
        0x27 => "Right".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xDC => "\\".into(),
        0xBA => ";".into(),
        0xDE => "'".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        _ => format!("VK{vk:02X}"),
    }
}

fn parse_hotkey_key(token: &str) -> Option<u16> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if token.chars().count() == 1 {
        let c = token.chars().next()?.to_ascii_uppercase();
        return match c {
            'A'..='Z' | '0'..='9' => Some(c as u16),
            '-' => Some(0xBD),
            '=' => Some(0xBB),
            '[' => Some(0xDB),
            ']' => Some(0xDD),
            '\\' => Some(0xDC),
            ';' => Some(0xBA),
            '\'' => Some(0xDE),
            ',' => Some(0xBC),
            '.' => Some(0xBE),
            '/' => Some(0xBF),
            '`' => Some(0xC0),
            _ => None,
        };
    }
    let upper = token.to_ascii_uppercase();
    if let Some(number) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        if (1..=24).contains(&number) {
            return Some(0x70 + number - 1);
        }
    }
    match upper.as_str() {
        "SPACE" => Some(0x20),
        "ENTER" | "RETURN" => Some(0x0D),
        "TAB" => Some(0x09),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" | "BACK" => Some(0x08),
        "DELETE" | "DEL" => Some(0x2E),
        "INSERT" | "INS" => Some(0x2D),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PRIOR" => Some(0x21),
        "PAGEDOWN" | "NEXT" => Some(0x22),
        "UP" => Some(0x26),
        "DOWN" => Some(0x28),
        "LEFT" => Some(0x25),
        "RIGHT" => Some(0x27),
        "MINUS" => Some(0xBD),
        "EQUALS" | "EQUAL" => Some(0xBB),
        "COMMA" => Some(0xBC),
        "PERIOD" => Some(0xBE),
        "SLASH" => Some(0xBF),
        "SEMICOLON" => Some(0xBA),
        "QUOTE" => Some(0xDE),
        "BRACKETLEFT" => Some(0xDB),
        "BRACKETRIGHT" => Some(0xDD),
        "BACKSLASH" => Some(0xDC),
        "BACKQUOTE" => Some(0xC0),
        _ => None,
    }
}

/// Parse a hotkey string such as `Shift+Win`, `Ctrl+Alt+Space` or `Alt+F2`.
/// Returns None for malformed or unsafe single-key combinations.
pub fn parse_hotkey(text: &str) -> Option<HotkeySpec> {
    let tokens: Vec<&str> = text
        .split('+')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut spec = HotkeySpec::default();
    for (index, token) in tokens.iter().enumerate() {
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => spec.ctrl = true,
            "alt" | "option" => spec.alt = true,
            "shift" => spec.shift = true,
            "win" | "windows" | "super" | "meta" | "cmd" => spec.win = true,
            _ => {
                if index + 1 != tokens.len() || spec.key.is_some() {
                    return None;
                }
                spec.key = Some(parse_hotkey_key(token)?);
            }
        }
    }
    spec.is_valid().then_some(spec)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema: InputSchema,
    pub language: LanguageMode,
    pub theme: ThemeName,
    /// 数字与符号自动转换: 12:00 etc.
    pub symbol_auto_convert: bool,
    /// 符号自动补全: （） [] “” etc.
    pub symbol_auto_pair: bool,
    pub candidate_page_size: usize,
    pub use_user_model: bool,
    pub full_width: bool,
    pub fuzzy_pinyin: bool,
    pub typo_tolerance: bool,
    pub floating_toolbar: bool,
    pub voice: VoiceConfig,
    pub llm: LlmConfig,
    pub hotkeys: HotkeyConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: InputSchema::Pinyin,
            language: LanguageMode::Chinese,
            theme: ThemeName::Green,
            symbol_auto_convert: true,
            symbol_auto_pair: true,
            candidate_page_size: 9,
            use_user_model: true,
            full_width: false,
            fuzzy_pinyin: true,
            typo_tolerance: true,
            floating_toolbar: true,
            voice: VoiceConfig::default(),
            llm: LlmConfig::default(),
            hotkeys: HotkeyConfig::default(),
        }
    }
}

impl Config {
    /// Config directory: `%ZIM_CONFIG_DIR%` or `%APPDATA%\zim`.
    pub fn config_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("ZIM_CONFIG_DIR").filter(|v| !v.is_empty()) {
            return PathBuf::from(dir);
        }
        #[cfg(windows)]
        let base = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
            .unwrap_or_else(|| PathBuf::from("."));
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("zim")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.yaml")
    }

    /// Modification timestamp of the config file, used by input method
    /// instances to apply changes immediately.
    pub fn modified_stamp() -> Option<std::time::SystemTime> {
        fs::metadata(Self::config_path())
            .ok()
            .and_then(|meta| meta.modified().ok())
    }

    pub fn user_model_path() -> PathBuf {
        Self::config_dir().join("user_model.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_yaml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_yaml::to_string(self).map_err(|e| e.to_string())?;
        fs::write(path, text).map_err(|e| e.to_string())
    }

    pub fn normalized(mut self) -> Self {
        self.candidate_page_size = self.candidate_page_size.clamp(3, 9);
        self.hotkeys.voice_input = match parse_hotkey(&self.hotkeys.voice_input) {
            Some(spec) => spec.display(),
            None => "Shift+Win".into(),
        };
        // Drop leftover whisper.cpp settings when the config predates SenseVoice.
        let endpoint = self.voice.endpoint.trim();
        let legacy_endpoint = endpoint.is_empty()
            || endpoint.starts_with("http://127.0.0.1:8178")
            || endpoint.starts_with("http://localhost:8178");
        let model = self.voice.model.trim();
        let legacy_model = matches!(model, "" | "base" | "whisper-1");
        if legacy_endpoint && legacy_model {
            self.voice.endpoint.clear();
            self.voice.model.clear();
        }
        if self.voice.language.trim().is_empty() {
            self.voice.language = "zh".into();
        }
        if self.voice.engine == VoiceEngineKind::QwenApi {
            if self.voice.endpoint.trim().is_empty() {
                self.voice.endpoint = QWEN_API_DEFAULT_ENDPOINT.into();
            }
            if self.voice.model.trim().is_empty() {
                self.voice.model = QWEN_API_DEFAULT_MODEL.into();
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let cfg = Config::default();
        cfg.save_to(&path).unwrap();
        let loaded = Config::load_from(&path);
        assert_eq!(cfg, loaded);
        assert_eq!(loaded.theme, ThemeName::Green);
        assert_eq!(loaded.hotkeys.voice_input, "Shift+Win");
    }

    #[test]
    fn partial_yaml_uses_missing_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        fs::write(&path, "theme: black\ncandidate_page_size: 99\n").unwrap();
        let loaded = Config::load_from(&path).normalized();
        assert_eq!(loaded.theme, ThemeName::Black);
        assert_eq!(loaded.candidate_page_size, 9);
        assert_eq!(loaded.voice.language, "zh");
    }

    #[test]
    fn missing_file_falls_back_to_defaults() {
        let loaded = Config::load_from(Path::new("definitely-missing-file.yaml"));
        assert_eq!(loaded, Config::default());
        assert_eq!(loaded.voice.engine, VoiceEngineKind::SenseVoice);
    }

    #[test]
    fn legacy_whisper_config_migrates_to_sense_voice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        fs::write(
            &path,
            "language: english\ntheme: black\nvoice:\n  engine: whisper_cpp\n  endpoint: http://127.0.0.1:8178\n  model: base\n  auto_polish: false\n  post_process: false\nhotkeys:\n  voice_input: Alt+Win\n",
        )
        .unwrap();
        let loaded = Config::load_from(&path).normalized();
        assert_eq!(loaded.theme, ThemeName::Black);
        assert_eq!(loaded.language, LanguageMode::English);
        assert_eq!(loaded.voice.engine, VoiceEngineKind::SenseVoice);
        assert!(loaded.voice.endpoint.is_empty());
        assert!(loaded.voice.model.is_empty());
        assert!(!loaded.voice.post_process);
        assert_eq!(loaded.hotkeys.voice_input, "Alt+Win");
    }

    #[test]
    fn parses_and_canonicalizes_hotkeys() {
        let shift_win = parse_hotkey("Shift+Win").unwrap();
        assert!(shift_win.shift && shift_win.win && shift_win.key.is_none());
        assert_eq!(shift_win.display(), "Shift+Win");
        let combo = parse_hotkey("ctrl+alt+space").unwrap();
        assert_eq!(combo.display(), "Ctrl+Alt+Space");
        assert_eq!(combo.key, Some(0x20));
        let fkey = parse_hotkey("Alt+F2").unwrap();
        assert_eq!(fkey.display(), "Alt+F2");
        assert!(parse_hotkey("A").is_none());
        assert!(parse_hotkey("Shift").is_none());
        assert!(parse_hotkey("").is_none());
    }

    #[test]
    fn qwen_api_fills_siliconflow_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        fs::write(&path, "voice:\n  engine: qwen_api\n  language: zh\n").unwrap();
        let loaded = Config::load_from(&path).normalized();
        assert_eq!(loaded.voice.engine, VoiceEngineKind::QwenApi);
        assert_eq!(loaded.voice.resolved_endpoint(), QWEN_API_DEFAULT_ENDPOINT);
        assert_eq!(loaded.voice.resolved_model(), QWEN_API_DEFAULT_MODEL);
        // Round-trips and keeps the legacy alias out of new files.
        loaded.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("qwen_api"));
        assert_eq!(Config::load_from(&path).voice.engine, VoiceEngineKind::QwenApi);
    }
}
