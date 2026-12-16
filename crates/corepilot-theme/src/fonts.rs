use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use gpui_kit::{App, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, Global, SharedString};

/// Internal typographic family name embedded inside `HarmonyOS_Sans_*.ttf` (Latin subset: five
/// weights, no CJK).
pub const HARMONY_SANS_FAMILY: &str = "HarmonyOS Sans";
/// Family name inside `HarmonyOS_Sans_SC_*.ttf`: the same Latin (same advances, tabular digits,
/// hair space) plus Simplified Chinese, in Regular, Medium and Bold.
pub const HARMONY_SC_FAMILY: &str = "HarmonyOS Sans SC";

const HARMONY_LIGHT: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_Light.ttf");
const HARMONY_REGULAR: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_Regular.ttf");
const HARMONY_MEDIUM: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_Medium.ttf");
const HARMONY_BOLD: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_Bold.ttf");
const HARMONY_BLACK: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_Black.ttf");
const HARMONY_SC_REGULAR: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_SC_Regular.ttf");
const HARMONY_SC_MEDIUM: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_SC_Medium.ttf");
const HARMONY_SC_BOLD: &[u8] = include_bytes!("../assets/fonts/HarmonyOS_Sans_SC_Bold.ttf");

/// Ordered Windows DirectWrite CJK fallback families.
///
/// `Microsoft YaHei UI` / `Microsoft YaHei` (`msyh.ttc` Regular 400 + `msyhbd.ttc` Bold 700)
/// ship on every Windows 10/11 PC as static TrueType-hinted CJK faces with crisp strokes at
/// every DPI.
///
/// Deliberately excludes `"Noto Sans SC"` because Windows installs Google Fonts' variable
/// font `NotoSansSC-VF.ttf` under that family name with default `OS/2 usWeightClass = 100`
/// (`Thin`), which `gpui-fast`'s DirectWrite fallback resolver binds as 1px hairline strokes
/// with RGB ClearType fringing.
const CJK_FALLBACK_CANDIDATES: &[&str] = &[
    "Microsoft YaHei UI",
    "微软雅黑",
    "Microsoft YaHei",
    "Segoe UI",
];

const CODE_CANDIDATES: &[&str] = &["Cascadia Mono", "Consolas", "JetBrains Mono"];

/// The primary family, best first. The Chinese cut leads: the framework resolves fallback
/// families from the system's fonts only, so a bundled face draws Chinese only as the primary
/// family, never as a fallback of the Latin subset.
const SANS_FALLBACK_CANDIDATES: &[&str] = &[
    HARMONY_SC_FAMILY,
    HARMONY_SANS_FAMILY,
    "Microsoft YaHei UI",
    "微软雅黑",
    "Microsoft YaHei",
    "Segoe UI",
    ".SystemUIFont",
];

/// Resolved application font stack registered as a GPUI [`Global`].
///
/// Matches *Arknights: Endfield* typography: `HarmonyOS Sans` + `tnum` tabular figures
/// (with static TrueType-hinted `Microsoft YaHei UI` CJK fallback) for both prose and
/// telemetry numerals (`mono`), reserving fixed-pitch `code` strictly for raw hex dumps
/// or diagnostic logs.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EndfieldFonts {
    /// Primary proportional sans family: bundled `HarmonyOS Sans SC` (Latin and Chinese in
    /// Regular, Medium and Bold).
    pub sans: SharedString,
    /// The Latin subset `HarmonyOS Sans`, the only family with the Light and the Black cut:
    /// `family_for` hands it out for those weights.
    pub latin: SharedString,
    /// Primary telemetry & numeral family — intentionally resolves to `HarmonyOS Sans`
    /// (same as `sans`) so all HUD headers, readouts, and counters use Endfield typography
    /// with OpenType `tnum` tabular figures rather than clunky monospace fonts.
    pub mono: SharedString,
    /// Fixed-pitch monospace family (`Cascadia Mono` / `Consolas` / `sans` fallback)
    /// reserved exclusively for raw hex registers or diagnostic logs.
    pub code: SharedString,
    /// Ordered installed static CJK fallback list for missing-glyph shaping (`Microsoft YaHei UI` first).
    pub cjk_fallbacks: FontFallbacks,
}

