//! Product themes: red, black, silver-white and green.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeName {
    #[default]
    Green,
    Red,
    Silver,
    Black,
}

impl ThemeName {
    pub const ALL: [ThemeName; 4] = [
        ThemeName::Green,
        ThemeName::Red,
        ThemeName::Silver,
        ThemeName::Black,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeName::Green => "青绿",
            ThemeName::Red => "朱红",
            ThemeName::Silver => "银白",
            ThemeName::Black => "墨黑",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ThemeName::Green => "green",
            ThemeName::Red => "red",
            ThemeName::Silver => "silver",
            ThemeName::Black => "black",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemeName::Green => ThemeName::Red,
            ThemeName::Red => ThemeName::Silver,
            ThemeName::Silver => ThemeName::Black,
            ThemeName::Black => ThemeName::Green,
        }
    }

    pub fn palette(self) -> Theme {
        match self {
            ThemeName::Green => Theme {
                name: self,
                is_dark: false,
                bg: 0xF4F6F4,
                surface: 0xFFFFFF,
                surface_alt: 0xEBF1ED,
                text: 0x17211B,
                muted: 0x5F6F66,
                accent: 0x07C160,
                accent_hover: 0x06AD56,
                accent_ink: 0xFFFFFF,
                border: 0xDCE4DF,
                selection: 0xDDF6E8,
                danger: 0xD9483B,
            },
            ThemeName::Red => Theme {
                name: self,
                is_dark: false,
                bg: 0xF9F5F4,
                surface: 0xFFFFFF,
                surface_alt: 0xF4E9E7,
                text: 0x241716,
                muted: 0x77605D,
                accent: 0xD9483B,
                accent_hover: 0xC13A2E,
                accent_ink: 0xFFFFFF,
                border: 0xEBDAD7,
                selection: 0xFBE1DE,
                danger: 0xB3261E,
            },
            ThemeName::Silver => Theme {
                name: self,
                is_dark: false,
                bg: 0xF1F3F6,
                surface: 0xFFFFFF,
                surface_alt: 0xE6EAF0,
                text: 0x1C2430,
                muted: 0x64707F,
                accent: 0x3F5876,
                accent_hover: 0x334A64,
                accent_ink: 0xFFFFFF,
                border: 0xD8DEE7,
                selection: 0xDFE8F3,
                danger: 0xC0392B,
            },
            ThemeName::Black => Theme {
                name: self,
                is_dark: true,
                bg: 0x111214,
                surface: 0x1B1D20,
                surface_alt: 0x25282C,
                text: 0xF2F4F6,
                muted: 0x9AA3AD,
                accent: 0xF2F4F6,
                accent_hover: 0xD9DEE4,
                accent_ink: 0x111214,
                border: 0x343840,
                selection: 0x30353D,
                danger: 0xFF6B5E,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub name: ThemeName,
    pub is_dark: bool,
    pub bg: u32,
    pub surface: u32,
    pub surface_alt: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_ink: u32,
    pub border: u32,
    pub selection: u32,
    pub danger: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_themes_have_distinct_accents_and_valid_contrast() {
        let mut accents = std::collections::HashSet::new();
        for name in ThemeName::ALL {
            let theme = name.palette();
            assert_eq!(theme.name, name);
            assert_ne!(theme.text, theme.bg);
            assert_ne!(theme.accent, theme.bg);
            accents.insert(theme.accent);
        }
        assert_eq!(accents.len(), 4);
        assert!(ThemeName::Black.palette().is_dark);
        assert!(!ThemeName::Silver.palette().is_dark);
    }

    #[test]
    fn theme_serde_is_snake_case() {
        let yaml = serde_yaml::to_string(&ThemeName::Silver).unwrap();
        assert!(yaml.contains("silver"));
    }
}
