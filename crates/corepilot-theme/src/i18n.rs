use gpui_kit::{Global, SharedString};
use serde::{Deserialize, Serialize};

/// Application UI language. Chinese-first (`Zh`) by default.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    #[default]
    Zh,
    En,
}

impl Global for Lang {}

impl Lang {
    #[inline]
    pub const fn is_zh(self) -> bool {
        matches!(self, Self::Zh)
    }

    #[inline]
    pub const fn is_en(self) -> bool {
        matches!(self, Self::En)
    }

    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Zh => Self::En,
            Self::En => Self::Zh,
        }
    }

    #[inline]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }
}

/// Zero-allocation static bilingual string selector.
#[inline]
pub const fn tf(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

/// Owned bilingual string selector returning a GPUI [`SharedString`].
#[inline]
pub fn tf_string(lang: Lang, zh: impl Into<String>, en: impl Into<String>) -> SharedString {
    match lang {
        Lang::Zh => SharedString::from(zh.into()),
        Lang::En => SharedString::from(en.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_selection_works() {
        assert_eq!(tf(Lang::Zh, "性能核心", "Core Matrix"), "性能核心");
        assert_eq!(tf(Lang::En, "性能核心", "Core Matrix"), "Core Matrix");
        assert_eq!(
            tf_string(Lang::Zh, "核心 0", "Core 0").as_ref(),
            "核心 0"
        );
        assert_eq!(
            tf_string(Lang::En, "核心 0", "Core 0").as_ref(),
            "Core 0"
        );
        assert_eq!(Lang::default(), Lang::Zh);
        assert_eq!(Lang::Zh.toggle(), Lang::En);
        assert_eq!(Lang::En.toggle(), Lang::Zh);
    }
}
