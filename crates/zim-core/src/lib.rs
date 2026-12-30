//! Lightweight Chinese pinyin IME engine and shared product model.

pub mod config;
pub mod dict;
pub mod engine;
pub(crate) mod names;
pub mod predictions;
pub mod punctuation;
pub mod symbols;
pub mod theme;
pub mod user_model;

pub use config::Config;
pub use engine::{
    composition_caret_offset, format_composition, raw_commit_text, Candidate, EngineSettings,
    MatchQuality, PinyinEngine,
};
pub use theme::{Theme, ThemeName};
