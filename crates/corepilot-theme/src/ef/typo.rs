//! Endfield type scale (`design-system/MASTER.md` section 2).
//!
//! One family (bundled `HarmonyOS Sans`, tabular digits) and a deliberately jumpy scale:
//! 7, 11, 15.5, 30, 64, 168. Do not add in-between sizes.

use gpui_kit::{App, Div, FontWeight, Hsla, ParentElement as _, SharedString, Styled, div, px, relative};

use crate::fonts::{EndfieldFonts, tabular_nums};

/// Named text style. Size, weight and line height come only from this table.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EfText {
    /// 168 Black. Giant background word, uppercase Latin.
    Ghost,
    /// 64 Light, line height 0.9. Hero metric.
    Numeral,
    /// 22 Medium. Unit on the numeral baseline.
    NumeralUnit,
    /// 30 Bold. CJK chamber title.
    ChamberTitle,
    /// 26 Bold. Uppercase Latin title, spaced.
    ModuleTitle,
    /// 13 Medium. English subtitle beside a CJK title.
    TitleSub,
    /// 15.5 Bold. Section heading.
    Section,
    /// 15.5 Medium, line height 1.2. Label on a row plate.
    RowLabel,
    /// 11 Regular, line height 1.2. Sublabel on a row plate.
    RowSub,
    /// 13 Regular.
    Body,
    /// 11.5 Regular.
    Caption,
    /// 10 Regular. Uppercase Latin label, spaced.
    Label,
    /// 11.5 Regular. CJK label.
    LabelCjk,
    /// 10.5 Regular. Breadcrumb, uppercase, spaced.
    Crumb,
    /// 13 Medium. Button label, set as written (not uppercased, not tracked).
    Button,
    /// 11 Medium. Small button label.
    ButtonSm,
    /// 17 Medium. Large button label.
    ButtonLg,
    /// 13 Medium. Tab label.
    Tab,
    /// 9.5 Bold. Chip, keycap, toggle label; uppercase, spaced.
    Chip,
    /// 18 Regular. Stat value.
    StatValue,
    /// 11 Regular. Stat unit.
    StatUnit,
    /// 12 Bold. Bracketed readout `[ 100% ]`.
    Readout,
    /// 11 Bold. Rule counter and codes.
    Counter,
    /// 7 Bold. Micro tag, uppercase.
    Micro,
}

impl EfText {
    /// Font size in logical px.
    pub const fn size(self) -> f32 {
        match self {
            Self::Ghost => 168.0,
            Self::Numeral => 64.0,
            Self::NumeralUnit => 22.0,
            Self::ChamberTitle => 30.0,
            Self::ModuleTitle => 26.0,
            Self::TitleSub | Self::Body | Self::Tab | Self::Button => 13.0,
            Self::ButtonLg => 17.0,
            Self::Section | Self::RowLabel => 15.5,
            Self::RowSub | Self::StatUnit | Self::Counter | Self::ButtonSm => 11.0,
            Self::Caption | Self::LabelCjk => 11.5,
            Self::Label => 10.0,
            Self::Crumb => 10.5,
            Self::Readout => 12.0,
            Self::Chip => 9.5,
            Self::StatValue => 18.0,
            Self::Micro => 7.0,
        }
    }

    /// Font weight.
    pub const fn weight(self) -> FontWeight {
        match self {
            Self::Ghost => FontWeight::BLACK,
            Self::Numeral => FontWeight::LIGHT,
            Self::NumeralUnit
            | Self::TitleSub
            | Self::RowLabel
            | Self::Tab
            | Self::Button
            | Self::ButtonSm
            | Self::ButtonLg => FontWeight::MEDIUM,
            Self::ChamberTitle
            | Self::ModuleTitle
            | Self::Section
            | Self::Chip
            | Self::Readout
            | Self::Counter
            | Self::Micro => FontWeight::BOLD,
            Self::RowSub
            | Self::Body
            | Self::Caption
            | Self::Label
            | Self::LabelCjk
            | Self::Crumb
            | Self::StatValue
            | Self::StatUnit => FontWeight::NORMAL,
        }
    }

    /// Line height as a multiple of the font size.
    pub const fn line_height(self) -> f32 {
        match self {
            Self::Ghost | Self::Numeral => 0.9,
            Self::RowLabel | Self::RowSub => 1.2,
            Self::Body | Self::Caption | Self::LabelCjk => 1.45,
            _ => 1.0,
        }
    }

