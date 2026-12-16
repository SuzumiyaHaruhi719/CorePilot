use std::time::Duration;

use gpui_kit::component::theme::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::{App, BoxShadow, Global, Hsla, px, rgb, rgba};
use serde::{Deserialize, Serialize};

use crate::fonts::{EndfieldFonts, init_fonts};
use crate::motion::{CubicBezier, FxTier, orbital_spring, snap_spring};

/// Embedded GPUI Kit `ThemeSet` JSON defining `"CorePilot Obsidian"` and `"CorePilot Alabaster"`.
pub const ENDFIELD_THEMES_JSON: &str = include_str!("./endfield-themes.json");

/// Registered GPUI Kit theme name for Obsidian dark mode.
pub const ENDFIELD_DARK_THEME_NAME: &str = "CorePilot Obsidian";
/// Registered GPUI Kit theme name for Alabaster ceramic light mode (default).
pub const ENDFIELD_LIGHT_THEME_NAME: &str = "CorePilot Alabaster";

/// Dual CorePilot industrial materiality theme modes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndfieldMode {
    /// `OBSIDIAN` — Smoked obsidian architectural field + warm ceramic floating plates.
    Obsidian,
    /// `ALABASTER` (Default) — Warm mineral ceramic alabaster field + deepened protocol ink.
    #[default]
    Alabaster,
}

impl EndfieldMode {
    #[inline]
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Obsidian)
    }

    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Obsidian => Self::Alabaster,
            Self::Alabaster => Self::Obsidian,
        }
    }

    #[inline]
    pub const fn theme_mode(self) -> ThemeMode {
        match self {
            Self::Obsidian => ThemeMode::Dark,
            Self::Alabaster => ThemeMode::Light,
        }
    }

    #[inline]
    pub const fn theme_name(self) -> &'static str {
        match self {
            Self::Obsidian => ENDFIELD_DARK_THEME_NAME,
            Self::Alabaster => ENDFIELD_LIGHT_THEME_NAME,
        }
    }

    #[inline]
    pub const fn code_name(self) -> &'static str {
        match self {
            Self::Obsidian => "OBSIDIAN",
            Self::Alabaster => "ALABASTER",
        }
    }
}

/// Ergonomic reader trait for [`EndfieldTokens`] on [`App`].
pub trait ActiveEndfield {
    fn ef(&self) -> &EndfieldTokens;
}

impl ActiveEndfield for App {
    #[inline(always)]
    fn ef(&self) -> &EndfieldTokens {
        EndfieldTokens::global(self)
    }
}

/// Complete Arknights: Endfield tri-polar semantic design token table.
///
/// Registered as a GPUI [`Global`] by [`init_theme`] and switched atomically via [`apply_mode`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct EndfieldTokens {
    pub mode: EndfieldMode,
    pub is_dark: bool,

    // Smoked Obsidian / Mineral Alabaster Field
    pub bg_canvas: Hsla,
    pub bg_surface: Hsla,
    pub bg_panel: Hsla,
    pub bg_well: Hsla,
    pub bg_well_bottom: Hsla,
    pub bg_field: Hsla,
    pub bg_control: Hsla,
    pub bg_control_hover: Hsla,
    pub bg_rail: Hsla,
    pub bg_glass: Hsla,
    pub bg_counter: Hsla,

    // Warm-Mineral Ceramic Floating Plates
    pub plate_high: Hsla,
    pub plate_mid: Hsla,
    pub plate_low: Hsla,
    pub plate_light_top: Hsla,
    pub plate_light_bot: Hsla,
    pub plate_highlight: Hsla,
    pub plate_ink: Hsla,
    pub plate_sublabel: Hsla,
    pub plate_bracket: Hsla,
    pub plate_notch: Hsla,

    // Industrial Protocol Yellow
    pub accent_yellow: Hsla,
    pub accent_high: Hsla,
    pub accent_low: Hsla,
    pub accent_gold: Hsla,
    pub accent_ink: Hsla,

    // Structural Hairlines & CAD Grid
    pub border_hairline: Hsla,
    pub border_strong: Hsla,
    pub grid_line: Hsla,
    pub grid_cross: Hsla,

    // Typography Ink
    pub text_title: Hsla,
    pub text_body: Hsla,
    pub text_muted: Hsla,

    // Optical Prism Tri-Strip, Hazard & Crimson Power
    pub prism_magenta: Hsla,
    pub prism_mint: Hsla,
    pub prism_yellow: Hsla,
    pub hazard_orange: Hsla,
    pub power_crimson: Hsla,

    // Semantic Hardware Telemetry
    pub tel_cpu: Hsla,
    pub tel_vcache: Hsla,
    pub tel_gpu: Hsla,
    pub tel_vram: Hsla,
    pub tel_power: Hsla,
    pub tel_ok: Hsla,
    pub tel_danger: Hsla,
    pub tel_inactive: Hsla,
}

