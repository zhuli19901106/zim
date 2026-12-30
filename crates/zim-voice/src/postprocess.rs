//! Lightweight, deterministic transcript tidying: OpenCC Traditional→Simplified
//! conversion, subtitle-residue removal, filler removal, repeated-word collapse,
//! simple spoken self-corrections and paragraph grouping. No model downloads or
//! network calls.

use std::collections::HashMap;
use std::sync::OnceLock;

fn is_han(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
}

struct Simplifier {
    chars: HashMap<char, char>,
    phrases: HashMap<char, Vec<(Vec<char>, Vec<char>)>>,
}

static SIMPLIFIER: OnceLock<Simplifier> = OnceLock::new();

fn simplifier() -> &'static Simplifier {
    SIMPLIFIER.get_or_init(|| {
        let mut chars = HashMap::new();
        for line in include_str!("../../../assets/opencc/TSCharacters.txt").lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, values)) = line.split_once('\t') else {
                continue;
            };
            let mut key_chars = key.chars();
            let (Some(from), None) = (key_chars.next(), key_chars.next()) else {
                continue;
            };
            if let Some(to) = values
                .split_whitespace()
                .next()
                .and_then(|value| value.chars().next())
            {
                chars.insert(from, to);
            }
        }
        let mut phrases: HashMap<char, Vec<(Vec<char>, Vec<char>)>> = HashMap::new();
        for line in include_str!("../../../assets/opencc/TSPhrases.txt").lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, values)) = line.split_once('\t') else {
                continue;
            };
            let key_chars: Vec<char> = key.chars().collect();
            let Some(value) = values.split_whitespace().next() else {
                continue;
            };
            if key_chars.len() < 2 || value.is_empty() {
                continue;
            }
            phrases
                .entry(key_chars[0])
                .or_default()
                .push((key_chars, value.chars().collect()));
        }
        for options in phrases.values_mut() {
            options.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        }
        Simplifier { chars, phrases }
    })
}

