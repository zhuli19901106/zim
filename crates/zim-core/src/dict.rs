//! Bundled dictionary loaded from `assets/dict/zim_dict.tsv`.
//!
//! Format: `word\tpinyin syllables separated by spaces\tweight`.

use once_cell::sync::Lazy;
use std::collections::{HashMap, HashSet};
use std::sync::Once;

const RAW: &str = include_str!("../../../assets/dict/zim_dict.tsv");

#[derive(Debug, Clone)]
pub struct Entry {
    pub word: String,
    /// Joined plain pinyin, e.g. `women`.
    pub full: String,
    /// One pinyin syllable per Han character.
    pub syllables: Vec<String>,
    /// First letter of each syllable.
    pub initials: String,
    pub weight: u64,
    pub syllable_count: usize,
}

#[derive(Debug)]
pub struct Dictionary {
    pub entries: Vec<Entry>,
    by_word: HashMap<String, usize>,
    /// Entry indices grouped by first pinyin letter (`a`..=`z`), weight-ordered.
    by_first: [Vec<usize>; 26],
    /// Entry indices grouped by exact syllable sequence, weight-ordered.
    by_pinyin: HashMap<String, Vec<usize>>,
    /// Entry indices grouped by joined full pinyin (for typo tolerance).
    by_full: HashMap<String, Vec<usize>>,
    /// Entry indices grouped by fuzzy-normalized syllable sequence.
    by_fuzzy: HashMap<String, Vec<usize>>,
    /// All complete pinyin syllables known to the dictionary.
    syllables: HashSet<String>,
}

/// Normalize one pinyin syllable for fuzzy matching:
/// flat/retroflex (z/zh, c/ch, s/sh), front/back nasals (an/ang, en/eng,
/// in/ing, ian/iang, uan/uang) and common initial confusions (n/l, f/h, r/l).
pub fn normalize_fuzzy_syllable(syllable: &str) -> String {
    let mut out = syllable.to_owned();
    for (from, to) in [
        ("zh", "z"),
        ("ch", "c"),
        ("sh", "s"),
        ("iang", "ian"),
        ("uang", "uan"),
        ("ang", "an"),
        ("eng", "en"),
        ("ing", "in"),
    ] {
        out = out.replace(from, to);
    }
    let mut chars: Vec<char> = out.chars().collect();
    if let Some(first) = chars.first_mut() {
        match *first {
            'n' | 'r' => *first = 'l',
            'f' => *first = 'h',
            _ => {}
        }
    }
    chars.into_iter().collect()
}

/// Fuzzy-normalize joined pinyin letters (used for query fallback).
pub fn normalize_fuzzy_pinyin(letters: &str) -> String {
    let mut out = letters.to_ascii_lowercase();
    for (from, to) in [
        ("zh", "z"),
        ("ch", "c"),
        ("sh", "s"),
        ("iang", "ian"),
        ("uang", "uan"),
        ("ang", "an"),
        ("eng", "en"),
        ("ing", "in"),
    ] {
        out = out.replace(from, to);
    }
    out
}

static DICT: Lazy<Dictionary> = Lazy::new(Dictionary::parse);

pub fn dictionary() -> &'static Dictionary {
    &DICT
}

/// Start parsing/indexing the bundled dictionary on a background thread so the
/// first Chinese keystroke does not pay the cold-start cost on the UI thread.
pub fn prewarm() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("zim-dict-prewarm".into())
            .spawn(|| {
                let _ = dictionary();
            });
    });
}

