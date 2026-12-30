//! Local adaptive model: learns from committed words, candidate choices,
//! corrections and word-to-word transitions. All data stays on this computer.

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const HALF_LIFE_SECS: f64 = 30.0 * 24.0 * 3600.0;
/// Local/burst preference decays much faster than the long-term word count,
/// so a word used repeatedly right now gets a strong immediate promotion.
const LOCAL_HALF_LIFE_SECS: f64 = 12.0 * 3600.0;
const RECENT_LIMIT: usize = 16;
const HISTORY_LIMIT: usize = 500;
const CORRECTION_LIMIT: usize = 300;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct AsyncSaver {
    pending: Mutex<Option<(PathBuf, String)>>,
    signal: Condvar,
}

/// One background writer per process. The input thread only serializes and
/// hands over the latest snapshot; disk I/O and antivirus scanning never sit
/// on the key-handling path. A newer snapshot replaces an older pending one.
static ASYNC_SAVER: Lazy<Option<Arc<AsyncSaver>>> = Lazy::new(|| {
    let saver = Arc::new(AsyncSaver {
        pending: Mutex::new(None),
        signal: Condvar::new(),
    });
    let worker = Arc::clone(&saver);
    let spawned = std::thread::Builder::new()
        .name("zim-user-model-save".into())
        .spawn(move || loop {
            let item = {
                let mut guard = match worker.pending.lock() {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
                loop {
                    if let Some(item) = guard.take() {
                        break item;
                    }
                    guard = match worker.signal.wait(guard) {
                        Ok(guard) => guard,
                        Err(_) => return,
                    };
                }
            };
            let _ = write_atomic(&item.0, &item.1);
        })
        .is_ok();
    spawned.then_some(saver)
});

fn write_atomic(path: &Path, data: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Include the process id: Notepad and Notepad++ each load their own TSF
    // DLL instance and must not race on the same temporary file.
    let stem = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("user_model.json");
    let temp = path.with_file_name(format!("{stem}.{}.tmp", std::process::id()));
    fs::write(&temp, data)?;
    match fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stat {
    pub count: u32,
    #[serde(default)]
    pub last_used: u64,
    /// Timestamps of the most recent uses (capped). Each occurrence decays
    /// independently so a quick burst is promoted strongly and then fades.
    #[serde(default)]
    pub recent: Vec<u64>,
}

impl Stat {
    fn bump(&mut self, now: u64) {
        self.count = self.count.saturating_add(1).min(1_000_000);
        self.last_used = now;
        self.recent.push(now);
        if self.recent.len() > RECENT_LIMIT {
            let excess = self.recent.len() - RECENT_LIMIT;
            self.recent.drain(0..excess);
        }
    }

    fn decayed(&self, now: u64) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        if self.last_used == 0 || now <= self.last_used {
            return f64::from(self.count);
        }
        let age = (now - self.last_used) as f64;
        f64::from(self.count) * 0.5_f64.powf(age / HALF_LIFE_SECS)
    }

    fn local_decayed(&self, now: u64) -> f64 {
        // Legacy counts without per-use timestamps only participate in the
        // slow long-term term; they must not look like a fresh burst.
        self.recent
            .iter()
            .map(|&stamp| {
                let age = now.saturating_sub(stamp) as f64;
                0.5_f64.powf(age / LOCAL_HALF_LIFE_SECS)
            })
            .sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    #[serde(default)]
    pub pinyin: String,
    pub text: String,
    #[serde(default)]
    pub rank: usize,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub prev: Option<String>,
    #[serde(default)]
    pub ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorrectionEntry {
    #[serde(default)]
    pub pinyin: String,
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    #[serde(default)]
    pub rank: usize,
    #[serde(default)]
    pub ts: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserModel {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub counts: HashMap<String, Stat>,
    /// Selections keyed by typing input (letters without apostrophes),
    /// e.g. `zheshi -> 这是`. Lets non-first candidate picks become preferences.
    #[serde(default)]
    pub pinyin_prefs: HashMap<String, HashMap<String, Stat>>,
    /// Learned word transitions keyed by the previous committed word.
    #[serde(default)]
    pub bigrams: HashMap<String, HashMap<String, Stat>>,
    #[serde(default)]
    pub history: VecDeque<HistoryEntry>,
    #[serde(default)]
    pub corrections: Vec<CorrectionEntry>,
}

#[derive(Debug, Deserialize)]
struct LegacyUserModel {
    #[serde(default)]
    counts: HashMap<String, u32>,
}

impl UserModel {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        if let Ok(mut model) = serde_json::from_str::<UserModel>(&raw) {
            model.version = 2;
            return model;
        }
        // Migrate v1 `{ "counts": { "word": 3 } }`.
        let Ok(legacy) = serde_json::from_str::<LegacyUserModel>(&raw) else {
            return Self::default();
        };
        let now = now_secs();
        let mut model = Self {
            version: 2,
            ..Self::default()
        };
        for (word, count) in legacy.counts {
            model.counts.insert(
                word,
                Stat {
                    count,
                    last_used: now,
                    recent: Vec::new(),
                },
            );
        }
        model
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let data = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        write_atomic(path, &data)
    }

    /// Serialize now and let a background thread write the file, returning
    /// immediately. Returns false if the snapshot could not be queued, in
    /// which case callers should fall back to [`Self::save`].
    pub fn save_async(&self, path: &Path) -> bool {
        let Ok(data) = serde_json::to_string_pretty(self) else {
            return false;
        };
        let Some(saver) = ASYNC_SAVER.as_ref() else {
            return false;
        };
        let Ok(mut guard) = saver.pending.lock() else {
            return false;
        };
        *guard = Some((path.to_path_buf(), data));
        saver.signal.notify_one();
        true
    }

    /// Legacy simple recording (kept for tests/older callers).
    pub fn record(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        let now = now_secs();
        self.counts.entry(word.to_owned()).or_default().bump(now);
    }

    /// Record a committed candidate together with its typing input, rank and
    /// previous word. Picking a non-first candidate counts as an implicit
    /// correction and strengthens that input -> word association.
    pub fn record_selection(
        &mut self,
        pinyin: &str,
        text: &str,
        rank: usize,
        from: Option<&str>,
        prev: Option<&str>,
        now: u64,
    ) {
        if text.is_empty() {
            return;
        }
        self.version = 2;
        self.counts.entry(text.to_owned()).or_default().bump(now);

        let key = normalize_input(pinyin);
        if !key.is_empty() {
            self.pinyin_prefs
                .entry(key.clone())
                .or_default()
                .entry(text.to_owned())
                .or_default()
                .bump(now);
        }
        if let Some(prev) = prev.filter(|p| !p.is_empty() && *p != text) {
            self.bigrams
                .entry(prev.to_owned())
                .or_default()
                .entry(text.to_owned())
                .or_default()
                .bump(now);
        }

        self.history.push_back(HistoryEntry {
            pinyin: key.clone(),
            text: text.to_owned(),
            rank,
            from: if rank > 0 {
                from.map(str::to_owned)
            } else {
                None
            },
            prev: prev.map(str::to_owned),
            ts: now,
        });
        if self.history.len() > HISTORY_LIMIT {
            self.history.pop_front();
        }

        if rank > 0 {
            self.corrections.push(CorrectionEntry {
                pinyin: key,
                from: from.map(str::to_owned),
                to: text.to_owned(),
                rank,
                ts: now,
            });
            if self.corrections.len() > CORRECTION_LIMIT {
                self.corrections.remove(0);
            }
        }
    }

    /// Explicit correction (e.g. editing a committed word in the history UI).
    pub fn record_correction(
        &mut self,
        pinyin: &str,
        from: Option<&str>,
        to: &str,
        now: u64,
    ) {
        if to.is_empty() {
            return;
        }
        self.version = 2;
        self.counts.entry(to.to_owned()).or_default().bump(now);
        let key = normalize_input(pinyin);
        if !key.is_empty() {
            self.pinyin_prefs
                .entry(key.clone())
                .or_default()
                .entry(to.to_owned())
                .or_default()
                .bump(now);
        }
        self.corrections.push(CorrectionEntry {
            pinyin: key,
            from: from.map(str::to_owned),
            to: to.to_owned(),
            rank: 0,
            ts: now,
        });
        if self.corrections.len() > CORRECTION_LIMIT {
            self.corrections.remove(0);
        }
    }

    pub fn count(&self, word: &str) -> u32 {
        self.counts.get(word).map(|s| s.count).unwrap_or(0)
    }

    pub fn boost(&self, word: &str, per_use: u64) -> u64 {
        u64::from(self.count(word)).saturating_mul(per_use)
    }

    pub fn decayed_count(&self, word: &str, now: u64) -> f64 {
        self.counts
            .get(word)
            .map(|s| s.decayed(now))
            .unwrap_or(0.0)
    }

    pub fn local_decayed_count(&self, word: &str, now: u64) -> f64 {
        self.counts
            .get(word)
            .map(|s| s.local_decayed(now))
            .unwrap_or(0.0)
    }

    /// Log-scale unigram boost used by the ranking engine: long-term history
    /// plus a fast-decaying local burst component.
    pub fn word_boost(&self, word: &str, now: u64) -> f64 {
        let long = self.decayed_count(word, now);
        let local = self.local_decayed_count(word, now);
        0.8 * (1.0 + long).ln() + 1.8 * (1.0 + 2.0 * local).ln()
    }

    /// Boost for choosing `word` for this exact typing input before. The local
    /// burst term is deliberately large so a just-picked name/proper noun
    /// jumps to the front immediately, then fades over hours.
    pub fn pinyin_boost(&self, pinyin: &str, word: &str, now: u64) -> f64 {
        let key = normalize_input(pinyin);
        let Some(stat) = self.pinyin_prefs.get(&key).and_then(|m| m.get(word)) else {
            return 0.0;
        };
        let long = stat.decayed(now);
        let local = stat.local_decayed(now);
        4.0 * (1.0 + long).ln() + 8.0 * (1.0 + 2.0 * local).ln()
    }

    /// Boost when `word` often follows `prev` in the user's own history.
    pub fn bigram_boost(&self, prev: &str, word: &str, now: u64) -> f64 {
        let Some(stat) = self.bigrams.get(prev).and_then(|m| m.get(word)) else {
            return 0.0;
        };
        let long = stat.decayed(now);
        let local = stat.local_decayed(now);
        1.2 * (1.0 + long).ln() + 2.0 * (1.0 + 2.0 * local).ln()
    }

    /// Previously chosen strings for this exact typing input, strongest local
    /// priority first. Used to inject learned names/phrases that are not in
    /// the bundled dictionary.
    pub fn learned_preferences(&self, pinyin: &str, now: u64) -> Vec<String> {
        let key = normalize_input(pinyin);
        let Some(map) = self.pinyin_prefs.get(&key) else {
            return Vec::new();
        };
        let mut list: Vec<(&String, f64)> = map
            .iter()
            .map(|(word, stat)| (word, stat.decayed(now) + stat.local_decayed(now)))
            .filter(|(_, score)| *score > 0.0)
            .collect();
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
        list.into_iter()
            .take(16)
            .map(|(word, _)| word.clone())
            .collect()
    }

    /// User-learned next-word predictions, strongest first.
    pub fn predictions(&self, prev: &str, limit: usize, now: u64) -> Vec<String> {
        let Some(map) = self.bigrams.get(prev) else {
            return Vec::new();
        };
        let mut list: Vec<(&String, f64)> = map
            .iter()
            .map(|(word, stat)| (word, stat.decayed(now)))
            .filter(|(_, value)| *value > 0.0)
            .collect();
        list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        list.into_iter().take(limit).map(|(w, _)| w.clone()).collect()
    }

    pub fn len(&self) -> usize {
        self.counts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self {
            version: 2,
            ..Self::default()
        };
    }

    pub fn words(&self) -> impl Iterator<Item = (&str, u32)> {
        self.counts.iter().map(|(k, v)| (k.as_str(), v.count))
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn corrections_len(&self) -> usize {
        self.corrections.len()
    }
}

fn normalize_input(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_boost_and_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user_model.json");
        let mut model = UserModel::load(&path);
        assert!(model.is_empty());
        model.record("我们");
        model.record("我们");
        assert_eq!(model.count("我们"), 2);
        assert_eq!(model.boost("我们", 100), 200);
        model.save(&path).unwrap();
        let loaded = UserModel::load(&path);
        assert_eq!(loaded.count("我们"), 2);
        assert_eq!(loaded.len(), 1);
    }

    #[test]
    fn selection_learning_records_preferences_bigrams_and_corrections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user_model.json");
        let now = 1_700_000_000;
        let mut model = UserModel::load(&path);
        assert_eq!(model.pinyin_boost("zheshi", "这时", now), 0.0);
        model.record_selection("zheshi", "这是", 0, None, None, now);
        model.record_selection("zheshi", "这时", 1, Some("这是"), Some("我们"), now);
        model.record_selection("zheshi", "这时", 1, Some("这是"), Some("我们"), now);

        assert!(model.pinyin_boost("zheshi", "这时", now) > 0.0);
        assert!(model.pinyin_boost("zheshi", "这时", now)
            > model.pinyin_boost("zheshi", "这是", now));
        assert_eq!(model.predictions("我们", 5, now), vec!["这时".to_string()]);
        assert_eq!(model.history_len(), 3);
        assert_eq!(model.corrections_len(), 2);

        model.save(&path).unwrap();
        let loaded = UserModel::load(&path);
        assert_eq!(loaded.history_len(), 3);
        assert!(loaded.pinyin_boost("zheshi", "这时", now) > 0.0);
        assert_eq!(loaded.predictions("我们", 5, now), vec!["这时".to_string()]);
    }

    #[test]
    fn explicit_correction_boosts_right_word() {
        let mut model = UserModel::default();
        let now = 1_700_000_000;
        model.record_correction("zheshi", Some("这时"), "这是", now);
        assert!(model.pinyin_boost("zheshi", "这是", now) > 0.0);
        assert_eq!(model.corrections_len(), 1);
    }

    #[test]
    fn old_learning_decays_over_time() {
        let mut model = UserModel::default();
        let now = 1_700_000_000;
        model.record_selection("women", "我们", 0, None, None, now);
        let fresh = model.word_boost("我们", now);
        let later = model.word_boost("我们", now + 90 * 24 * 3600);
        assert!(later < fresh, "old picks should matter less over time");
    }

    #[test]
    fn recent_repeated_pick_gets_strong_local_priority_then_fades() {
        let mut model = UserModel::default();
        let now = 1_700_000_000;
        model.record_selection("liuhuchen", "刘虎臣", 3, None, None, now);
        let first = model.pinyin_boost("liuhuchen", "刘虎臣", now);
        assert!(first > 10.0, "first pick should already be strongly promoted: {first}");
        model.record_selection("liuhuchen", "刘虎臣", 3, None, None, now + 1);
        model.record_selection("liuhuchen", "刘虎臣", 3, None, None, now + 2);
        let burst = model.pinyin_boost("liuhuchen", "刘虎臣", now + 2);
        assert!(burst > first * 1.4, "quick repeats should compound: {first} -> {burst}");
        let after_two_days = model.pinyin_boost("liuhuchen", "刘虎臣", now + 48 * 3600);
        assert!(after_two_days < burst, "local burst must decay");
        assert_eq!(
            model.learned_preferences("liuhuchen", now + 2),
            vec!["刘虎臣".to_string()]
        );
    }

    #[test]
    fn async_save_writes_latest_snapshot_without_blocking_caller() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user_model.json");
        let mut model = UserModel::default();
        model.record("我们");
        assert!(model.save_async(&path));
        for _ in 0..200 {
            if path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let loaded = UserModel::load(&path);
        assert_eq!(loaded.count("我们"), 1);
    }

    #[test]
    fn legacy_v1_file_is_migrated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user_model.json");
        fs::write(&path, r#"{"counts":{"我们":3}}"#).unwrap();
        let model = UserModel::load(&path);
        assert_eq!(model.count("我们"), 3);
        assert_eq!(model.version, 2);
    }
}
