//! Candidate generation for full pinyin, pinyin abbreviation (简拼) and mixed input.

use crate::dict::{dictionary, Dictionary, Entry};
use crate::user_model::UserModel;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchQuality {
    /// Every chunk is a complete pinyin syllable (`women` -> 我们).
    Exact,
    /// Complete syllables followed by an unfinished final syllable (`wom`).
    Completion,
    /// At least one chunk is only a syllable initial (`wj` -> 我就).
    Abbreviation,
    /// A word assembled character by character from complete pinyin
    /// syllables (`women` -> 我门 / 握们 ...).
    Combined,
    /// Fuzzy pinyin or edit-distance-1 typo match (lower priority than exact).
    Fuzzy,
    /// The literal typed English/pinyin string, offered as a fallback so any
    /// arbitrary English string can be committed with Space.
    Raw,
}

impl MatchQuality {
    /// Additive log-probability bonus for the ranking model.
    fn bonus(self) -> f64 {
        match self {
            MatchQuality::Exact => 2.5,
            MatchQuality::Completion => 0.2,
            MatchQuality::Abbreviation => -0.5,
            MatchQuality::Combined => 0.0,
            MatchQuality::Fuzzy => 0.2,
            MatchQuality::Raw => 0.0,
        }
    }
}

/// Cohesion factors turn per-character frequencies into pseudo word
/// frequencies for candidates that are not corpus words.
const COMBINED_COHESION: f64 = 0.001;
const ACRONYM_COHESION: f64 = 0.03;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub pinyin: String,
    pub weight: u64,
    /// Natural log of the candidate's language-model weight, in 1/10,000 units.
    /// Kept separately from `weight` because composed phrases can have negative
    /// log scores that would otherwise collapse to the same clamped integer.
    pub log_prior: i64,
    pub quality: MatchQuality,
    pub score: u64,
    pub learned: bool,
    /// Pinyin still left to compose after committing this candidate. Set for
    /// partial long-input candidates (first word / first character): selecting
    /// "梁" from `liangwenfeng` commits 梁 and keeps `wenfeng` composing.
    pub remaining: Option<String>,
}

const LOG_UNIT: f64 = 10_000.0;
/// Scores are stored unsigned for the public API; this offset keeps them
/// ordered even when a composed phrase has a negative log score.
const SCORE_OFFSET: f64 = 50.0;

fn log_units(value: f64) -> i64 {
    (value * LOG_UNIT) as i64
}

#[derive(Debug, Clone)]
pub struct EngineSettings {
    pub page_size: usize,
    pub learned_boost: u64,
    pub use_user_model: bool,
    pub fuzzy_pinyin: bool,
    pub typo_tolerance: bool,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            page_size: 9,
            learned_boost: 4_000_000,
            use_user_model: true,
            fuzzy_pinyin: true,
            typo_tolerance: true,
        }
    }
}

pub struct PinyinEngine {
    settings: EngineSettings,
    user: UserModel,
    pub last_committed: Option<String>,
}

impl Default for PinyinEngine {
    fn default() -> Self {
        Self::new(EngineSettings::default())
    }
}

impl PinyinEngine {
    pub fn new(settings: EngineSettings) -> Self {
        Self {
            settings,
            user: UserModel::default(),
            last_committed: None,
        }
    }

    pub fn with_user_model(mut self, user: UserModel) -> Self {
        self.user = user;
        self
    }

    pub fn settings(&self) -> &EngineSettings {
        &self.settings
    }

    pub fn user_model(&self) -> &UserModel {
        &self.user
    }

    pub fn user_model_mut(&mut self) -> &mut UserModel {
        &mut self.user
    }

    /// Update engine settings at runtime (config hot reload).
    pub fn set_settings(&mut self, settings: EngineSettings) {
        self.settings = settings;
    }

    /// Query candidates for the current composition buffer.
    ///
    /// `input` is lowercase ASCII letters, optionally using `'` to mark syllable
    /// boundaries. Returns at most `limit` candidates (defaults to page size).
    pub fn candidates(&self, input: &str, limit: Option<usize>) -> Vec<Candidate> {
        let Some(query) = Query::parse(input) else {
            return Vec::new();
        };
        let limit = limit.unwrap_or(self.settings.page_size).max(1);
        let dict = dictionary();
        let mut scored: Vec<Candidate> = Vec::new();

        for &idx in dict.entries_starting_with(query.first) {
            let entry = &dict.entries[idx];
            let n = entry.syllable_count;
            if n > query.letters.len() {
                continue;
            }
            // Total syllable length must be at least the typed letter count.
            if entry.full.len() < query.letters.len() {
                continue;
            }
            let Some(quality) = query.match_entry(entry) else {
                continue;
            };
            scored.push(Candidate {
                text: entry.word.clone(),
                pinyin: entry.syllables.join("'"),
                weight: entry.weight,
                log_prior: log_units((entry.weight as f64 + 1.0).ln()),
                quality,
                score: 0,
                learned: false,
                remaining: None,
            });
        }
        let dictionary_hits = scored.len();
        let segmentations = query.segmentations(dict);
        let has_complete = segmentations
            .iter()
            .any(|(_, last_incomplete)| !*last_incomplete);

        let mut existing: HashSet<String> = scored.iter().map(|c| c.text.clone()).collect();

        // Abbreviation input like `wj` can also be assembled character by
        // character (`我` + `就` = `我就`) even when the bigram is not in the
        // corpus dictionary. Do not synthesize garbage phrases for arbitrary
        // letter strings that matched nothing in the dictionary.
        if dictionary_hits > 0 {
            if let Some(letters) = query.synthesizable_initials() {
                let mut synth = synthesize_initials(dict, &letters, &mut existing);
                scored.append(&mut synth);
            }
        }

        // Two-syllable inputs also get character-by-character combinations;
        // inputs of any longer length are composed from dictionary words and
        // single characters (e.g. 今天+天气+很好, 我们+一起+去+吃饭+吧)
        // rather than being cut off at a fixed syllable count.
        for (chunks, last_incomplete) in &segmentations {
            if chunks.len() == 2 {
                if let Some(pools) = char_pools(dict, chunks, *last_incomplete) {
                    let quality = if *last_incomplete {
                        MatchQuality::Completion
                    } else {
                        MatchQuality::Combined
                    };
                    let mut synth = synthesize_pools(
                        &pools,
                        &mut existing,
                        COMBINED_COHESION,
                        quality,
                        &chunks.join("'"),
                    );
                    scored.append(&mut synth);
                }
            } else if chunks.len() >= 3 {
                let mut synth =
                    phrase_candidates(dict, chunks, *last_incomplete, &mut existing);
                scored.append(&mut synth);
            }
        }
        // Mixed pinyin + literal chunks, e.g. `zhe'shi'shen'me'english`,
        // `zheshishenmeenglish` -> 这是什么english. Any non-pinyin chunk is
        // kept verbatim (language-agnostic literal content: it is "other",
        // not specifically English) instead of invalidating the whole input.
        let mut has_mixed = false;
        if let Some(chunks) = &query.fixed_chunks {
            if chunks.len() >= 2 {
                let pieces: Vec<ComposePiece> = chunks
                    .iter()
                    .enumerate()
                    .map(|(index, chunk)| {
                        if dict.has_syllable(chunk) {
                            ComposePiece {
                                text: chunk.clone(),
                                literal: false,
                                incomplete: false,
                            }
                        } else if index + 1 == chunks.len() && dict.is_syllable_prefix(chunk) {
                            ComposePiece {
                                text: chunk.clone(),
                                literal: false,
                                incomplete: true,
                            }
                        } else {
                            ComposePiece {
                                text: chunk.clone(),
                                literal: true,
                                incomplete: false,
                            }
                        }
                    })
                    .collect();
                let has_syllable = pieces.iter().any(|piece| !piece.literal);
                let has_literal = pieces.iter().any(|piece| piece.literal);
                if has_syllable && has_literal {
                    let mut synth = mixed_phrase_candidates(dict, &pieces, &mut existing);
                    has_mixed |= !synth.is_empty();
                    scored.append(&mut synth);
                }
            }
        } else if !has_complete {
            // No apostrophes typed: automatically find a valid pinyin prefix
            // (at least two syllables) and keep the rest verbatim.
            for pieces in auto_mixed_pieces(&query, dict) {
                let mut synth = mixed_phrase_candidates(dict, &pieces, &mut existing);
                has_mixed |= !synth.is_empty();
                scored.append(&mut synth);
            }
        }
        if scored.is_empty() {
            // Fallback for unusual multi-syllable input: character-by-character
            // combinations (and dictionary-word groups for longer input).
            for (chunks, last_incomplete) in &segmentations {
                if chunks.len() == 2 {
                    if let Some(pools) = char_pools(dict, chunks, *last_incomplete) {
                        let quality = if *last_incomplete {
                            MatchQuality::Completion
                        } else {
                            MatchQuality::Combined
                        };
                        let mut synth = synthesize_pools(
                            &pools,
                            &mut existing,
                            COMBINED_COHESION,
                            quality,
                            &chunks.join("'"),
                        );
                        scored.append(&mut synth);
                    }
                } else if chunks.len() >= 3 {
                    let mut synth =
                        phrase_candidates(dict, chunks, *last_incomplete, &mut existing);
                    scored.append(&mut synth);
                }
            }
        }

        // Fuzzy pinyin + edit-distance typo tolerance (lower priority than exact).
        let exact_count = scored.len();
        if self.settings.fuzzy_pinyin {
            if let Some(key) = query.fuzzy_key(dict) {
                let mut added = 0usize;
                for &idx in dict.entries_for_fuzzy(&key) {
                    let entry = &dict.entries[idx];
                    if existing.insert(entry.word.clone()) {
                        scored.push(Candidate {
                            text: entry.word.clone(),
                            pinyin: entry.syllables.join("'"),
                            weight: entry.weight,
                            log_prior: log_units((entry.weight as f64 + 1.0).ln()),
                            quality: MatchQuality::Fuzzy,
                            score: 0,
                            learned: false,
                            remaining: None,
                        });
                        added += 1;
                        if added >= 60 {
                            break;
                        }
                    }
                }
            }
        }
        if self.settings.typo_tolerance
            && exact_count < 2
            && query.fixed_chunks.is_none()
            && (4..=14).contains(&query.letters.len())
        {
            let mut typo_indices: Vec<usize> = Vec::new();
            for variant in typo_variants(&query.letters) {
                typo_indices.extend_from_slice(dict.entries_for_full(&variant));
            }
            typo_indices.sort_by(|&a, &b| dict.entries[b].weight.cmp(&dict.entries[a].weight));
            typo_indices.dedup();
            let mut added = 0usize;
            for idx in typo_indices {
                let entry = &dict.entries[idx];
                if existing.insert(entry.word.clone()) {
                    scored.push(Candidate {
                        text: entry.word.clone(),
                        pinyin: entry.syllables.join("'"),
                        weight: entry.weight,
                        log_prior: log_units((entry.weight as f64 + 1.0).ln()),
                        quality: MatchQuality::Fuzzy,
                        score: 0,
                        learned: false,
                        remaining: None,
                    });
                    added += 1;
                    if added >= 16 {
                        break;
                    }
                }
            }
        }

        // Always offer the literal input as a raw fallback. When there is a
        // real pinyin parse/mixed composition it ranks last; when the input
        // is arbitrary literal content (`i`, `hello`, `qwrt`) it ranks first
        // so Space commits the original string. A high-frequency typo
        // correction can still outrank raw for accidental pinyin typos.
        let has_structured = has_complete || dictionary_hits > 0 || has_mixed;
        let raw_log_prior = if has_structured {
            log_units(-100.0)
        } else {
            log_units(5.0)
        };
        if !query.letters.is_empty() && existing.insert(query.letters.clone()) {
            scored.push(Candidate {
                text: query.letters.clone(),
                pinyin: query.letters.clone(),
                weight: 1,
                log_prior: raw_log_prior,
                quality: MatchQuality::Raw,
                score: 0,
                learned: false,
                remaining: None,
            });
        }

        // Exact/structured candidates always precede fuzzy/typo candidates
        // (e.g. `ne` must prefer 呢 over fuzzy 了), and the raw fallback is
        // last for structured input / first for arbitrary literal input.
        let raw_first = !has_structured;
        let group = |candidate: &Candidate| -> u8 {
            match candidate.quality {
                MatchQuality::Raw => {
                    if raw_first {
                        0
                    } else {
                        2
                    }
                }
                MatchQuality::Fuzzy => 1,
                _ => 0,
            }
        };

        // Unified log-probability scoring:
        //   log(freq + 1) + match-quality bonus + local user adaptation.
        let now = crate::user_model::now_secs();
        let prev = self.last_committed.clone();
        if self.settings.use_user_model {
            // Previously chosen strings for this exact input may not exist in
            // the bundled dictionary at all (names, proper nouns, arbitrary
            // strings). Inject them so local preference can promote them.
            let existing: HashSet<String> =
                scored.iter().map(|candidate| candidate.text.clone()).collect();
            for text in self.user.learned_preferences(&query.letters, now) {
                if existing.contains(&text) {
                    continue;
                }
                scored.push(Candidate {
                    text,
                    pinyin: query.letters.clone(),
                    weight: 1,
                    log_prior: log_units(0.0),
                    quality: MatchQuality::Exact,
                    score: 0,
                    learned: true,
                    remaining: None,
                });
            }
        }
        for candidate in &mut scored {
            let mut log_score = candidate.log_prior as f64 / LOG_UNIT + candidate.quality.bonus();
            if self.settings.use_user_model {
                let word_boost = self.user.word_boost(&candidate.text, now);
                let pinyin_boost = self
                    .user
                    .pinyin_boost(&query.letters, &candidate.text, now);
                let bigram_boost = prev
                    .as_deref()
                    .map(|p| self.user.bigram_boost(p, &candidate.text, now))
                    .unwrap_or(0.0);
                if word_boost + pinyin_boost + bigram_boost > 0.0 {
                    candidate.learned = true;
                    log_score += word_boost + pinyin_boost + bigram_boost;
                }
            }
            candidate.score = ((log_score + SCORE_OFFSET).max(0.0) * LOG_UNIT) as u64;
        }

        scored.sort_by(|a, b| {
            group(a)
                .cmp(&group(b))
                .then_with(|| b.score.cmp(&a.score))
                .then_with(|| b.weight.cmp(&a.weight))
                .then_with(|| a.text.cmp(&b.text))
        });
        let mut seen: HashSet<String> = HashSet::new();
        scored.retain(|c| seen.insert(c.text.clone()));
        scored.truncate(limit);
        scored
    }

