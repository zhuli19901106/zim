//! Voice recording history stored locally under `%APPDATA%\zim\voice`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use zim_core::config::Config;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceSession {
    pub id: String,
    pub title: String,
    pub created_at: u64,
    pub duration_secs: f32,
    pub audio_file: String,
    #[serde(default)]
    pub transcript: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VoiceStore {
    #[serde(default)]
    pub sessions: Vec<VoiceSession>,
}

impl VoiceStore {
    pub fn dir() -> PathBuf {
        Config::config_dir().join("voice")
    }

    pub fn audio_dir() -> PathBuf {
        Self::dir().join("audio")
    }

    pub fn index_path() -> PathBuf {
        Self::dir().join("sessions.json")
    }

    pub fn load() -> Self {
        fs::read_to_string(Self::index_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = Self::dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(Self::index_path(), text).map_err(|e| e.to_string())
    }

    /// Persist the WAV first (so recordings are never lost) and create a
    /// pending session entry; the transcript is filled in after recognition.
    pub fn add_recording(&mut self, wav: &[u8], duration_secs: f32) -> Result<VoiceSession, String> {
        fs::create_dir_all(Self::audio_dir()).map_err(|e| e.to_string())?;
        let created_at = now_secs();
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let id = format!("v{millis}");
        let audio_file = format!("{id}.wav");
        fs::write(Self::audio_dir().join(&audio_file), wav).map_err(|e| e.to_string())?;
        let title = format!("录音 {}", self.sessions.len() + 1);
        let session = VoiceSession {
            id,
            title,
            created_at,
            duration_secs,
            audio_file,
            transcript: String::new(),
            summary: String::new(),
            status: "正在转写".into(),
        };
        self.sessions.insert(0, session.clone());
        self.save()?;
        Ok(session)
    }

    pub fn session_mut(&mut self, id: &str) -> Option<&mut VoiceSession> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        if let Some(pos) = self.sessions.iter().position(|s| s.id == id) {
            let session = self.sessions.remove(pos);
            let path = Self::audio_dir().join(&session.audio_file);
            let _ = fs::remove_file(path);
            self.save()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_roundtrip_with_custom_config_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("ZIM_CONFIG_DIR", dir.path());
        let mut store = VoiceStore::load();
        let session = store.add_recording(b"RIFFfake-wav", 1.5).unwrap();
        assert!(VoiceStore::audio_dir().join(&session.audio_file).is_file());
        let mut loaded = VoiceStore::load();
        assert_eq!(loaded.sessions.len(), 1);
        loaded.session_mut(&session.id).unwrap().transcript = "测试内容".into();
        loaded.save().unwrap();
        let reloaded = VoiceStore::load();
        assert_eq!(reloaded.sessions[0].transcript, "测试内容");
        std::env::remove_var("ZIM_CONFIG_DIR");
    }
}