/// Convert Traditional Chinese to Simplified using OpenCC's TSCharacters and
/// TSPhrases tables (Apache-2.0), applied in-process with longest phrase match.
pub fn to_simplified(text: &str) -> String {
    let table = simplifier();
    let input: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < input.len() {
        let mut matched = false;
        if let Some(options) = table.phrases.get(&input[i]) {
            for (key, value) in options {
                if i + key.len() <= input.len() && input[i..i + key.len()] == key[..] {
                    out.extend(value.iter());
                    i += key.len();
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            let c = input[i];
            out.push(*table.chars.get(&c).unwrap_or(&c));
            i += 1;
        }
    }
    out
}

/// Remove subtitle-creator artifacts such as `(字幕:xxx)` and credit lines.
fn strip_subtitle_residue(text: &str) -> String {
    let mut lines_out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if line.chars().count() <= 60
            && (line.contains("字幕由")
                || line.contains("字幕制作")
                || lower.contains("amara.org"))
        {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut cleaned = String::new();
        let mut i = 0usize;
        while i < chars.len() {
            let c = chars[i];
            let close = match c {
                '(' => Some(')'),
                '（' => Some('）'),
                '[' => Some(']'),
                '【' => Some('】'),
                _ => None,
            };
            if let Some(close) = close {
                if chars.get(i + 1) == Some(&'字') && chars.get(i + 2) == Some(&'幕') {
                    i += 3;
                    while i < chars.len() && chars[i] != close {
                        i += 1;
                    }
                    if i < chars.len() {
                        i += 1;
                    }
                    continue;
                }
            }
            cleaned.push(c);
            i += 1;
        }
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() {
            lines_out.push(cleaned.to_owned());
        }
    }
    lines_out.join("\n")
}

fn normalize_spaces(text: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for c in text.replace("\r\n", "\n").replace('\r', "\n").chars() {
        if c == ' ' || c == '\t' || c == '\u{3000}' {
            pending_space = true;
            continue;
        }
        if pending_space {
            let previous = out.chars().last();
            let drop_space = previous.is_some_and(|p| {
                (is_han(p) && is_han(c)) || (is_han(p) && c == ',') || (p == ',' && is_han(c))
            });
            if !out.is_empty() && !out.ends_with('\n') && !drop_space {
                out.push(' ');
            }
            pending_space = false;
        }
        out.push(c);
    }
    out
}

fn is_clause_delimiter(c: char) -> bool {
    matches!(c, '，' | ',' | '。' | '！' | '？' | '!' | '?' | '；' | ';' | '\n')
}

fn split_clauses(text: &str) -> Vec<(String, Option<char>)> {
    let mut out = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if is_clause_delimiter(c) {
            out.push((current.trim().to_owned(), Some(c)));
            current.clear();
        } else {
            current.push(c);
        }
    }
    if !current.trim().is_empty() {
        out.push((current.trim().to_owned(), None));
    }
    out
}

fn is_filler_only(clause: &str) -> bool {
    let trimmed = clause.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.chars().all(|c| matches!(c, '嗯' | '呃' | '唔' | '额')) {
        return true;
    }
    matches!(
        trimmed,
        "那个" | "这个" | "就是" | "然后" | "就是说" | "所以说"
    )
}

fn strip_leading_correction(clause: &str) -> Option<String> {
    for prefix in ["应该是", "而是", "其实是", "是"] {
        if let Some(rest) = clause.strip_prefix(prefix) {
            return Some(rest.trim().to_owned());
        }
    }
    None
}

fn collapse_repeats(clause: &str) -> String {
    let chars: Vec<char> = clause.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let mut collapsed = None;
        for len in (2..=4).rev() {
            if i + 2 * len <= chars.len()
                && chars[i..i + len] == chars[i + len..i + 2 * len]
                && chars[i..i + len].iter().all(|c| is_han(*c))
            {
                collapsed = Some(len);
                break;
            }
        }
        if let Some(len) = collapsed {
            for c in &chars[i..i + len] {
                out.push(*c);
            }
            i += 2 * len;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Apply conservative spoken-language cleanup and paragraph grouping.
pub fn polish_transcript(text: &str) -> String {
    let cleaned = strip_subtitle_residue(text.trim());
    let simplified = to_simplified(&cleaned);
    let normalized = normalize_spaces(simplified.trim());
    if normalized.is_empty() {
        return String::new();
    }
    let mut lines_out: Vec<String> = Vec::new();
    for raw_line in normalized.split('\n') {
        let raw_line = raw_line.trim();
        if raw_line.is_empty() {
            continue;
        }
        let mut clauses = split_clauses(raw_line);
        // Drop spoken filler clauses.
        clauses.retain(|(clause, _)| !is_filler_only(clause));

        // Spoken self-corrections:
        //   "不是X，是Y"            -> "Y"
        //   "X，我说错了，是Y"      -> "Y"
        let mut i = 0usize;
        while i < clauses.len() {
            let clause = clauses[i].0.clone();
            let is_negative = (clause.starts_with("不是") || clause == "不对")
                && clause.chars().count() <= 14;
            let is_mistake = clause.contains("我说错了") || clause == "说错了";
            if (is_negative || is_mistake) && i + 1 < clauses.len() {
                if let Some(fixed) = strip_leading_correction(&clauses[i + 1].0) {
                    if !fixed.is_empty() {
                        let delimiter = clauses[i + 1].1;
                        if is_mistake && i > 0 {
                            // Replace the previous (wrong) clause with the fix.
                            clauses[i - 1].0 = fixed;
                            clauses[i - 1].1 = delimiter;
                            clauses.drain(i..=i + 1);
                            continue;
                        }
                        clauses[i].0 = fixed;
                        clauses[i].1 = delimiter;
                        clauses.remove(i + 1);
                        continue;
                    }
                }
            }
            i += 1;
        }

        let mut rebuilt = String::new();
        for (clause, delimiter) in clauses {
            let tuned = collapse_repeats(&clause);
            rebuilt.push_str(&tuned);
            if let Some(d) = delimiter {
                if !rebuilt.ends_with('\n') {
                    rebuilt.push(d);
                }
            }
        }
        // Normalize to sentences and group paragraphs (up to 2 sentences or
        // around 90 characters per paragraph).
        let mut sentence = String::new();
        let mut paragraph = String::new();
        let mut sentences_in_paragraph = 0usize;
        let flush_sentence = |sentence: &mut String,
                                  paragraph: &mut String,
                                  sentences_in_paragraph: &mut usize,
                                  lines_out: &mut Vec<String>| {
            if sentence.trim().is_empty() {
                sentence.clear();
                return;
            }
            paragraph.push_str(sentence.trim());
            sentence.clear();
            *sentences_in_paragraph += 1;
            if *sentences_in_paragraph >= 2 || paragraph.chars().count() >= 90 {
                lines_out.push(std::mem::take(paragraph));
                *sentences_in_paragraph = 0;
            }
        };
        for c in rebuilt.chars() {
            sentence.push(c);
            if matches!(c, '。' | '！' | '？' | '!' | '?' | '；' | ';') {
                flush_sentence(
                    &mut sentence,
                    &mut paragraph,
                    &mut sentences_in_paragraph,
                    &mut lines_out,
                );
            }
        }
        flush_sentence(
            &mut sentence,
            &mut paragraph,
            &mut sentences_in_paragraph,
            &mut lines_out,
        );
        if !paragraph.trim().is_empty() {
            lines_out.push(paragraph.trim().to_owned());
        }
    }
    lines_out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_fillers_and_spoken_self_corrections() {
        let got = polish_transcript("嗯，明天星期三，我说错了，是星期四。然后我们去看电影。");
        assert!(!got.contains('嗯'), "got {got}");
        assert!(!got.contains("星期三"), "got {got}");
        assert!(!got.contains("我说错了"), "got {got}");
        assert!(got.contains("星期四"), "got {got}");
        assert!(got.contains("然后我们去看电影"), "got {got}");
    }

    #[test]
    fn replaces_wrong_clause_with_fix() {
        let got = polish_transcript("不是这个，是那个。");
        assert_eq!(got, "那个。");
    }

    #[test]
    fn collapses_repeated_multi_character_words() {
        let got = polish_transcript("我们我们去吃饭。");
        assert_eq!(got, "我们去吃饭。");
        assert_eq!(polish_transcript("谢谢。"), "谢谢。");
    }

    #[test]
    fn splits_long_text_into_paragraphs() {
        let text = "今天天气不错。我们下午去公园。晚上一起吃饭。然后回家休息。";
        let got = polish_transcript(text);
        assert!(got.lines().count() >= 2, "got {got}");
    }

    #[test]
    fn normalizes_cjk_spaces_but_keeps_english_words() {
        assert_eq!(polish_transcript("你 好 world"), "你好 world");
    }

    #[test]
    fn converts_traditional_chinese_to_simplified() {
        assert_eq!(
            polish_transcript("床前明月光，疑是地上霜。舉頭望明月，低頭思故鄉。"),
            "床前明月光，疑是地上霜。举头望明月，低头思故乡。"
        );
        assert_eq!(
            to_simplified("風見明月光，一世地上中，取頭望明月，地頭四股箱。"),
            "风见明月光，一世地上中，取头望明月，地头四股箱。"
        );
    }

    #[test]
    fn strips_subtitle_artifacts_without_touching_real_speech() {
        assert_eq!(
            polish_transcript("（字幕：J Chong）我 去 找 你"),
            "我去找你"
        );
        assert_eq!(
            polish_transcript("今天天气不错。\n字幕由 Amara.org 社区提供"),
            "今天天气不错。"
        );
        assert_eq!(polish_transcript("我想问字幕在哪里设置"), "我想问字幕在哪里设置");
    }
}