    /// Candidate pool for paged display. Short input uses the normal candidate
    /// list (still pageable); long input keeps fewer whole-sentence candidates
    /// and then appends first-word candidates (capped) and all first-character
    /// homophones (pageable indefinitely), in the order:
    /// whole sentence -> first word -> first character.
    /// Candidate words matching a complete syllable prefix (2+ syllables) of
    /// the current input, each carrying the remaining pinyin suffix. Supports
    /// multi-segment typing such as 龙江 -> 猪脚 -> 饭.
    fn prefix_word_candidates(
        &self,
        chunks: &[String],
        letters: &str,
        per_boundary: usize,
        max_total: usize,
    ) -> Vec<Candidate> {
        if chunks.len() < 3 || per_boundary == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for boundary in 2..chunks.len() {
            let prefix: String = chunks[..boundary].concat();
            let Some(rest) = letters.get(prefix.len()..) else {
                continue;
            };
            if rest.is_empty() {
                continue;
            }
            let mut added = 0usize;
            for mut candidate in self.candidates(&prefix, Some(per_boundary * 3)) {
                if matches!(
                    candidate.quality,
                    MatchQuality::Raw | MatchQuality::Combined | MatchQuality::Fuzzy
                ) {
                    continue;
                }
                candidate.remaining = Some(rest.to_owned());
                if seen.insert(candidate.text.clone()) {
                    out.push(candidate);
                    added += 1;
                    if added >= per_boundary || out.len() >= max_total {
                        break;
                    }
                }
            }
            if out.len() >= max_total {
                break;
            }
        }
        out
    }

    pub fn candidate_pool(&self, input: &str, page_size: usize) -> Vec<Candidate> {
        let Some(query) = Query::parse(input) else {
            return Vec::new();
        };
        let page_size = page_size.max(1);
        let full_limit = (page_size * 30).max(180);
        let full = self.candidates(input, Some(full_limit));
        let dict = dictionary();
        let chunks = first_pinyin_chunks(&query, dict);
        if chunks.is_empty() {
            return full;
        }
        // If there is a complete dictionary/learned match, keep whole-word
        // candidates first. For a 3-syllable input with no such match (e.g.
        // zhujiaofan), surface 2-syllable word prefixes (猪脚 + 饭) before
        // generic single-character compositions.
        let has_strong_full = full.iter().any(|candidate| {
            matches!(
                candidate.quality,
                MatchQuality::Exact | MatchQuality::Completion | MatchQuality::Abbreviation
            )
        });
        let prioritize_prefix = chunks.len() == 3 && !has_strong_full;
        let prefix_words = if chunks.len() >= 3 {
            self.prefix_word_candidates(&chunks, &query.letters, 8, 16)
        } else {
            Vec::new()
        };
        if query.letters.len() < 8 {
            // Short input normally returns the regular candidate list, but a
            // multi-syllable remainder (e.g. `wenfeng` after choosing 梁) still
            // needs partial first-character candidates so the user can keep
            // chaining 梁 -> 文 -> 锋. Raw fallback stays last.
            if chunks.len() < 2 {
                return full;
            }
            let mut pool: Vec<Candidate> = Vec::with_capacity(full.len() + 16);
            let mut raw_tail: Vec<Candidate> = Vec::new();
            for candidate in full {
                if candidate.quality == MatchQuality::Raw {
                    raw_tail.push(candidate);
                } else {
                    pool.push(candidate);
                }
            }
            let mut seen: HashSet<String> = pool.iter().map(|c| c.text.clone()).collect();
            if prioritize_prefix {
                let mut front = Vec::new();
                for candidate in prefix_words {
                    if seen.insert(candidate.text.clone()) {
                        front.push(candidate);
                    }
                }
                front.append(&mut pool);
                pool = front;
            } else {
                for candidate in prefix_words {
                    if seen.insert(candidate.text.clone()) {
                        pool.push(candidate);
                    }
                }
            }
            let first = &chunks[0];
            let first_rest = query.letters.get(first.len()..).unwrap_or("");
            if !first_rest.is_empty() && dict.has_syllable(first) {
                for (text, weight) in dict.single_chars_for_syllable(first) {
                    if seen.insert(text.clone()) {
                        pool.push(Candidate {
                            text,
                            pinyin: first.clone(),
                            weight,
                            log_prior: log_units((weight as f64 + 1.0).ln()),
                            quality: MatchQuality::Exact,
                            score: 0,
                            learned: false,
                            remaining: Some(first_rest.to_owned()),
                        });
                    } else if let Some(existing) = pool.iter_mut().find(|c| c.text == text) {
                        if existing.remaining.is_none() && existing.text.chars().count() == 1 {
                            existing.remaining = Some(first_rest.to_owned());
                        }
                    }
                }
            }
            pool.extend(raw_tail);
            return pool;
        }
        let full_cap = match query.letters.len() {
            8..=11 => page_size,
            12..=15 => (page_size * 3 / 4).max(3),
            16..=19 => 4,
            _ => 3,
        };
        let mut pool: Vec<Candidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if prioritize_prefix {
            for candidate in prefix_words {
                if seen.insert(candidate.text.clone()) {
                    pool.push(candidate);
                }
            }
            for candidate in full.into_iter().take(full_cap) {
                if seen.insert(candidate.text.clone()) {
                    pool.push(candidate);
                }
            }
        } else {
            for candidate in full.into_iter().take(full_cap) {
                if seen.insert(candidate.text.clone()) {
                    pool.push(candidate);
                }
            }
            for candidate in prefix_words {
                if seen.insert(candidate.text.clone()) {
                    pool.push(candidate);
                }
            }
        }
        let first = &chunks[0];
        let first_rest = query.letters.get(first.len()..).unwrap_or("");
        if dict.has_syllable(first) {
            for (text, weight) in dict.single_chars_for_syllable(first) {
                if seen.insert(text.clone()) {
                    pool.push(Candidate {
                        text,
                        pinyin: first.clone(),
                        weight,
                        log_prior: log_units((weight as f64 + 1.0).ln()),
                        quality: MatchQuality::Exact,
                        score: 0,
                        learned: false,
                        remaining: (chunks.len() >= 2 && !first_rest.is_empty())
                            .then(|| first_rest.to_owned()),
                    });
                }
            }
        }
        pool
    }