    /// Uppercase Latin with hair-space tracking (see [`spaced`]).
    pub const fn is_spaced(self) -> bool {
        matches!(
            self,
            Self::ModuleTitle | Self::Label | Self::Crumb | Self::Chip | Self::Micro
        )
    }
}

/// Uppercases an ASCII label and tracks it with U+200A hair spaces (0.14 em in `HarmonyOS Sans`).
///
/// GPUI has no letter-spacing. Text containing any non-ASCII character (CJK) is returned
/// unchanged, so mixed zh/en call sites can pass either language through one path.
pub fn spaced(text: &str) -> SharedString {
    if text.is_empty() || !text.is_ascii() {
        return SharedString::from(text.to_owned());
    }
    let mut out = String::with_capacity(text.len() * 4);
    let mut previous_was_glyph = false;
    for ch in text.chars() {
        if ch == ' ' {
            out.push(' ');
            previous_was_glyph = false;
            continue;
        }
        if previous_was_glyph {
            out.push('\u{200A}');
        }
        out.push(ch.to_ascii_uppercase());
        previous_was_glyph = true;
    }
    SharedString::from(out)
}

/// Applies an [`EfText`] style (family, weight, size, line height, tabular digits) to any element.
pub trait EfTextExt: Styled + Sized {
    fn ef_text(self, style: EfText, cx: &App) -> Self {
        let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();
        self.font(fonts.sans_font(style.weight()))
            .font_features(tabular_nums())
            .text_size(px(style.size()))
            .line_height(relative(style.line_height()))
    }
}

impl<T: Styled + Sized> EfTextExt for T {}

/// A text block in `style` and `color`. Spaced styles are uppercased and tracked automatically.
pub fn ef_text(style: EfText, text: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    let text: SharedString = text.into();
    let shown = if style.is_spaced() { spaced(text.as_ref()) } else { text };
    div().ef_text(style, cx).text_color(color).child(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaced_tracks_ascii_and_leaves_cjk_alone() {
        assert_eq!(spaced("nxs-02").as_ref(), "N\u{200A}X\u{200A}S\u{200A}-\u{200A}0\u{200A}2");
        assert_eq!(spaced("off on").as_ref(), "O\u{200A}F\u{200A}F O\u{200A}N");
        assert_eq!(spaced("进程矩阵").as_ref(), "进程矩阵");
        assert_eq!(spaced("CPU 负载").as_ref(), "CPU 负载");
        assert_eq!(spaced("").as_ref(), "");
    }

    #[test]
    fn scale_uses_only_the_documented_sizes() {
        let allowed = [
            7.0, 9.5, 10.0, 10.5, 11.0, 11.5, 12.0, 13.0, 15.5, 17.0, 18.0, 22.0, 26.0, 30.0, 64.0, 168.0,
        ];
        for style in [
            EfText::Ghost,
            EfText::Numeral,
            EfText::NumeralUnit,
            EfText::ChamberTitle,
            EfText::ModuleTitle,
            EfText::TitleSub,
            EfText::Section,
            EfText::RowLabel,
            EfText::RowSub,
            EfText::Body,
            EfText::Caption,
            EfText::Label,
            EfText::LabelCjk,
            EfText::Crumb,
            EfText::Button,
            EfText::ButtonSm,
            EfText::ButtonLg,
            EfText::Tab,
            EfText::Chip,
            EfText::StatValue,
            EfText::StatUnit,
            EfText::Readout,
            EfText::Counter,
            EfText::Micro,
        ] {
            assert!(allowed.contains(&style.size()), "{style:?} uses an undocumented size");
            assert!(style.line_height() >= 0.9);
        }
        assert!(EfText::Label.is_spaced() && !EfText::RowLabel.is_spaced());
    }

    #[test]
    fn button_labels_are_plain_medium() {
        for (style, size) in [(EfText::ButtonSm, 11.0), (EfText::Button, 13.0), (EfText::ButtonLg, 17.0)] {
            assert_eq!(style.size(), size, "{style:?} size");
            assert_eq!(style.weight(), FontWeight::MEDIUM, "{style:?} weight");
            assert!(!style.is_spaced(), "{style:?} must be set as written");
        }
    }
}
