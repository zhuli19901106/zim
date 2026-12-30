//! Chinese punctuation conversion and auto-pairing.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolOutput {
    pub text: String,
    /// How many characters the caret should move left after inserting `text`.
    pub cursor_back: usize,
}

impl SymbolOutput {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cursor_back: 0,
        }
    }
}

/// Convert an ASCII symbol typed in Chinese mode.
///
/// Returns `None` when the symbol should be passed through unchanged.
pub fn convert_symbol(ch: char, chinese_mode: bool, auto_pair: bool) -> Option<SymbolOutput> {
    if !chinese_mode {
        return None;
    }
    match ch {
        ',' => Some(SymbolOutput::plain("，")),
        '.' => Some(SymbolOutput::plain("。")),
        '?' => Some(SymbolOutput::plain("？")),
        '!' => Some(SymbolOutput::plain("！")),
        ':' => Some(SymbolOutput::plain("：")),
        ';' => Some(SymbolOutput::plain("；")),
        '<' => Some(SymbolOutput::plain("《")),
        '>' => Some(SymbolOutput::plain("》")),
        '(' => Some(pair("（", "）", auto_pair)),
        ')' => Some(SymbolOutput::plain("）")),
        '[' => Some(pair("【", "】", auto_pair)),
        ']' => Some(SymbolOutput::plain("】")),
        '{' => Some(pair("「", "」", auto_pair)),
        '}' => Some(SymbolOutput::plain("」")),
        '"' => Some(pair("“", "”", auto_pair)),
        '\'' => Some(pair("‘", "’", auto_pair)),
        _ => None,
    }
}

/// Convert an ASCII character to its full-width form (for 全角 mode).
pub fn to_full_width(ch: char) -> Option<char> {
    if ch == ' ' {
        return Some('\u{3000}');
    }
    if ('!'..='~').contains(&ch) {
        return char::from_u32(ch as u32 + 0xFEE0);
    }
    None
}

fn pair(open: &str, close: &str, auto_pair: bool) -> SymbolOutput {
    if auto_pair {
        SymbolOutput {
            text: format!("{open}{close}"),
            cursor_back: close.chars().count(),
        }
    } else {
        SymbolOutput::plain(open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_basic_punctuation_in_chinese_mode() {
        let comma = convert_symbol(',', true, false).unwrap();
        assert_eq!(comma.text, "，");
        assert!(convert_symbol(',', false, true).is_none());
        assert_eq!(convert_symbol('?', true, false).unwrap().text, "？");
    }

    #[test]
    fn auto_pairs_with_caret_back() {
        let paren = convert_symbol('(', true, true).unwrap();
        assert_eq!(paren.text, "（）");
        assert_eq!(paren.cursor_back, 1);
        let single = convert_symbol('(', true, false).unwrap();
        assert_eq!(single.text, "（");
        assert_eq!(single.cursor_back, 0);
        let quote = convert_symbol('"', true, true).unwrap();
        assert_eq!(quote.text, "“”");
        assert_eq!(quote.cursor_back, 1);
    }

    #[test]
    fn passes_through_unrelated_symbols() {
        assert!(convert_symbol('-', true, true).is_none());
        assert!(convert_symbol('@', true, true).is_none());
    }

    #[test]
    fn converts_ascii_to_full_width() {
        assert_eq!(to_full_width('a'), Some('ａ'));
        assert_eq!(to_full_width('Z'), Some('Ｚ'));
        assert_eq!(to_full_width('1'), Some('１'));
        assert_eq!(to_full_width(','), Some('，'));
        assert_eq!(to_full_width(' '), Some('\u{3000}'));
        assert_eq!(to_full_width('中'), None);
    }
}