    /// Person-name batch for the one-key `Tab` name mode. Uses deterministic
    /// surname tables, dictionary character frequencies, name-character
    /// preferences, common foreign-name transliterations and a light
    /// syllable transliteration fallback. No model or network involved.
    pub fn person_name_candidates(&self, input: &str, limit: usize) -> Vec<Candidate> {
        let Some(query) = Query::parse(input) else {
            return Vec::new();
        };
        let dict = dictionary();
        let chunks = first_pinyin_chunks(&query, dict);
        if chunks.is_empty() {
            return Vec::new();
        }
        let mut names = crate::names::generate(&query.letters, &chunks, dict, limit);
        let now = crate::user_model::now_secs();
        let prev = self.last_committed.clone();
        for candidate in &mut names {
            let mut log_score = candidate.log_prior as f64 / LOG_UNIT;
            if self.settings.use_user_model {
                let word_boost = self.user.word_boost(&candidate.text, now);
                let pinyin_boost = self
                    .user
                    .pinyin_boost(&query.letters, &candidate.text, now);
                let bigram_boost = prev
                    .as_deref()
                    .map(|p| self.user.bigram_boost(p, &candidate.text, now))
                    .unwrap_or(0.0);
                if word_boost + pinyin_boost + bigram_boost > 0.0 {
                    candidate.learned = true;
                    log_score += word_boost + pinyin_boost + bigram_boost;
                }
            }
            candidate.score = ((log_score + SCORE_OFFSET).max(0.0) * LOG_UNIT) as u64;
        }
        names.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| b.weight.cmp(&a.weight))
                .then_with(|| a.text.cmp(&b.text))
        });
        names.truncate(limit);
        names
    }

    /// Commit a candidate with its typing input and rank. Non-first picks are
    /// recorded as implicit corrections and every commit teaches the local
    /// model the previous-word -> word transition.
    pub fn commit_with_context(
        &mut self,
        pinyin: &str,
        text: &str,
        rank: usize,
        from: Option<&str>,
    ) {
        let prev = self.last_committed.clone();
        if self.settings.use_user_model {
            self.user.record_selection(
                pinyin,
                text,
                rank,
                from,
                prev.as_deref(),
                crate::user_model::now_secs(),
            );
        }
        self.last_committed = Some(text.to_owned());
    }

    /// Learn a local pinyin -> text association (for example an intermediate
    /// prefix/sub-phrase of a segmented selection chain) without changing the
    /// bigram context used by the next committed candidate.
    pub fn learn_association(
        &mut self,
        pinyin: &str,
        text: &str,
        rank: usize,
        from: Option<&str>,
    ) {
        if self.settings.use_user_model && !text.is_empty() {
            self.user.record_selection(
                pinyin,
                text,
                rank,
                from,
                None,
                crate::user_model::now_secs(),
            );
        }
    }

    /// While a segmented chain is in progress (e.g. 张 + 杰 ...), learn the
    /// cumulative prefix `zhangjie -> 张杰` immediately.
    pub fn learn_partial_prefix(
        &mut self,
        chain: &[(String, String)],
        rank: usize,
        from: Option<&str>,
    ) {
        if chain.len() < 2 {
            return;
        }
        let text: String = chain.iter().map(|(t, _)| t.as_str()).collect();
        let pinyin: String = chain.iter().map(|(_, p)| p.as_str()).collect();
        let first = chain.first().map(|(t, _)| t.as_str());
        self.learn_association(&pinyin, &text, rank, from.or(first));
    }

    /// Finish a segmented selection chain. In addition to the selected leaf
    /// text, learn every contiguous sub-chain: prefixes were handled by
    /// `learn_partial_prefix`, suffixes (e.g. `jieyao -> 杰瑶`) and the full
    /// phrase (`zhangjieyao -> 张杰瑶`) are learned here.
    pub fn finish_chain(
        &mut self,
        chain: &[(String, String)],
        input: &str,
        text: &str,
        rank: usize,
        from: Option<&str>,
    ) {
        self.commit_with_context(input, text, rank, from);
        if chain.is_empty() {
            return;
        }
        let mut texts: Vec<String> = chain.iter().map(|(t, _)| t.clone()).collect();
        let mut pinyins: Vec<String> = chain.iter().map(|(_, p)| p.clone()).collect();
        texts.push(text.to_owned());
        pinyins.push(input.to_owned());
        let n = texts.len();
        // Sub-chains starting after the first segment: e.g. for 张/杰/瑶 this
        // learns jieyao -> 杰瑶. Prefixes starting at 0 were already learned
        // when each partial selection was committed.
        for start in 1..n {
            for end in (start + 2)..=n {
                let segment_text: String = texts[start..end].concat();
                let segment_pinyin: String = pinyins[start..end].concat();
                self.learn_association(
                    &segment_pinyin,
                    &segment_text,
                    rank,
                    Some(&texts[start]),
                );
            }
        }
        let full_text: String = texts.concat();
        let full_pinyin: String = pinyins.concat();
        if full_text != text {
            let first = chain.first().map(|(t, _)| t.as_str());
            self.commit_with_context(&full_pinyin, &full_text, rank, from.or(first));
        }
    }

    /// Commit a candidate without explicit pinyin metadata.
    pub fn commit(&mut self, text: &str) {
        self.commit_with_context("", text, 0, None);
    }

    /// Follow-up candidates after the last committed word. The user's own
    /// learned transitions come first, then the bundled general associations.
    pub fn predictions(&self, limit: usize) -> Vec<String> {
        let Some(word) = &self.last_committed else {
            return Vec::new();
        };
        let now = crate::user_model::now_secs();
        let mut out: Vec<String> = Vec::new();
        if self.settings.use_user_model {
            for next in self.user.predictions(word, limit, now) {
                if !out.contains(&next) {
                    out.push(next);
                }
            }
        }
        for next in crate::predictions::predictions(word, limit) {
            if !out.contains(&next) {
                out.push(next);
            }
        }
        out.truncate(limit);
        out
    }

    pub fn clear_context(&mut self) {
        self.last_committed = None;
    }
}

#[derive(Debug, Clone)]
struct Query {
    /// Joined letters, apostrophes removed.
    letters: String,
    first: u8,
    /// Explicit syllable chunks when input contains `'`.
    fixed_chunks: Option<Vec<String>>,
}