impl Global for EndfieldFonts {}

impl Default for EndfieldFonts {
    fn default() -> Self {
        Self {
            sans: SharedString::new_static(HARMONY_SANS_FAMILY),
            latin: SharedString::new_static(HARMONY_SANS_FAMILY),
            mono: SharedString::new_static(HARMONY_SANS_FAMILY),
            code: SharedString::new_static(HARMONY_SANS_FAMILY),
            cjk_fallbacks: FontFallbacks::default(),
        }
    }
}

impl EndfieldFonts {
    /// Returns the registered global [`EndfieldFonts`] or falls back cleanly.
    #[inline]
    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Returns a cloned copy if registered, or default fallback fonts.
    #[inline]
    pub fn try_global(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    /// The family that has a cut for `weight`: the primary one from Regular to Bold, the Latin
    /// subset for the Light and the Black end (the primary family has neither, and the nearest
    /// cut it would give instead is a visibly different weight).
    pub fn family_for(&self, weight: FontWeight) -> SharedString {
        if (350.0..=750.0).contains(&weight.0) {
            self.sans.clone()
        } else {
            self.latin.clone()
        }
    }

    /// Builds a GPUI [`Font`] using the primary Endfield sans family + CJK fallbacks.
    pub fn sans_font(&self, weight: FontWeight) -> Font {
        Font {
            family: self.family_for(weight),
            features: FontFeatures::default(),
            fallbacks: self.non_empty_fallbacks(),
            weight,
            style: FontStyle::Normal,
        }
    }

    /// Builds a GPUI [`Font`] for telemetry numerals (`HarmonyOS Sans` + `tnum` + CJK fallbacks).
    pub fn mono_font(&self, weight: FontWeight) -> Font {
        Font {
            family: self.family_for(weight),
            features: tabular_nums(),
            fallbacks: self.non_empty_fallbacks(),
            weight,
            style: FontStyle::Normal,
        }
    }

    /// Builds a GPUI [`Font`] for Endfield tabular telemetry numerals (`HarmonyOS Sans` + `tnum` + CJK fallbacks).
    pub fn numeral_font(&self, weight: FontWeight) -> Font {
        Font {
            family: self.family_for(weight),
            features: tabular_nums(),
            fallbacks: self.non_empty_fallbacks(),
            weight,
            style: FontStyle::Normal,
        }
    }

    /// Builds a fixed-pitch monospace GPUI [`Font`] (`Cascadia Mono` / `Consolas`) for raw hex/logs.
    pub fn code_font(&self, weight: FontWeight) -> Font {
        Font {
            family: self.code.clone(),
            features: tabular_nums(),
            fallbacks: self.non_empty_fallbacks(),
            weight,
            style: FontStyle::Normal,
        }
    }

    fn non_empty_fallbacks(&self) -> Option<FontFallbacks> {
        if self.cjk_fallbacks.fallback_list().is_empty() {
            None
        } else {
            Some(self.cjk_fallbacks.clone())
        }
    }
}

/// Returns OpenType tabular-numerals (`tnum = 1`) features.
///
/// Backed by a process-wide [`LazyLock`] so calling this per frame is an `Arc::clone`
/// with zero heap allocation.
#[inline]
pub fn tabular_nums() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".to_string(), 1)])));
    TNUM.clone()
}