impl Dictionary {
    fn parse() -> Self {
        let mut entries = Vec::new();
        for line in RAW.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split('\t');
            let (Some(word), Some(pinyin), Some(weight)) = (cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            if word.is_empty() || pinyin.is_empty() {
                continue;
            }
            let syllables: Vec<String> = pinyin.split_whitespace().map(str::to_owned).collect();
            if syllables.is_empty() {
                continue;
            }
            let full: String = syllables.concat();
            let initials: String = syllables.iter().filter_map(|s| s.chars().next()).collect();
            let syllable_count = syllables.len();
            let weight = weight.parse::<u64>().unwrap_or(1);
            entries.push(Entry {
                word: word.to_owned(),
                full,
                syllables,
                initials,
                weight,
                syllable_count,
            });
        }
        // Heavy candidates first so early termination is meaningful.
        entries.sort_by(|a, b| b.weight.cmp(&a.weight));
        let mut by_word = HashMap::new();
        let mut by_first: [Vec<usize>; 26] = std::array::from_fn(|_| Vec::new());
        let mut by_pinyin: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_full: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_fuzzy: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, entry) in entries.iter().enumerate() {
            by_word.entry(entry.word.clone()).or_insert(i);
            if let Some(&b) = entry.initials.as_bytes().first() {
                if (b'a'..=b'z').contains(&b) {
                    by_first[(b - b'a') as usize].push(i);
                }
            }
            by_pinyin
                .entry(entry.syllables.join(" "))
                .or_default()
                .push(i);
            by_full.entry(entry.full.clone()).or_default().push(i);
            let fuzzy_key = entry
                .syllables
                .iter()
                .map(|s| normalize_fuzzy_syllable(s))
                .collect::<Vec<_>>()
                .join(" ");
            by_fuzzy.entry(fuzzy_key).or_default().push(i);
        }
        let mut syllables = HashSet::new();
        for entry in &entries {
            if entry.syllable_count == 1 {
                if let Some(syllable) = entry.syllables.first() {
                    syllables.insert(syllable.clone());
                }
            }
        }
        Self {
            entries,
            by_word,
            by_first,
            by_pinyin,
            by_full,
            by_fuzzy,
            syllables,
        }
    }

    /// Weight-ordered entry indices for an exact joined pinyin string.
    pub fn entries_for_full(&self, full: &str) -> &[usize] {
        self.by_full.get(full).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Weight-ordered entry indices for a fuzzy-normalized syllable sequence.
    pub fn entries_for_fuzzy(&self, key: &str) -> &[usize] {
        self.by_fuzzy.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Weight-ordered entry indices for an exact syllable sequence.
    pub fn entries_for_pinyin(&self, syllables: &[String]) -> &[usize] {
        self.by_pinyin
            .get(&syllables.join(" "))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn has_syllable(&self, syllable: &str) -> bool {
        self.syllables.contains(syllable)
    }

    pub fn is_syllable_prefix(&self, prefix: &str) -> bool {
        self.syllables.iter().any(|s| s.starts_with(prefix))
    }

    /// Most frequent single characters matching a syllable (exact) or a
    /// syllable prefix (when `exact` is false).
    pub fn chars_matching(&self, chunk: &str, exact: bool, limit: usize) -> Vec<(String, u64)> {
        let mut out = Vec::with_capacity(limit);
        for entry in &self.entries {
            if entry.syllable_count != 1 || entry.word.chars().count() != 1 {
                continue;
            }
            let syllable = &entry.syllables[0];
            let matches = if exact {
                syllable == chunk
            } else {
                syllable.starts_with(chunk)
            };
            if matches {
                out.push((entry.word.clone(), entry.weight.max(1)));
                if out.len() == limit {
                    break;
                }
            }
        }
        out
    }

    /// All single-character homophones for one complete syllable, in
    /// weight-descending order (used for the pageable first-character fallback).
    pub fn single_chars_for_syllable(&self, syllable: &str) -> Vec<(String, u64)> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.syllable_count == 1
                    && entry.word.chars().count() == 1
                    && entry.syllables.first().map(String::as_str) == Some(syllable)
            })
            .map(|entry| (entry.word.clone(), entry.weight.max(1)))
            .collect()
    }

    /// Weight-ordered entry indices whose first pinyin letter matches `letter`.
    pub fn entries_starting_with(&self, letter: u8) -> &[usize] {
        if (b'a'..=b'z').contains(&letter) {
            &self.by_first[(letter - b'a') as usize]
        } else {
            &[]
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, word: &str) -> Option<&Entry> {
        self.by_word.get(word).map(|&i| &self.entries[i])
    }

    /// All entries for a whole Chinese word (used for user corrections/tests).
    pub fn words_with_prefix(&self, prefix: &str, limit: usize) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| e.word.starts_with(prefix))
            .take(limit)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_dictionary_is_loaded() {
        let dict = dictionary();
        assert!(dict.len() > 40_000, "dictionary too small: {}", dict.len());
        let wo = dict.get("我们").expect("missing 我们");
        assert_eq!(wo.full, "women");
        assert_eq!(wo.syllables, vec!["wo", "men"]);
        assert_eq!(wo.initials, "wm");
        assert_eq!(dict.get("我").unwrap().full, "wo");
    }
}