impl Query {
    fn parse(input: &str) -> Option<Self> {
        let raw = input.trim().to_ascii_lowercase();
        if raw.is_empty() {
            return None;
        }
        let mut letters = String::with_capacity(raw.len());
        let mut chunks = Vec::new();
        let mut current = String::new();
        let mut saw_separator = false;
        for ch in raw.chars() {
            match ch {
                'a'..='z' => {
                    letters.push(ch);
                    current.push(ch);
                }
                // Apostrophes mark syllable boundaries. Leading, trailing and
                // repeated apostrophes are tolerated so typing `xi'` or
                // `xi''an` never clears the candidate list.
                '\'' => {
                    saw_separator = true;
                    if !current.is_empty() {
                        chunks.push(std::mem::take(&mut current));
                    }
                }
                _ => return None,
            }
        }
        if letters.is_empty() {
            return None;
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        Some(Self {
            first: *letters.as_bytes().first()?,
            letters,
            fixed_chunks: (saw_separator && !chunks.is_empty()).then_some(chunks),
        })
    }

    /// Valid syllable segmentations of the input, used for character-by-character
    /// composition candidates. The bool marks an unfinished final syllable.
    fn segmentations(&self, dict: &Dictionary) -> Vec<(Vec<String>, bool)> {
        if let Some(chunks) = &self.fixed_chunks {
            if chunks.is_empty() {
                return Vec::new();
            }
            let last_index = chunks.len() - 1;
            if !chunks[..last_index].iter().all(|c| dict.has_syllable(c)) {
                return Vec::new();
            }
            let last = &chunks[last_index];
            if dict.has_syllable(last) {
                return vec![(chunks.clone(), false)];
            }
            if dict.is_syllable_prefix(last) {
                return vec![(chunks.clone(), true)];
            }
            return Vec::new();
        }
        // Dynamic programming avoids the old depth-first cap problem where a
        // long input (`jintiantianqihenhao`) filled the first 12 DFS results
        // with 7-syllable readings (`ji+n+tian+...`) before ever trying the
        // natural 6-syllable reading (`jin+tian+...`).
        let letters = self.letters.as_str();
        let n = letters.len();
        let mut complete = vec![usize::MAX; n + 1];
        complete[n] = 0;
        for pos in (0..n).rev() {
            let max_end = (pos + 6).min(n);
            for end in pos + 1..=max_end {
                if dict.has_syllable(&letters[pos..end]) && complete[end] != usize::MAX {
                    complete[pos] = complete[pos].min(1 + complete[end]);
                }
            }
        }
        // Also compute the best reading when the final syllable is still
        // unfinished (`wom`, `jintiantianqihenh`).
        let mut any = vec![usize::MAX; n + 1];
        for pos in (0..n).rev() {
            let max_end = (pos + 6).min(n);
            for end in pos + 1..=max_end {
                let chunk = &letters[pos..end];
                if end == n {
                    if dict.has_syllable(chunk) || dict.is_syllable_prefix(chunk) {
                        any[pos] = any[pos].min(1);
                    }
                } else if dict.has_syllable(chunk) && any[end] != usize::MAX {
                    any[pos] = any[pos].min(1 + any[end]);
                }
            }
        }
        let (allow_incomplete, dp) = if complete[0] != usize::MAX {
            (false, &complete)
        } else if any[0] != usize::MAX {
            (true, &any)
        } else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut current = Vec::new();
        collect_min_segmentations(letters, 0, dict, dp, allow_incomplete, &mut current, &mut out);
        out.truncate(16);
        out
    }

    /// Fuzzy-normalized key for the current input, if it can be segmented into
    /// complete syllables (e.g. `zeshi` / `zhesi` -> `zesi`).
    fn fuzzy_key(&self, dict: &Dictionary) -> Option<String> {
        let chunks = if let Some(chunks) = &self.fixed_chunks {
            if chunks.iter().all(|c| dict.has_syllable(c)) {
                chunks.clone()
            } else {
                return None;
            }
        } else {
            self.segmentations(dict)
                .into_iter()
                .find(|(_, incomplete)| !*incomplete)
                .map(|(chunks, _)| chunks)?
        };
        Some(
            chunks
                .iter()
                .map(|chunk| crate::dict::normalize_fuzzy_syllable(chunk))
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    fn synthesizable_initials(&self) -> Option<Vec<u8>> {
        if let Some(chunks) = &self.fixed_chunks {
            if chunks.iter().all(|c| c.len() == 1)
                && chunks
                    .iter()
                    .all(|c| is_pinyin_initial_char(c.as_bytes()[0]))
            {
                return Some(chunks.iter().map(|c| c.as_bytes()[0]).collect());
            }
            return None;
        }
        let bytes = self.letters.as_bytes();
        if (2..=4).contains(&bytes.len()) && bytes.iter().all(|&b| is_pinyin_initial_char(b)) {
            Some(bytes.to_vec())
        } else {
            None
        }
    }

    fn match_entry(&self, entry: &Entry) -> Option<MatchQuality> {
        if let Some(chunks) = &self.fixed_chunks {
            if chunks.len() != entry.syllable_count {
                return None;
            }
            let mut exact = 0usize;
            let total = chunks.len();
            for (i, (chunk, syllable)) in chunks.iter().zip(&entry.syllables).enumerate() {
                if !chunk_allowed(chunk, syllable, i + 1 == total) {
                    return None;
                }
                if chunk == syllable {
                    exact += 1;
                }
            }
            let last_only_prefix = chunks
                .iter()
                .take(total.saturating_sub(1))
                .zip(&entry.syllables)
                .all(|(chunk, syllable)| chunk == syllable);
            return Some(classify(exact, total, last_only_prefix));
        }

        // Free partition of `letters` into `syllable_count` non-empty chunks.
        let letters = self.letters.as_bytes();
        let n = entry.syllable_count;
        let mut best: Option<(usize, bool)> = None; // (exact chunks, last-only-prefix)
        let mut chunks: Vec<(usize, usize)> = Vec::with_capacity(n);
        search_partition(
            letters,
            0,
            &entry.syllables,
            0,
            &mut chunks,
            &mut best,
        );
        let (exact, last_only_prefix) = best?;
        Some(classify(exact, n, last_only_prefix))
    }
}

fn first_pinyin_chunks(query: &Query, dict: &Dictionary) -> Vec<String> {
    if let Some(chunks) = &query.fixed_chunks {
        let mut out = Vec::new();
        for chunk in chunks {
            if dict.has_syllable(chunk) {
                out.push(chunk.clone());
            } else if out.is_empty() {
                return Vec::new();
            } else {
                break;
            }
        }
        return out;
    }
    let segmentations = query.segmentations(dict);
    if let Some((chunks, _)) = segmentations.first() {
        return chunks.clone();
    }
    if let Some(pieces) = auto_mixed_pieces(query, dict).first() {
        let out: Vec<String> = pieces
            .iter()
            .filter(|piece| !piece.literal)
            .map(|piece| piece.text.clone())
            .collect();
        if !out.is_empty() {
            return out;
        }
    }
    Vec::new()
}

fn is_pinyin_initial_char(b: u8) -> bool {
    matches!(
        b,
        b'b' | b'c'
            | b'd'
            | b'f'
            | b'g'
            | b'h'
            | b'j'
            | b'k'
            | b'l'
            | b'm'
            | b'n'
            | b'p'
            | b'q'
            | b'r'
            | b's'
            | b't'
            | b'w'
            | b'x'
            | b'y'
            | b'z'
    )
}

/// Compose abbreviation candidates from the most frequent single character for
/// each initial, e.g. `wj` -> 我 + 就 = 我就.
fn typo_variants(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = HashSet::new();
    // Deletions.
    for i in 0..len {
        let mut s = String::with_capacity(len.saturating_sub(1));
        s.push_str(&input[..i]);
        s.push_str(&input[i + 1..]);
        out.insert(s);
    }
    // Adjacent transpositions.
    for i in 0..len.saturating_sub(1) {
        let mut swapped = bytes.to_vec();
        swapped.swap(i, i + 1);
        if let Ok(s) = String::from_utf8(swapped) {
            out.insert(s);
        }
    }
    // Single-character substitutions.
    for i in 0..len {
        let original = bytes[i];
        for letter in b'a'..=b'z' {
            if letter == original {
                continue;
            }
            let mut changed = bytes.to_vec();
            changed[i] = letter;
            if let Ok(s) = String::from_utf8(changed) {
                out.insert(s);
            }
        }
    }
    out.into_iter().collect()
}

fn char_pools(
    dict: &Dictionary,
    chunks: &[String],
    last_incomplete: bool,
) -> Option<Vec<Vec<(String, u64)>>> {
    let mut pools: Vec<Vec<(String, u64)>> = Vec::with_capacity(chunks.len());
    for (index, chunk) in chunks.iter().enumerate() {
        let exact = index + 1 < chunks.len() || !last_incomplete;
        let options = dict.chars_matching(chunk, exact, 4);
        if options.is_empty() {
            return None;
        }
        pools.push(options);
    }
    Some(pools)
}

const PIECE_PENALTY: f64 = 16.0;
const PHRASE_BEAM: usize = 12;

/// Compose multi-syllable candidates from dictionary words and single
/// characters, e.g. 知道+了 -> 知道了, 还+可以 -> 还可以.
fn phrase_candidates(
    dict: &Dictionary,
    chunks: &[String],
    last_incomplete: bool,
    existing: &mut HashSet<String>,
) -> Vec<Candidate> {
    let n = chunks.len();
    let mut states: Vec<Vec<(String, f64)>> = vec![Vec::new(); n + 1];
    states[0].push((String::new(), PIECE_PENALTY));

    for i in 0..n {
        let current = states[i].clone();
        if current.is_empty() {
            continue;
        }
        for group_len in 1..=4usize {
            let end = i + group_len;
            if end > n {
                break;
            }
            if end == n && last_incomplete && group_len > 1 {
                continue;
            }
            let options: Vec<(String, u64)> = if end == n && last_incomplete {
                dict.chars_matching(&chunks[i], false, 4)
            } else {
                dict.entries_for_pinyin(&chunks[i..end])
                    .iter()
                    .take(8)
                    .map(|&idx| {
                        let entry = &dict.entries[idx];
                        (entry.word.clone(), entry.weight.max(1))
                    })
                    .collect()
            };
            if options.is_empty() {
                continue;
            }
            for (prefix, score) in &current {
                for (word, weight) in &options {
                    let next_score = score + (*weight as f64 + 1.0).ln() - PIECE_PENALTY;
                    let text = format!("{prefix}{word}");
                    states[end].push((text, next_score));
                }
            }
        }
        for state in states.iter_mut().skip(i + 1).take(3) {
            prune_beam(state);
        }
    }

    let finals = std::mem::take(&mut states[n]);
    finals
        .into_iter()
        .filter(|(text, _)| text.chars().count() >= 2 && existing.insert(text.clone()))
        .map(|(text, log_score)| {
            let pseudo = log_score.exp().clamp(1.0, 1.0e12) as u64;
            Candidate {
                text,
                pinyin: chunks.join("'"),
                weight: pseudo,
                log_prior: log_units(log_score),
                quality: if last_incomplete {
                    MatchQuality::Completion
                } else {
                    MatchQuality::Combined
                },
                score: 0,
                learned: false,
                remaining: None,
            }
        })
        .collect()
}

#[derive(Clone)]
struct ComposePiece {
    text: String,
    literal: bool,
    incomplete: bool,
}

/// Reachable pinyin-prefix boundaries that leave a trailing alphabetic token.
/// At least two complete syllables are required so arbitrary English words
/// that happen to start with one syllable (`hello`, `world`) stay raw.
fn auto_mixed_pieces(query: &Query, dict: &Dictionary) -> Vec<Vec<ComposePiece>> {
    let letters = query.letters.as_str();
    let n = letters.len();
    let mut best: Vec<Option<(usize, Vec<String>)>> = vec![None; n + 1];
    best[0] = Some((0, Vec::new()));
    for pos in 0..n {
        let Some((count, chunks)) = best[pos].clone() else {
            continue;
        };
        let max_end = (pos + 6).min(n);
        for end in pos + 1..=max_end {
            let chunk = &letters[pos..end];
            if !dict.has_syllable(chunk) {
                continue;
            }
            let mut next_chunks = chunks.clone();
            next_chunks.push(chunk.to_owned());
            let next_count = count + 1;
            let better = match &best[end] {
                None => true,
                Some((existing_count, _)) => next_count < *existing_count,
            };
            if better {
                best[end] = Some((next_count, next_chunks));
            }
        }
    }
    let mut out = Vec::new();
    for end in 1..n {
        let Some((count, chunks)) = &best[end] else {
            continue;
        };
        if *count < 2 {
            continue;
        }
        let suffix = &letters[end..];
        // A one-letter tail is normally an unfinished pinyin syllable
        // (`...henh` -> hen + h), not a separate literal token.
        if suffix.len() < 2 || !suffix.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let mut pieces: Vec<ComposePiece> = chunks
            .iter()
            .map(|chunk| ComposePiece {
                text: chunk.clone(),
                literal: false,
                incomplete: false,
            })
            .collect();
        pieces.push(ComposePiece {
            text: suffix.to_owned(),
            literal: true,
            incomplete: false,
        });
        out.push(pieces);
        if out.len() >= 24 {
            break;
        }
    }
    out
}

/// Human-readable automatic syllable segmentation shown while composing:
/// `zheshishenmeenglish` -> `zhe'shi'shen'me'english`. The separators are
/// display-only; they are never committed into the document. Only the
/// actually typed letters are displayed (incomplete syllables are not
/// expanded to dictionary completions).
pub fn format_composition(input: &str) -> String {
    let Some(query) = Query::parse(input) else {
        return input.trim().to_ascii_lowercase();
    };
    if let Some(chunks) = &query.fixed_chunks {
        return chunks.join("'");
    }
    let engine = PinyinEngine::new(EngineSettings {
        page_size: 1,
        use_user_model: false,
        fuzzy_pinyin: false,
        typo_tolerance: false,
        ..EngineSettings::default()
    });
    if let Some(top) = engine.candidates(input, Some(1)).into_iter().next() {
        let pinyin = top.pinyin.replace(' ', "'");
        let stripped: String = pinyin.chars().filter(|ch| *ch != '\'').collect();
        // Only use the winner's segmentation if it spells exactly what was
        // typed (dictionary completions/fuzzy corrections may expand or
        // reorder letters and must not change the displayed preedit).
        if !pinyin.is_empty() && stripped == query.letters {
            return pinyin;
        }
    }
    let dict = dictionary();
    let segmentations = query.segmentations(dict);
    if let Some((chunks, _)) = segmentations.first() {
        if chunks.iter().map(String::len).sum::<usize>() == query.letters.len() {
            return chunks.join("'");
        }
    }
    query.letters
}

/// Letters to commit for raw/Enter input. Display-only syllable separators
/// (apostrophes) must never end up in the document.
pub fn raw_commit_text(input: &str) -> String {
    input.chars().filter(|ch| *ch != '\'').collect()
}

/// Caret offset in the displayed composition (counted in chars) for a cursor
/// at `raw_cursor` chars into `raw`. Display-only apostrophes are skipped so
/// Left/Right move one typed letter at a time.
pub fn composition_caret_offset(raw: &str, raw_cursor: usize, display: &str) -> usize {
    let raw_cursor = raw_cursor.min(raw.chars().count());
    let target = raw
        .chars()
        .take(raw_cursor)
        .filter(|ch| ch.is_ascii_alphabetic())
        .count();
    if target == 0 {
        return 0;
    }
    let mut seen = 0usize;
    for (idx, ch) in display.chars().enumerate() {
        if ch.is_ascii_alphabetic() {
            seen += 1;
            if seen == target {
                return idx + 1;
            }
        }
    }
    display.chars().count()
}

/// Compose mixed Chinese + literal tokens. Literal chunks are kept verbatim
/// (e.g. an English word) while valid chunks are turned into dictionary words
/// or single characters; the beam search uses the same piece penalty as the
/// pure-pinyin phrase composer.
fn mixed_phrase_candidates(
    dict: &Dictionary,
    pieces: &[ComposePiece],
    existing: &mut HashSet<String>,
) -> Vec<Candidate> {
    let n = pieces.len();
    let mut states: Vec<Vec<(String, f64)>> = vec![Vec::new(); n + 1];
    states[0].push((String::new(), PIECE_PENALTY));

    for i in 0..n {
        let current = states[i].clone();
        if current.is_empty() {
            continue;
        }
        if pieces[i].literal {
            const LITERAL_WEIGHT: f64 = 2000.0;
            // Discourage swallowing adjacent pinyin syllables into one long
            // literal token: `zhe'shi'shenmeenglish` should prefer
            // 这是 + 什么 + english over 这是 + shenmeenglish.
            let length_penalty = pieces[i].text.chars().count() as f64;
            for (prefix, score) in &current {
                let next_score =
                    score + (LITERAL_WEIGHT + 1.0).ln() - PIECE_PENALTY - length_penalty;
                states[i + 1].push((format!("{prefix}{}", pieces[i].text), next_score));
            }
            prune_beam(&mut states[i + 1]);
            continue;
        }
        for group_len in 1..=4usize {
            let end = i + group_len;
            if end > n {
                break;
            }
            if pieces[i..end].iter().any(|piece| piece.literal) {
                continue;
            }
            let last_incomplete = pieces[end - 1].incomplete;
            if last_incomplete && (end != n || group_len > 1) {
                continue;
            }
            let options: Vec<(String, u64)> = if end == n && last_incomplete {
                dict.chars_matching(&pieces[i].text, false, 4)
            } else {
                let syllables: Vec<String> =
                    pieces[i..end].iter().map(|piece| piece.text.clone()).collect();
                dict.entries_for_pinyin(&syllables)
                    .iter()
                    .take(4)
                    .map(|&idx| {
                        let entry = &dict.entries[idx];
                        (entry.word.clone(), entry.weight.max(1))
                    })
                    .collect()
            };
            if options.is_empty() {
                continue;
            }
            for (prefix, score) in &current {
                for (word, weight) in &options {
                    let next_score = score + (*weight as f64 + 1.0).ln() - PIECE_PENALTY;
                    states[end].push((format!("{prefix}{word}"), next_score));
                }
            }
            for state in states.iter_mut().skip(i + 1).take(4) {
                prune_beam(state);
            }
        }
    }

    let finals = std::mem::take(&mut states[n]);
    finals
        .into_iter()
        .filter(|(text, _)| text.chars().count() >= 2 && existing.insert(text.clone()))
        .map(|(text, log_score)| {
            let pseudo = log_score.exp().clamp(1.0, 1.0e12) as u64;
            Candidate {
                text,
                pinyin: pieces
                    .iter()
                    .map(|piece| piece.text.as_str())
                    .collect::<Vec<_>>()
                    .join("'"),
                weight: pseudo,
                log_prior: log_units(log_score),
                quality: MatchQuality::Combined,
                score: 0,
                learned: false,
                remaining: None,
            }
        })
        .collect()
}

fn prune_beam(state: &mut Vec<(String, f64)>) {
    if state.len() < 2 {
        return;
    }
    state.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut seen = HashSet::new();
    state.retain(|(text, _)| seen.insert(text.clone()));
    state.truncate(PHRASE_BEAM);
}

fn synthesize_initials(
    dict: &Dictionary,
    letters: &[u8],
    existing: &mut HashSet<String>,
) -> Vec<Candidate> {
    const PER_LETTER: usize = 2;
    let mut pools: Vec<Vec<(String, u64)>> = Vec::with_capacity(letters.len());
    for (letter_index, &letter) in letters.iter().enumerate() {
        // Keep only the most likely character for the first initial so
        // synthesized phrases read naturally (我+就 instead of 为+就).
        let take = if letter_index == 0 { 1 } else { PER_LETTER };
        let chunk = (letter as char).to_string();
        let pool = dict.chars_matching(&chunk, false, take);
        if pool.is_empty() {
            return Vec::new();
        }
        pools.push(pool);
    }
    let pinyin = letters
        .iter()
        .map(|letter| (*letter as char).to_string())
        .collect::<Vec<_>>()
        .join("'");
    synthesize_pools(
        &pools,
        existing,
        ACRONYM_COHESION,
        MatchQuality::Abbreviation,
        &pinyin,
    )
}

/// Cartesian product of per-syllable character pools, ranked by geometric
/// mean character frequency. `existing` is updated in place to avoid duplicates.
fn synthesize_pools(
    pools: &[Vec<(String, u64)>],
    existing: &mut HashSet<String>,
    factor: f64,
    quality: MatchQuality,
    pinyin: &str,
) -> Vec<Candidate> {
    fn walk(
        pools: &[Vec<(String, u64)>],
        index: usize,
        current: &mut String,
        weights: &mut Vec<u64>,
        existing: &mut HashSet<String>,
        factor: f64,
        quality: MatchQuality,
        pinyin: &str,
        out: &mut Vec<Candidate>,
    ) {
        if index == pools.len() {
            if current.chars().count() >= 2 && existing.insert(current.clone()) {
                let product: f64 = weights.iter().map(|w| *w as f64).product();
                let geom = product.powf(1.0 / weights.len().max(1) as f64);
                let pseudo_weight = (geom * factor).max(1.0);
                out.push(Candidate {
                    text: current.clone(),
                    pinyin: pinyin.to_owned(),
                    weight: pseudo_weight as u64,
                    log_prior: log_units((pseudo_weight + 1.0).ln()),
                    quality,
                    score: 0,
                    learned: false,
                    remaining: None,
                });
            }
            return;
        }
        for (ch, weight) in &pools[index] {
            let saved = current.len();
            current.push_str(ch);
            weights.push(*weight);
            walk(
                pools,
                index + 1,
                current,
                weights,
                existing,
                factor,
                quality,
                pinyin,
                out,
            );
            weights.pop();
            current.truncate(saved);
        }
    }

    let mut out = Vec::new();
    let mut current = String::new();
    let mut weights = Vec::with_capacity(pools.len());
    walk(
        pools,
        0,
        &mut current,
        &mut weights,
        existing,
        factor,
        quality,
        pinyin,
        &mut out,
    );
    out
}

fn collect_min_segmentations(
    letters: &str,
    pos: usize,
    dict: &Dictionary,
    dp: &[usize],
    allow_incomplete_tail: bool,
    current: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, bool)>,
) {
    const MAX_SEGMENTATIONS: usize = 16;
    if out.len() >= MAX_SEGMENTATIONS || dp[pos] == usize::MAX {
        return;
    }
    let n = letters.len();
    if pos == n {
        return;
    }
    let max_end = (pos + 6).min(n);
    for end in pos + 1..=max_end {
        let chunk = &letters[pos..end];
        if end == n {
            if dp[pos] != 1 {
                continue;
            }
            if dict.has_syllable(chunk) {
                current.push(chunk.to_owned());
                out.push((current.clone(), false));
                current.pop();
            } else if allow_incomplete_tail && dict.is_syllable_prefix(chunk) {
                current.push(chunk.to_owned());
                out.push((current.clone(), true));
                current.pop();
            }
        } else if dict.has_syllable(chunk) && dp[end] != usize::MAX && 1 + dp[end] == dp[pos] {
            current.push(chunk.to_owned());
            collect_min_segmentations(
                letters,
                end,
                dict,
                dp,
                allow_incomplete_tail,
                current,
                out,
            );
            current.pop();
        }
        if out.len() >= MAX_SEGMENTATIONS {
            return;
        }
    }
}

fn classify(exact: usize, total: usize, last_only_prefix: bool) -> MatchQuality {
    if exact == total {
        MatchQuality::Exact
    } else if last_only_prefix && exact + 1 == total {
        MatchQuality::Completion
    } else {
        MatchQuality::Abbreviation
    }
}

fn search_partition(
    letters: &[u8],
    pos: usize,
    syllables: &[String],
    index: usize,
    chunks: &mut Vec<(usize, usize)>,
    best: &mut Option<(usize, bool)>,
) {
    if index == syllables.len() {
        if pos != letters.len() {
            return;
        }
        let exact = chunks
            .iter()
            .zip(syllables)
            .filter(|((start, end), syllable)| {
                syllable.as_bytes().get(..(*end - *start)) == Some(&letters[*start..*end])
                    && *end - *start == syllable.len()
            })
            .count();
        // Check whether every non-exact chunk except the final one is actually exact,
        // i.e. incomplete input only happens at the tail (normal typing prefix).
        let last_only_prefix = chunks
            .iter()
            .take(chunks.len().saturating_sub(1))
            .zip(syllables)
            .all(|((start, end), syllable)| {
                syllable.as_bytes().get(..(*end - *start)) == Some(&letters[*start..*end])
                    && *end - *start == syllable.len()
            });
        // Fewer exact chunks is better for deterministic matching, then prefer tail-only prefix.
        let better = match best {
            None => true,
            Some((best_exact, best_tail)) => {
                exact > *best_exact || (exact == *best_exact && last_only_prefix && !*best_tail)
            }
        };
        if better {
            *best = Some((exact, last_only_prefix));
        }
        return;
    }

    let remaining_syllables = syllables.len() - index - 1;
    let max_end = letters.len().saturating_sub(remaining_syllables);
    let syllable = &syllables[index];
    let is_last = index + 1 == syllables.len();
    // Chunk lengths from 1 up to the syllable length.
    let max_len = syllable.len().min(max_end.saturating_sub(pos));
    for len in 1..=max_len {
        let start = pos;
        let end = pos + len;
        let chunk = &letters[start..end];
        // ASCII letters are single bytes; compare directly with the syllable prefix.
        if syllable.as_bytes().get(..len) == Some(chunk) {
            let Ok(chunk_str) = std::str::from_utf8(chunk) else {
                continue;
            };
            if !chunk_allowed(chunk_str, syllable, is_last) {
                continue;
            }
            chunks.push((start, end));
            search_partition(letters, end, syllables, index + 1, chunks, best);
            chunks.pop();
        }
    }
}

/// A chunk matches a syllable if it is the complete syllable, or an allowed
/// abbreviation. Non-final syllables may only be abbreviated to a pinyin
/// initial (`zh`/`ch`/`sh` or a single consonant) so `zheshi` never matches
/// `zhen shi` (真实) as an accidental half-syllable.
fn chunk_allowed(chunk: &str, syllable: &str, is_last: bool) -> bool {
    if chunk == syllable {
        return true;
    }
    if !syllable.starts_with(chunk) {
        return false;
    }
    if is_last {
        return true;
    }
    is_initial_chunk(chunk)
}

fn is_initial_chunk(chunk: &str) -> bool {
    match chunk {
        "zh" | "ch" | "sh" => true,
        _ => {
            let bytes = chunk.as_bytes();
            bytes.len() == 1 && is_pinyin_initial_char(bytes[0])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(input: &str, limit: usize) -> Vec<String> {
        let engine = PinyinEngine::default();
        engine
            .candidates(input, Some(limit))
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    #[test]
    fn full_pinyin_has_multiple_combined_candidates() {
        let engine = PinyinEngine::default();
        let candidates = engine.candidates("women", Some(9));
        assert_eq!(candidates[0].text, "我们");
        assert!(candidates.len() >= 4, "got {candidates:?}");
        assert!(
            candidates.iter().any(|c| c.quality == MatchQuality::Combined),
            "expected combined candidates, got {candidates:?}"
        );
        let texts: Vec<&str> = candidates.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"我门") || texts.contains(&"握们"), "got {texts:?}");
    }

    #[test]
    fn full_pinyin_prefers_common_words() {
        let got = texts("women", 5);
        assert_eq!(got[0], "我们", "got {got:?}");
        let got = texts("nihao", 5);
        assert!(got.iter().any(|w| w == "你好"), "got {got:?}");
    }

    #[test]
    fn abbreviation_matches_initial_letters() {
        let engine = PinyinEngine::default();
        let candidates = engine.candidates("wj", Some(300));
        let got: Vec<&str> = candidates.iter().map(|c| c.text.as_str()).collect();
        // WeChat-style example: w'j -> 我就 / 玩家 / 王佳 ...
        let top: Vec<&str> = got.iter().take(10).copied().collect();
        assert!(got.iter().any(|w| *w == "我就"), "got {top:?}");
        assert!(got.iter().any(|w| *w == "玩家"), "got {top:?}");
        assert!(candidates
            .iter()
            .any(|c| c.quality == MatchQuality::Abbreviation));
        assert!(candidates.iter().find(|c| c.text == "我就").unwrap().quality == MatchQuality::Abbreviation);
    }

    #[test]
    fn exact_candidates_precede_fuzzy_for_ne() {
        let got = texts("ne", 9);
        assert_eq!(got.first().map(String::as_str), Some("呢"), "got {got:?}");
        let engine = PinyinEngine::default();
        let candidates = engine.candidates("ne", Some(50));
        let first_fuzzy = candidates
            .iter()
            .position(|c| c.quality == MatchQuality::Fuzzy);
        let last_exact = candidates
            .iter()
            .position(|c| c.quality == MatchQuality::Exact);
        if let (Some(fuzzy), Some(exact)) = (first_fuzzy, last_exact) {
            assert!(exact < fuzzy, "fuzzy appeared before exact: {candidates:?}");
        }
    }

    #[test]
    fn long_input_pool_orders_sentence_word_char_and_pages_first_char() {
        let engine = PinyinEngine::default();
        let pool = engine.candidate_pool("zheshishenmeenglish", 9);
        assert_eq!(pool[0].text, "这是什么english", "got {pool:?}");
        assert!(pool.iter().any(|c| c.text == "这是"), "missing first word: {pool:?}");
        let first_chars = pool
            .iter()
            .filter(|c| c.text.chars().count() == 1)
            .count();
        assert!(first_chars >= 10, "first chars not pageable: {first_chars}");
        // Whole-sentence cap shrinks as input gets longer.
        let shorter = engine.candidate_pool("zheshishenme", 9);
        let longer = engine.candidate_pool("zheshishenmeenglish", 9);
        assert!(shorter.len() > 0 && longer.len() > 0);
    }

    #[test]
    fn partial_long_input_candidates_keep_remaining_pinyin() {
        let engine = PinyinEngine::default();
        let pool = engine.candidate_pool("liangwenfeng", 9);
        let liang = pool
            .iter()
            .find(|c| c.text == "梁")
            .unwrap_or_else(|| panic!("missing 梁: {pool:?}"));
        assert_eq!(liang.remaining.as_deref(), Some("wenfeng"));
        // First-word candidates (two syllables) likewise leave the rest.
        if let Some(word) = pool.iter().find(|c| c.text == "梁文") {
            assert_eq!(word.remaining.as_deref(), Some("feng"));
        }
        // The remaining pinyin can immediately be composed and chained again:
        // 梁 -> 文 (leaving feng) -> 锋.
        let rest = engine.candidate_pool("wenfeng", 9);
        let wen = rest
            .iter()
            .find(|c| c.text == "文")
            .unwrap_or_else(|| panic!("missing 文 in remaining pool: {rest:?}"));
        assert_eq!(wen.remaining.as_deref(), Some("feng"));
        let feng = engine.candidate_pool("feng", 9);
        assert!(
            feng.iter().any(|c| c.text == "锋"),
            "remaining pool missing 锋: {feng:?}"
        );
        // A multi-character first-word selection keeps the rest as one unit,
        // so undoing that selection restores all of its pinyin at once.
        let sentence = engine.candidate_pool("jintiantianqihenhao", 9);
        let today = sentence
            .iter()
            .find(|c| c.text == "今天")
            .unwrap_or_else(|| panic!("missing first word 今天: {sentence:?}"));
        assert_eq!(today.remaining.as_deref(), Some("tianqihenhao"));
        // Full-sentence candidates keep no suffix; single-syllable picks commit all.
        let full = engine.candidate_pool("zheshishenmeenglish", 9);
        assert_eq!(full[0].text, "这是什么english");
        assert_eq!(full[0].remaining, None);
        let short = engine.candidate_pool("liang", 9);
        assert!(short.iter().all(|c| c.remaining.is_none()));
    }

    #[test]
    fn person_name_mode_suggests_chinese_and_foreign_names() {
        let engine = PinyinEngine::default();
        for (input, expected) in [
            ("liangwenfeng", "梁文锋"),
            ("zhangwenhao", "张文浩"),
            ("zhouwenjie", "周文杰"),
            ("liuwuzhou", "刘武周"),
            ("doujiande", "窦建德"),
            ("zhugeliang", "诸葛亮"),
            ("wangxiuying", "王秀英"),
            ("chencuiping", "陈翠萍"),
        ] {
            let names = engine.person_name_candidates(input, 96);
            assert!(
                names.iter().any(|c| c.text == expected),
                "{input} missing {expected}; got {:?}",
                names.iter().take(20).map(|c| c.text.as_str()).collect::<Vec<_>>()
            );
        }
        for (input, expected) in [
            ("maikeer", "迈克尔"),
            ("muhanmode", "穆罕默德"),
            ("aihamaide", "艾哈迈德"),
            ("ali", "阿里"),
        ] {
            let names = engine.person_name_candidates(input, 40);
            assert!(
                names.iter().any(|c| c.text == expected),
                "{input} missing {expected}; got {:?}",
                names.iter().take(10).map(|c| c.text.as_str()).collect::<Vec<_>>()
            );
        }
        // Name candidates are complete selections, not partial chain segments.
        let names = engine.person_name_candidates("liangwenfeng", 20);
        assert!(names.iter().all(|c| c.remaining.is_none()));
    }

    #[test]
    fn explicit_apostrophes_constrain_syllables() {
        let got = texts("xi'an", 10);
        assert!(got.iter().any(|w| w == "西安"), "got {got:?}");
        let got = texts("xian", 10);
        assert!(got.iter().any(|w| w == "先" || w == "现" || w == "西安"), "got {got:?}");
        // Trailing/repeated apostrophes are common while typing and must not
        // make the candidate list disappear.
        let trailing = texts("xi'", 10);
        assert!(!trailing.is_empty(), "trailing apostrophe cleared candidates");
        let repeated = texts("xi''an", 10);
        assert!(repeated.iter().any(|w| w == "西安"), "got {repeated:?}");
        let long_explicit = texts("wo'yao'qu'chi'fan", 10);
        assert_eq!(
            long_explicit.first().map(String::as_str),
            Some("我要去吃饭"),
            "got {long_explicit:?}"
        );
    }

    #[test]
    fn long_pinyin_is_segmented_and_composed() {
        let got = texts("woyaoquchifan", 9);
        assert_eq!(got.first().map(String::as_str), Some("我要去吃饭"), "got {got:?}");
        let got = texts("jintiantianqihenhao", 9);
        assert_eq!(got.first().map(String::as_str), Some("今天天气很好"), "got {got:?}");
        let got = texts("womenyiqiquchifanba", 9);
        assert_eq!(
            got.first().map(String::as_str),
            Some("我们一起去吃饭吧"),
            "got {got:?}"
        );
        // An incomplete final syllable on a long input still yields completion
        // candidates instead of clearing the window.
        let got = texts("jintiantianqihenh", 9);
        assert!(
            got.iter().any(|w| w == "今天天气很好"),
            "got {got:?}"
        );
    }

    #[test]
    fn legacy_old_counts_do_not_bury_default_zheshi_candidate() {
        let mut user = UserModel::default();
        for (word, count) in [("这时", 6), ("这", 2), ("是", 2), ("我们", 2), ("什么", 1), ("我", 1)] {
            user.counts.insert(
                word.to_owned(),
                crate::user_model::Stat {
                    count,
                    last_used: crate::user_model::now_secs(),
                    recent: Vec::new(),
                },
            );
        }
        let engine = PinyinEngine::default().with_user_model(user);
        let got: Vec<String> = engine
            .candidates("zheshi", Some(50))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(got.first().map(String::as_str), Some("这是"), "got {got:?}");
    }

    #[test]
    fn incomplete_tail_is_completion_quality() {
        let engine = PinyinEngine::default();
        let candidates = engine.candidates("wom", Some(10));
        let top = &candidates[0];
        assert_eq!(top.text, "我们");
        assert_eq!(top.quality, MatchQuality::Completion);
    }

    #[test]
    fn single_letter_lists_chars() {
        let got = texts("n", 10);
        assert!(got.iter().any(|w| w == "你"), "got {got:?}");
        assert!(got.iter().all(|w| w.chars().count() == 1));
    }

    #[test]
    fn user_model_boosts_learned_word_and_predicts() {
        let plain = PinyinEngine::default();
        let before = plain
            .candidates("wj", Some(50))
            .into_iter()
            .find(|c| c.text == "我家")
            .expect("我家 should be a candidate");
        assert!(!before.learned);

        let mut engine = PinyinEngine::default();
        engine.user_model_mut().record("我家");
        let after = engine
            .candidates("wj", Some(50))
            .into_iter()
            .find(|c| c.text == "我家")
            .expect("我家 should still be a candidate");
        assert!(after.learned);
        assert!(after.score > before.score);

        engine.commit("我们");
        assert_eq!(engine.last_committed.as_deref(), Some("我们"));
        let predictions = engine.predictions(3);
        assert!(!predictions.is_empty());
    }

    #[test]
    fn invalid_input_is_ignored() {
        assert!(texts("", 5).is_empty());
        assert!(texts("w1", 5).is_empty());
        assert!(texts("'", 5).is_empty());
    }

    #[test]
    fn mixed_pinyin_and_literal_chunks_compose_together() {
        let got = texts("zhe'shi'shen'me'english", 9);
        assert_eq!(
            got.first().map(String::as_str),
            Some("这是什么english"),
            "got {got:?}"
        );
        // Same result without the user typing any apostrophes.
        let got = texts("zheshishenmeenglish", 9);
        assert_eq!(
            got.first().map(String::as_str),
            Some("这是什么english"),
            "got {got:?}"
        );
        let got = texts("wo'yao'python", 9);
        assert!(got.iter().any(|w| w == "我要python"), "got {got:?}");
        let got = texts("woyaopython", 9);
        assert!(got.iter().any(|w| w == "我要python"), "got {got:?}");
        // Literal chunks are generic, not tied to English words or casing.
        let got = texts("zhe'shi'xyz", 9);
        assert_eq!(got.first().map(String::as_str), Some("这是xyz"), "got {got:?}");
        let got = texts("zheshixyz", 9);
        assert_eq!(got.first().map(String::as_str), Some("这是xyz"), "got {got:?}");
    }

    #[test]
    fn composition_display_auto_segments_syllables() {
        assert_eq!(format_composition("zheshi"), "zhe'shi");
        assert_eq!(
            format_composition("zheshishenmeenglish"),
            "zhe'shi'shen'me'english"
        );
        assert_eq!(format_composition("woyaoquchifan"), "wo'yao'qu'chi'fan");
        assert_eq!(format_composition("i"), "i");
        assert_eq!(format_composition("helloworld"), "helloworld");
        assert_eq!(format_composition("z"), "z");
        assert_eq!(
            format_composition("jintiantianqihenh"),
            "jin'tian'tian'qi'hen'h"
        );
    }

    #[test]
    fn newly_learned_name_is_injected_and_promoted_immediately() {
        let mut engine = PinyinEngine::default();
        let now = crate::user_model::now_secs();
        engine
            .user_model_mut()
            .record_selection("liuhuchen", "刘虎臣", 3, None, None, now);
        let results = engine.candidates("liuhuchen", Some(10));
        let got: Vec<&str> = results.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(got.first().copied(), Some("刘虎臣"), "got {got:?}");
        let candidate = engine
            .candidates("liuhuchen", Some(10))
            .into_iter()
            .next()
            .unwrap();
        assert!(candidate.learned);
        let names = engine.person_name_candidates("liuhuchen", 24);
        assert_eq!(
            names.first().map(|c| c.text.as_str()),
            Some("刘虎臣"),
            "name mode should promote the learned name too: {:?}",
            names.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );

        engine
            .user_model_mut()
            .record_selection("zhangjieyao", "张杰瑶", 2, None, None, now + 1);
        let got = engine.candidates("zhangjieyao", Some(10));
        assert_eq!(
            got.first().map(|c| c.text.as_str()),
            Some("张杰瑶"),
            "got {:?}",
            got.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        let names = engine.person_name_candidates("zhangjieyao", 24);
        assert_eq!(
            names.first().map(|c| c.text.as_str()),
            Some("张杰瑶"),
            "name mode got {:?}",
            names.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn segmented_chain_learns_all_local_parts_and_full_phrase() {
        let mut engine = PinyinEngine::default();
        engine.commit_with_context("zhang", "张", 2, None);
        engine.commit_with_context("jie", "杰", 2, None);
        let chain = vec![
            ("张".to_string(), "zhang".to_string()),
            ("杰".to_string(), "jie".to_string()),
        ];
        engine.learn_partial_prefix(&chain, 2, None);
        engine.finish_chain(&chain, "yao", "瑶", 2, None);
        for (input, expected) in [
            ("zhang", "张"),
            ("zhangjie", "张杰"),
            ("jieyao", "杰瑶"),
            ("zhangjieyao", "张杰瑶"),
        ] {
            let got = engine.candidates(input, Some(8));
            assert_eq!(
                got.first().map(|c| c.text.as_str()),
                Some(expected),
                "{input} got {:?}",
                got.iter().map(|c| &c.text).collect::<Vec<_>>()
            );
        }

        // 张 + 杰尧 (one segment covering the rest) must also work.
        let mut engine = PinyinEngine::default();
        engine.commit_with_context("zhang", "张", 2, None);
        let chain = vec![("张".to_string(), "zhang".to_string())];
        engine.finish_chain(&chain, "jieyao", "杰尧", 2, None);
        for (input, expected) in [("jieyao", "杰尧"), ("zhangjieyao", "张杰尧")] {
            let got = engine.candidates(input, Some(8));
            assert_eq!(
                got.first().map(|c| c.text.as_str()),
                Some(expected),
                "{input} got {:?}",
                got.iter().map(|c| &c.text).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn segmented_prefix_chain_suggests_word_prefix_and_learns_suffixes() {
        let engine = PinyinEngine::default();
        let pool = engine.candidate_pool("longjiangzhujiaofan", 9);
        let longjiang = pool
            .iter()
            .find(|c| c.text == "龙江")
            .unwrap_or_else(|| panic!("missing 龙江: {pool:?}"));
        assert_eq!(longjiang.remaining.as_deref(), Some("zhujiaofan"));

        let rest = engine.candidate_pool("zhujiaofan", 9);
        let pos = rest
            .iter()
            .position(|c| c.text == "猪脚")
            .unwrap_or_else(|| panic!("missing 猪脚: {rest:?}"));
        assert!(
            pos < 9,
            "猪脚 should be prioritized on the first page: {:?}",
            rest.iter().take(12).map(|c| &c.text).collect::<Vec<_>>()
        );
        assert_eq!(rest[pos].remaining.as_deref(), Some("fan"));
        let fan = engine.candidate_pool("fan", 9);
        assert!(fan.iter().any(|c| c.text == "饭"), "missing 饭: {fan:?}");

        // Finishing 龙江 + 猪脚 + 饭 learns the prefix, suffix 猪脚饭 and the
        // complete 龙江猪脚饭 phrase.
        let mut engine = PinyinEngine::default();
        engine.commit_with_context("longjiang", "龙江", 0, None);
        let chain = vec![
            ("龙江".to_string(), "longjiang".to_string()),
            ("猪脚".to_string(), "zhujiao".to_string()),
        ];
        engine.learn_partial_prefix(&chain, 0, None);
        engine.finish_chain(&chain, "fan", "饭", 0, None);
        for (input, expected) in [
            ("longjiangzhujiao", "龙江猪脚"),
            ("zhujiaofan", "猪脚饭"),
            ("longjiangzhujiaofan", "龙江猪脚饭"),
        ] {
            let got = engine.candidates(input, Some(8));
            assert_eq!(
                got.first().map(|c| c.text.as_str()),
                Some(expected),
                "{input} got {:?}",
                got.iter().map(|c| &c.text).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn raw_commit_drops_display_separators() {
        assert_eq!(
            raw_commit_text("chuang'qian'ming'ye'guang"),
            "chuangqianmingyeguang"
        );
        assert_eq!(raw_commit_text("liangwenfeng"), "liangwenfeng");
    }

    #[test]
    fn composition_caret_skips_display_separators() {
        let raw = "chuangqianmingye";
        let display = format_composition(raw);
        assert_eq!(display, "chuang'qian'ming'ye");
        assert_eq!(composition_caret_offset(raw, 0, &display), 0);
        assert_eq!(composition_caret_offset(raw, 6, &display), 6);
        assert_eq!(composition_caret_offset(raw, 7, &display), 8);
        assert_eq!(
            composition_caret_offset(raw, raw.chars().count(), &display),
            display.chars().count()
        );
    }

    #[test]
    fn plain_literal_words_do_not_become_chinese_prefix_plus_literal() {
        let got = texts("helloworld", 5);
        assert_eq!(
            got.first().map(String::as_str),
            Some("helloworld"),
            "got {got:?}"
        );
        let got = texts("hello", 5);
        assert_eq!(got.first().map(String::as_str), Some("hello"), "got {got:?}");
    }

    #[test]
    fn arbitrary_literal_input_has_raw_fallback() {
        let got = texts("i", 5);
        assert_eq!(got.first().map(String::as_str), Some("i"), "got {got:?}");
        let got = texts("qwrt", 5);
        assert_eq!(got.first().map(String::as_str), Some("qwrt"), "got {got:?}");
        let got = texts("hello", 20);
        assert!(got.iter().any(|w| w == "hello"), "got {got:?}");
        // Apostrophes are segmentation markers, not part of the committed text.
        let got = texts("hello'world", 5);
        assert!(got.iter().any(|w| w == "helloworld"), "got {got:?}");
    }

    #[test]
    fn zheshi_prefers_demonstrative_compound() {
        let engine = PinyinEngine::default();
        let got: Vec<String> = engine
            .candidates("zheshi", Some(50))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert_eq!(got.first().map(String::as_str), Some("这是"), "got {got:?}");
        assert!(got.contains(&"这时".to_string()), "got {got:?}");
    }

    #[test]
    fn choosing_non_first_candidate_teaches_engine() {
        let mut engine = PinyinEngine::default();
        let before = engine.candidates("zheshi", Some(50));
        assert_eq!(before[0].text, "这是");
        let from = before[0].text.clone();
        let rank = before
            .iter()
            .position(|c| c.text == "这时")
            .unwrap_or(1)
            .max(1);
        let now = crate::user_model::now_secs();
        engine
            .user_model_mut()
            .record_selection("zheshi", "这时", rank, Some(&from), None, now);
        engine
            .user_model_mut()
            .record_selection("zheshi", "这时", rank, Some(&from), None, now);
        let after = engine.candidates("zheshi", Some(50));
        assert_eq!(after[0].text, "这时", "got {:?}", after.iter().map(|c| &c.text).collect::<Vec<_>>());
        assert!(after[0].learned);
    }

    #[test]
    fn committed_transitions_power_predictions() {
        let mut engine = PinyinEngine::default();
        engine.commit("我们");
        engine.commit_with_context("xuyao", "需要", 0, None);
        engine.commit("我们");
        let predictions = engine.predictions(5);
        assert_eq!(
            predictions.first().map(String::as_str),
            Some("需要"),
            "got {predictions:?}"
        );
    }

    #[test]
    fn fuzzy_pinyin_handles_flat_retroflex_and_typos() {
        let engine = PinyinEngine::default();
        // sh -> s / zh -> z confusion.
        let got: Vec<String> = engine
            .candidates("zhesi", Some(30))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert!(got.contains(&"这是".to_string()), "got {got:?}");
        let got: Vec<String> = engine
            .candidates("zeshi", Some(30))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert!(got.contains(&"这是".to_string()), "got {got:?}");
        // Adjacent key transposition typo.
        let got: Vec<String> = engine
            .candidates("zhehsi", Some(30))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert!(got.contains(&"这是".to_string()), "got {got:?}");
        // zh -> z confusion on a longer word.
        let got: Vec<String> = engine
            .candidates("zongguo", Some(30))
            .into_iter()
            .map(|c| c.text)
            .collect();
        assert!(got.contains(&"中国".to_string()), "got {got:?}");
    }
}