impl Global for EndfieldTokens {}

impl Default for EndfieldTokens {
    fn default() -> Self {
        Self::alabaster()
    }
}

#[inline]
fn hex(rgb_val: u32) -> Hsla {
    rgb(rgb_val).into()
}

#[inline]
fn hexa(rgba_val: u32) -> Hsla {
    rgba(rgba_val).into()
}

impl EndfieldTokens {
    /// Returns the active global [`EndfieldTokens`].
    #[inline(always)]
    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Returns the active global [`EndfieldTokens`] if initialized.
    #[inline(always)]
    pub fn try_global(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    /// Constructs tokens for the requested [`EndfieldMode`].
    #[inline]
    pub fn for_mode(mode: EndfieldMode) -> Self {
        match mode {
            EndfieldMode::Obsidian => Self::obsidian(),
            EndfieldMode::Alabaster => Self::alabaster(),
        }
    }

    /// `OBSIDIAN` (Dark) palette.
    pub fn obsidian() -> Self {
        Self {
            mode: EndfieldMode::Obsidian,
            is_dark: true,

            bg_canvas: hex(0x191919),
            bg_surface: hex(0x1F1F22),
            bg_panel: hex(0x1F1F22),
            bg_well: hex(0x0F1113),
            bg_well_bottom: hex(0x191919),
            bg_field: hex(0x0F1113),
            bg_control: hex(0x383838),
            bg_control_hover: hex(0x444444),
            bg_rail: hex(0x1F1F22),
            bg_glass: hex(0x1F1F22),
            bg_counter: hex(0x191919),

            plate_high: hex(0xEEEEEE),
            plate_mid: hex(0xE7E7E7),
            plate_low: hex(0xD9D9D9),
            plate_light_top: hex(0xFFFFFF),
            plate_light_bot: hex(0xEEEEEE),
            plate_highlight: hexa(0xFFFFFFB4),
            plate_ink: hex(0x323232),
            plate_sublabel: hex(0x666666),
            plate_bracket: hex(0x999999),
            plate_notch: hex(0x2E2E2E),

            accent_yellow: hex(0xFFF100),
            accent_high: hex(0xFFF100),
            accent_low: hex(0xFEEF00),
            accent_gold: hex(0xFADA27),
            accent_ink: hex(0xFAE701),

            border_hairline: hexa(0xFFFFFF26),
            border_strong: hex(0x444444),
            grid_line: hexa(0xFFFFFF1A),
            grid_cross: hexa(0xFFFFFF32),

            text_title: hex(0xFFFFFF),
            text_body: hex(0xD3D3D3),
            text_muted: hex(0x999999),

            prism_magenta: hex(0xFF1AAC),
            prism_mint: hex(0x00FFA2),
            prism_yellow: hex(0xFFFA00),
            hazard_orange: hex(0xFF7600),
            power_crimson: hex(0xFD4145),

            tel_cpu: hex(0xFEEF00),
            tel_vcache: hex(0x00FFA2),
            tel_gpu: hex(0x72E3FF),
            tel_vram: hex(0x20C0D0),
            tel_power: hex(0xFF7600),
            tel_ok: hex(0x53E394),
            tel_danger: hex(0xFD4145),
            tel_inactive: hex(0x666666),
        }
    }

    /// `ALABASTER` (Ceramic Light Default) palette.
    pub fn alabaster() -> Self {
        Self {
            mode: EndfieldMode::Alabaster,
            is_dark: false,

            bg_canvas: hex(0xF2F2F2),
            bg_surface: hex(0xFFFFFF),
            bg_panel: hex(0xFFFFFF),
            bg_well: hex(0xF0F0F0),
            bg_well_bottom: hex(0xF2F2F2),
            bg_field: hex(0xFFFFFF),
            bg_control: hex(0xE6E6E6),
            bg_control_hover: hex(0xD9D9D9),
            bg_rail: hex(0xFAFAFA),
            bg_glass: hex(0xFFFFFF),
            bg_counter: hex(0x191919),

            plate_high: hex(0xFFFFFF),
            plate_mid: hex(0xFAFAFA),
            plate_low: hex(0xF0F0F0),
            plate_light_top: hex(0xFFFFFF),
            plate_light_bot: hex(0xF5F5F5),
            plate_highlight: hex(0xFFFFFF),
            plate_ink: hex(0x191919),
            plate_sublabel: hex(0x666666),
            plate_bracket: hex(0x999999),
            plate_notch: hex(0x2E2E2E),

            accent_yellow: hex(0xFFF100),
            accent_high: hex(0xFFF100),
            accent_low: hex(0xFEEF00),
            accent_gold: hex(0xFADA27),
            accent_ink: hex(0x191919),

            border_hairline: hex(0xD9D9D9),
            border_strong: hex(0xC6C6C6),
            grid_line: hexa(0x1919191A),
            grid_cross: hexa(0x19191932),

            text_title: hex(0x191919),
            text_body: hex(0x323232),
            text_muted: hex(0x666666),

            prism_magenta: hex(0xFF1AAC),
            prism_mint: hex(0x00FFA2),
            prism_yellow: hex(0xFFFA00),
            hazard_orange: hex(0xFF7600),
            power_crimson: hex(0xC8324E),

            tel_cpu: hex(0xFEEF00),
            tel_vcache: hex(0x00FFA2),
            tel_gpu: hex(0x72E3FF),
            tel_vram: hex(0x20C0D0),
            tel_power: hex(0xFF7600),
            tel_ok: hex(0x53E394),
            tel_danger: hex(0xFD4145),
            tel_inactive: hex(0x999999),
        }
    }

    /// Top gradient stop for translucent smoked holographic glass planes.
    #[inline]
    pub fn holo_glass_top(&self) -> Hsla {
        if self.is_dark {
            hex(0x1F1F22)
        } else {
            hex(0xFFFFFF)
        }
    }

    /// Bottom gradient stop for translucent smoked holographic glass planes.
    #[inline]
    pub fn holo_glass_bot(&self) -> Hsla {
        if self.is_dark {
            hex(0x191919)
        } else {
            hex(0xF0F0F0)
        }
    }

    /// Offset depth-separated translucent glass underplate fill.
    #[inline]
    pub fn holo_underplate(&self) -> Hsla {
        if self.is_dark {
            hexa(0x0000009F)
        } else {
            hexa(0x1919191E)
        }
    }

    /// Bright 1px specular optical rim catchlight (top / left illuminated bevel).
    #[inline]
    pub fn optical_catchlight(&self) -> Hsla {
        if self.is_dark {
            hexa(0xFFFFFF4C)
        } else {
            hexa(0xFFFFFFB4)
        }
    }

    /// Subtle dark lower-right bevel ink for sculpted physical slab depth.
    #[inline]
    pub fn optical_bevel_dark(&self) -> Hsla {
        if self.is_dark {
            hexa(0x0000009F)
        } else {
            hexa(0x19191933)
        }
    }

    /// Subtle diagonal glass sheen highlight across holographic panels.
    #[inline]
    pub fn holo_glass_sheen(&self) -> Hsla {
        if self.is_dark {
            hexa(0xFFFFFF1A)
        } else {
            hexa(0xFFFFFF66)
        }
    }

    /// Two-layer floating ambient + tight grounded contact shadow for holographic panels.
    #[inline]
    pub fn floating_shadows(&self) -> [BoxShadow; 2] {
        let (ambient_a, contact_a) = if self.is_dark {
            (0x0000004C, 0x0000004C)
        } else {
            (0x0000001E, 0x0000001E)
        };
        [
            BoxShadow::new(px(0.), px(9.), hexa(ambient_a))
                .blur_radius(px(14.))
                .spread_radius(px(-2.)),
            BoxShadow::new(px(0.), px(2.), hexa(contact_a))
                .blur_radius(px(3.))
                .spread_radius(px(0.)),
        ]
    }

    /// Crisp physical elevation shadow for ceramic plates and tactile chamfered switches.
    #[inline]
    pub fn elevated_plate_shadows(&self) -> [BoxShadow; 2] {
        let (ambient_a, contact_a) = if self.is_dark {
            (0x0000004C, 0x0000004C)
        } else {
            (0x0000001E, 0x0000001E)
        };
        [
            BoxShadow::new(px(0.), px(6.), hexa(ambient_a))
                .blur_radius(px(10.))
                .spread_radius(px(-2.)),
            BoxShadow::new(px(0.), px(1.5), hexa(contact_a))
                .blur_radius(px(2.))
                .spread_radius(px(0.)),
        ]
    }

    /// Recessed dark optical well inner-bevel shadows (painted via `paint_inset_shadows`).
    #[inline]
    pub fn recessed_well_shadows(&self) -> [BoxShadow; 2] {
        let (lip_a, vignette_a) = if self.is_dark {
            (0x0000009F, 0x0000004C)
        } else {
            (0x00000033, 0x0000001E)
        };
        [
            BoxShadow::new(px(0.), px(2.), hexa(lip_a))
                .blur_radius(px(5.))
                .spread_radius(px(0.))
                .inset(),
            BoxShadow::new(px(0.), px(0.), hexa(vignette_a))
                .blur_radius(px(9.))
                .spread_radius(px(1.))
                .inset(),
        ]
    }

    /// Selective luminous optical bloom halo for active, focused, or holographic accent elements.
    #[inline]
    pub fn bloom_halo(&self, color: Hsla) -> [BoxShadow; 2] {
        let (inner_a, outer_a) = if self.is_dark {
            (0.298, 0.196)
        } else {
            (0.2, 0.118)
        };
        [
            BoxShadow::new(px(0.), px(0.), color.alpha(inner_a))
                .blur_radius(px(4.))
                .spread_radius(px(0.)),
            BoxShadow::new(px(0.), px(2.), color.alpha(outer_a))
                .blur_radius(px(12.))
                .spread_radius(px(-1.)),
        ]
    }
}

/// Initializes bundled fonts, loads `"CorePilot Obsidian"` and `"CorePilot Alabaster"`
/// into GPUI Kit's [`ThemeRegistry`], and activates [`EndfieldMode::Alabaster`] by default.
///
/// Must be called once after `gpui_kit::init(cx)` and before opening any GPUI window.
pub fn init_theme(cx: &mut App) {
    if EndfieldFonts::try_global(cx).is_none() {
        init_fonts(cx);
    }
    if cx.try_global::<FxTier>().is_none() {
        cx.set_global(FxTier::default());
    }

    if let Err(err) = ThemeRegistry::global_mut(cx).load_themes_from_str(ENDFIELD_THEMES_JSON) {
        tracing::error!("Failed to load CorePilot themes JSON: {err}");
    }

    let dark_cfg = ThemeRegistry::global(cx)
        .themes()
        .get(ENDFIELD_DARK_THEME_NAME)
        .cloned();
    let light_cfg = ThemeRegistry::global(cx)
        .themes()
        .get(ENDFIELD_LIGHT_THEME_NAME)
        .cloned();

    Theme::update(cx, |theme| {
        if let Some(cfg) = dark_cfg {
            theme.dark_theme = cfg;
        }
        if let Some(cfg) = light_cfg {
            theme.light_theme = cfg;
        }
    });

    apply_mode(EndfieldMode::Alabaster, cx);
}

/// Switches BOTH GPUI Kit's global [`Theme`] (all `gpui_kit::component` widgets + Base scrollbars)
/// and [`EndfieldTokens`] atomically to `mode`, preserving verified Endfield fonts, sharp `0px`
/// industrial geometry, and Endfield motion timing.
pub fn apply_mode(mode: EndfieldMode, cx: &mut App) {
    cx.set_global(EndfieldTokens::for_mode(mode));

    let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();

    // Ensure Theme points at the registered Endfield configs before invoking Theme::change.
    let target_cfg = ThemeRegistry::global(cx)
        .themes()
        .get(mode.theme_name())
        .cloned();
    if let Some(cfg) = target_cfg {
        Theme::update(cx, |theme| {
            if mode.is_dark() {
                theme.dark_theme = cfg;
            } else {
                theme.light_theme = cfg;
            }
        });
    }

    Theme::change(mode.theme_mode(), None, cx);

    Theme::update(cx, |theme| {
        theme.font_family = fonts.sans.clone();
        theme.mono_font_family = fonts.mono.clone();
        theme.radius = px(0.);
        theme.radius_lg = px(0.);
        theme.window_radius = px(0.);
        theme.shadow = false;
        // Sharp 1px border/edge focus indicator in protocol yellow/ochre — never clipped by overflow_hidden.
        theme.focus_ring = false;
        theme.motion.duration_fast = Duration::from_millis(120);
        theme.motion.duration_normal = Duration::from_millis(180);
        theme.motion.duration_slow = Duration::from_millis(260);
        theme.motion.easing_enter = CubicBezier::STANDARD.to_easing();
        theme.motion.easing_exit = CubicBezier::EASE_IN.to_easing();
        theme.motion.easing_move = CubicBezier::SNAP.to_easing();
        theme.motion.spring_control = snap_spring();
        theme.motion.spring_move = orbital_spring();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::theme::ThemeSet;
    use std::rc::Rc;

    #[test]
    fn endfield_themes_json_parses_and_applies_cleanly() {
        let parsed: ThemeSet = serde_json::from_str(ENDFIELD_THEMES_JSON)
            .expect("endfield-themes.json must conform to gpui-kit ThemeSet schema");
        assert_eq!(parsed.themes.len(), 2);

        let dark = parsed
            .themes
            .iter()
            .find(|t| t.name.as_ref() == ENDFIELD_DARK_THEME_NAME)
            .expect("CorePilot Obsidian theme present");
        let light = parsed
            .themes
            .iter()
            .find(|t| t.name.as_ref() == ENDFIELD_LIGHT_THEME_NAME)
            .expect("CorePilot Alabaster theme present");

        assert!(dark.mode.is_dark());
        assert!(!light.mode.is_dark());
        assert_eq!(dark.radius, Some(0));
        assert_eq!(light.radius, Some(0));

        // Verify both configs apply onto gpui-kit Theme without fallback failures
        let mut theme = Theme::default();
        theme.apply_config(&Rc::new(dark.clone()));
        assert!(theme.is_dark());
        assert_eq!(theme.radius, px(0.));

        theme.apply_config(&Rc::new(light.clone()));
        assert!(!theme.is_dark());
        assert_eq!(theme.radius, px(0.));
    }

    #[test]
    fn dual_mode_tokens_preserve_contrast_and_invariants() {
        let dark = EndfieldTokens::obsidian();
        let light = EndfieldTokens::alabaster();

        assert!(dark.is_dark);
        assert!(!light.is_dark);
        assert_eq!(dark.mode.toggle(), EndfieldMode::Alabaster);
        assert_eq!(light.mode.toggle(), EndfieldMode::Obsidian);

        // Obsidian uses the game's hover-line yellow; Alabaster uses plain ink (yellow is never text on light).
        assert!(dark.accent_ink.l > 0.45);
        assert!(light.accent_ink.l < 0.35);

        // Ceramic plates stay light in both modes so tiles float off the dark canvas.
        assert!(dark.plate_high.l > 0.80);
        assert!(light.plate_high.l > 0.90);

        // Multi-layer spatial shadows & inset optical wells
        assert!(dark.floating_shadows().iter().all(|s| !s.inset));
        assert!(dark.recessed_well_shadows().iter().all(|s| s.inset));
        assert!(light.bloom_halo(light.accent_ink).iter().all(|s| !s.inset));
    }
}
