//! Simple next-word associations (联想) backed by a bundled bigram table.

use once_cell::sync::Lazy;
use std::collections::HashMap;

const RAW: &str = include_str!("../../../assets/dict/bigrams.tsv");

type Table = HashMap<&'static str, Vec<(&'static str, u32)>>;

static TABLE: Lazy<Table> = Lazy::new(|| {
    let mut table: Table = HashMap::new();
    for line in RAW.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line.split('\t');
        let (Some(word), Some(next), Some(score)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        table
            .entry(word)
            .or_default()
            .push((next, score.parse().unwrap_or(1)));
    }
    for list in table.values_mut() {
        list.sort_by(|a, b| b.1.cmp(&a.1));
    }
    table
});

/// Return follow-up words after `word`, most common first.
pub fn predictions(word: &str, limit: usize) -> Vec<String> {
    TABLE
        .get(word)
        .map(|list| {
            list.iter()
                .take(limit)
                .map(|(next, _)| (*next).to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Add a learned pair at memory level (not persisted; persistence comes later).
pub fn has_associations(word: &str) -> bool {
    TABLE.contains_key(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_bigrams_return_followups() {
        let got = predictions("我们", 5);
        assert!(!got.is_empty());
        assert!(has_associations("我们"));
        assert!(predictions("不存在的词", 5).is_empty());
    }
}
