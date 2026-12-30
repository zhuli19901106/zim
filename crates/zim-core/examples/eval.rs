use std::fs;
use std::path::PathBuf;
use zim_core::engine::{EngineSettings, PinyinEngine};

fn main() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/eval/pinyin_eval.tsv");
    let text = fs::read_to_string(&path).expect("read evaluation set");
    let engine = PinyinEngine::new(EngineSettings {
        page_size: 9,
        ..EngineSettings::default()
    });
    let mut total = 0usize;
    let mut top1 = 0usize;
    let mut top5 = 0usize;
    let mut failures = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line.split('\t');
        let input = cols.next().unwrap_or("").trim();
        let acceptable: Vec<&str> = cols
            .next()
            .unwrap_or("")
            .split('|')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if input.is_empty() || acceptable.is_empty() {
            continue;
        }
        let candidates: Vec<String> = engine
            .candidates(input, Some(9))
            .into_iter()
            .map(|c| c.text)
            .collect();
        total += 1;
        let hit1 = candidates
            .first()
            .is_some_and(|first| acceptable.contains(&first.as_str()));
        let hit5 = candidates
            .iter()
            .take(5)
            .any(|c| acceptable.contains(&c.as_str()));
        if hit1 {
            top1 += 1;
        }
        if hit5 {
            top5 += 1;
        }
        if !hit5 {
            failures.push(format!("{input}: expected {acceptable:?}, got {candidates:?}"));
        } else if !hit1 {
            failures.push(format!(
                "{input}: top1 miss (expected {acceptable:?}), top5 {candidates:?}"
            ));
        }
    }
    println!(
        "cases={total} top1={top1} ({:.1}%) top5={top5} ({:.1}%)",
        top1 as f64 * 100.0 / total.max(1) as f64,
        top5 as f64 * 100.0 / total.max(1) as f64
    );
    for failure in &failures {
        println!("  {failure}");
    }
}