/// Registers bundled `HarmonyOS Sans` faces, inspects installed Windows system fonts
/// once to choose the sharpest static CJK fallback stack (`Microsoft YaHei UI` first —
/// never the variable `NotoSansSC-VF.ttf` thin face) and fixed-pitch code face, and
/// installs [`EndfieldFonts`] as a GPUI [`Global`].
///
/// Call once at startup after `gpui_kit::init(cx)` and before opening any window.
pub fn init_fonts(cx: &mut App) -> EndfieldFonts {
    let bundled = vec![
        Cow::Borrowed(HARMONY_LIGHT),
        Cow::Borrowed(HARMONY_REGULAR),
        Cow::Borrowed(HARMONY_MEDIUM),
        Cow::Borrowed(HARMONY_BOLD),
        Cow::Borrowed(HARMONY_BLACK),
        Cow::Borrowed(HARMONY_SC_REGULAR),
        Cow::Borrowed(HARMONY_SC_MEDIUM),
        Cow::Borrowed(HARMONY_SC_BOLD),
    ];

    if let Err(err) = cx.text_system().add_fonts(bundled) {
        tracing::warn!("Failed to register bundled HarmonyOS Sans fonts: {err}");
    }

    let installed = cx.text_system().all_font_names();
    let fonts = resolve_font_stack(&installed);
    cx.set_global(fonts.clone());
    fonts
}

/// Pure font-resolution helper given a list of installed family names.
///
/// Guaranteed never to panic on any locale or stripped Windows font set.
pub fn resolve_font_stack(installed: &[String]) -> EndfieldFonts {
    let find_installed = |candidate: &str| -> Option<String> {
        installed
            .iter()
            .find(|name| name.eq_ignore_ascii_case(candidate))
            .cloned()
    };

    let sans = SANS_FALLBACK_CANDIDATES
        .iter()
        .find_map(|candidate| find_installed(candidate))
        .map(SharedString::from)
        .unwrap_or_else(|| {
            installed
                .first()
                .cloned()
                .map(SharedString::from)
                .unwrap_or_else(|| SharedString::new_static(".SystemUIFont"))
        });

    // The Light and the Black cut exist in the Latin subset only; without it the primary family
    // stands in.
    let latin = find_installed(HARMONY_SANS_FAMILY)
        .map(SharedString::from)
        .unwrap_or_else(|| sans.clone());

    // Endfield never uses Consolas/Cascadia Mono for HUD numerals or headers:
    // `mono` resolves directly to the primary family (`sans`) with `tnum` tabular figures.
    let mono = sans.clone();

    let code = CODE_CANDIDATES
        .iter()
        .find_map(|candidate| find_installed(candidate))
        .map(SharedString::from)
        .unwrap_or_else(|| sans.clone());

    let mut fallbacks = Vec::new();
    for candidate in CJK_FALLBACK_CANDIDATES {
        if let Some(matched) = find_installed(candidate) {
            if !fallbacks.iter().any(|existing: &String| existing == &matched) {
                fallbacks.push(matched);
            }
        }
    }

    EndfieldFonts {
        sans,
        latin,
        mono,
        code,
        cjk_fallbacks: FontFallbacks::from_fonts(fallbacks),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_cut_leads_and_the_latin_subset_keeps_light_and_black() {
        let installed: Vec<String> = [
            "Segoe UI",
            "HarmonyOS Sans",
            "HarmonyOS Sans SC",
            "Microsoft YaHei UI",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let stack = resolve_font_stack(&installed);
        assert_eq!(stack.sans.as_ref(), "HarmonyOS Sans SC");
        assert_eq!(stack.latin.as_ref(), "HarmonyOS Sans");
        for weight in [FontWeight::NORMAL, FontWeight::MEDIUM, FontWeight::SEMIBOLD, FontWeight::BOLD] {
            assert_eq!(stack.sans_font(weight).family.as_ref(), "HarmonyOS Sans SC");
            assert_eq!(stack.numeral_font(weight).family.as_ref(), "HarmonyOS Sans SC");
            assert_eq!(stack.mono_font(weight).family.as_ref(), "HarmonyOS Sans SC");
        }
        for weight in [FontWeight::LIGHT, FontWeight::BLACK] {
            assert_eq!(stack.sans_font(weight).family.as_ref(), "HarmonyOS Sans");
            assert_eq!(stack.numeral_font(weight).family.as_ref(), "HarmonyOS Sans");
        }

        // Without the Latin subset the primary family serves every weight.
        let only_sc = resolve_font_stack(&["HarmonyOS Sans SC".to_string()]);
        assert_eq!(only_sc.latin.as_ref(), "HarmonyOS Sans SC");
        assert_eq!(only_sc.sans_font(FontWeight::LIGHT).family.as_ref(), "HarmonyOS Sans SC");
    }

    #[test]
    fn resolves_endfield_typography_without_monospace_on_hud() {
        let installed: Vec<String> = [
            "Segoe UI",
            "HarmonyOS Sans",
            "Consolas",
            "Cascadia Mono",
            "JetBrains Mono",
            "Microsoft YaHei UI",
            "Noto Sans SC",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let stack = resolve_font_stack(&installed);
        assert_eq!(stack.sans.as_ref(), "HarmonyOS Sans");
        assert_eq!(stack.mono.as_ref(), "HarmonyOS Sans");
        assert_eq!(stack.code.as_ref(), "Cascadia Mono");
        // Must NEVER pick "Noto Sans SC" (resolves to Thin wght=100 VF in DirectWrite).
        assert_eq!(
            stack.cjk_fallbacks.fallback_list(),
            &["Microsoft YaHei UI", "Segoe UI"]
        );
        assert!(
            !stack
                .cjk_fallbacks
                .fallback_list()
                .iter()
                .any(|f| f.eq_ignore_ascii_case("Noto Sans SC"))
        );

        let num_font = stack.numeral_font(FontWeight::LIGHT);
        assert_eq!(num_font.family.as_ref(), "HarmonyOS Sans");
        assert_eq!(num_font.features.tag_value_list(), &[("tnum".to_string(), 1)]);
        assert_eq!(num_font.weight, FontWeight::LIGHT);

        let mono_font = stack.mono_font(FontWeight::MEDIUM);
        assert_eq!(mono_font.family.as_ref(), "HarmonyOS Sans");
        assert_eq!(mono_font.features.tag_value_list(), &[("tnum".to_string(), 1)]);

        let code_font = stack.code_font(FontWeight::NORMAL);
        assert_eq!(code_font.family.as_ref(), "Cascadia Mono");
        assert_eq!(code_font.features.tag_value_list(), &[("tnum".to_string(), 1)]);
    }

    #[test]
    fn falls_back_gracefully_on_zh_locale_and_empty_systems() {
        let zh_installed: Vec<String> = ["HarmonyOS Sans", "微软雅黑", "Consolas"]
            .into_iter()
            .map(String::from)
            .collect();
        let stack = resolve_font_stack(&zh_installed);
        assert_eq!(stack.sans.as_ref(), "HarmonyOS Sans");
        assert_eq!(stack.mono.as_ref(), "HarmonyOS Sans");
        assert_eq!(stack.code.as_ref(), "Consolas");
        assert_eq!(stack.cjk_fallbacks.fallback_list(), &["微软雅黑"]);

        let empty_stack = resolve_font_stack(&[]);
        assert_eq!(empty_stack.sans.as_ref(), ".SystemUIFont");
        assert_eq!(empty_stack.mono.as_ref(), ".SystemUIFont");
        assert_eq!(empty_stack.code.as_ref(), ".SystemUIFont");
        assert!(empty_stack.cjk_fallbacks.fallback_list().is_empty());
    }

    #[test]
    fn tabular_nums_contains_tnum_enabled() {
        let features = tabular_nums();
        assert_eq!(features.tag_value_list(), &[("tnum".to_string(), 1)]);
    }
}
