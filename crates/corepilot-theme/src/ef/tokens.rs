//! Exact *Arknights: Endfield* palette (`design-system/MASTER.md` section 1).
//!
//! Every value is a primary-source hex. Source tags:
//! `[G]` game prefab `watchpanel_pc`, `[GA]` game animation clips, `[P]` game profile card,
//! `[W]` official website CSS. Never add a shade that is not listed in MASTER.md.

use std::sync::LazyLock;

use gpui_kit::{App, Hsla, rgb};

use crate::tokens::EndfieldTokens;

#[inline]
fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

#[inline]
fn hexa(value: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(value).into();
    color.a = alpha;
    color
}

/// Hardware identity hue for chart strokes and 4 px category bars (never panel borders).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EfHue {
    Cpu,
    VCache,
    Gpu,
    Vram,
    Power,
    Temp,
    Net,
    Disk,
}

/// Status tone. Each hue has exactly one meaning.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum EfTone {
    #[default]
    Neutral,
    Ok,
    Notice,
    Danger,
}

/// Semantic color table for one polarity (`OBSIDIAN` dark / `ALABASTER` light).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Ef {
    pub dark: bool,

    // Signal yellow family (identical in both modes).
    /// `#FFF100` `[G]` fill of the one primary action, active tab, toggle ON, selected marker.
    pub yellow: Hsla,
    /// `#FEEF00` `[G]` progress and meter fill.
    pub yellow_bar: Hsla,
    /// `#FAE701` `[GA]` hover/selection hairlines and accent bars on dark surfaces.
    pub yellow_line: Hsla,
    /// `#FADA27` at alpha 0.22 `[G]` decorative ring and line tint.
    pub yellow_tint: Hsla,
    /// `#FFD800` `[G]` chevrons and arrowheads.
    pub yellow_arrow: Hsla,
    /// `#FF9B00` at alpha 0.784 `[G]` hub lens inner ring only.
    pub amber_ring: Hsla,
    /// `#050505` `[G]` ink on any yellow fill.
    pub on_yellow: Hsla,
    /// `#FFFA00` `[W]` third band of the tri-strip only.
    pub site_yellow: Hsla,

    // Signals (identical in both modes).
    /// `#FF7600` `[G]` needs attention.
    pub notice: Hsla,
    /// `#FD4145` `[G]` destructive, over limit, failed.
    pub danger: Hsla,
    /// `#C8324E` `[G]` danger fill behind white text.
    pub danger_deep: Hsla,
    /// `#53E394` `[P]` running, healthy, confirmed.
    pub ok: Hsla,
    /// `#00FFA2` `[W]` tri-strip band, CCD0 / V-Cache identity.
    pub signal_green: Hsla,
    /// `#72E3FF` `[G]` quantities over time, GPU identity.
    pub data: Hsla,
    /// `#20C0D0` `[W]` second cool series.
    pub ice: Hsla,
    /// `#FF1AAC` `[W]` tri-strip band, fourth series.
    pub magenta: Hsla,
    /// `#F86038` `[W]` temperature series.
    pub fire: Hsla,
    /// `#C0E050` `[W]` gain chips.
    pub nature: Hsla,
    /// `#D6D670` `[G]` eco / power-saving state.
    pub powersave: Hsla,

    // Surfaces.
    pub canvas: Hsla,
    pub surface: Hsla,
    pub surface_alt: Hsla,
    pub surface_muted: Hsla,
    /// Fixed-dark data band (charts, telemetry rows, table heads) in both modes.
    pub band: Hsla,
    pub band_selected: Hsla,
    pub well: Hsla,
    /// Stage floor behind the chamber (darker than `canvas` in dark mode).
    pub stage_floor: Hsla,

    // Ceramic plate (control surface).
    pub plate: Hsla,
    pub plate_hover: Hsla,
    pub plate_pressed: Hsla,
    pub plate_edge_top: Hsla,
    pub plate_edge_bottom: Hsla,
    pub plate_track: Hsla,
    pub plate_ink: Hsla,
    pub plate_icon: Hsla,
    pub plate_ink_secondary: Hsla,

    // Dark controls (same in both modes; they sit on plates and on canvas).
    pub control: Hsla,
    pub control_hover: Hsla,
    pub control_pressed: Hsla,
    pub control_ring: Hsla,
    pub toggle_track: Hsla,
    pub knob_off: Hsla,
    pub tick: Hsla,
    pub on_dark: Hsla,
    pub on_dark_secondary: Hsla,

    // Row bands and capsule controls (`design-system/R3-CONTROLS.md` 2.1; pinned in both modes).
    /// `#2D2D2D` `[P]` fill of a row band.
    pub row: Hsla,
    /// `#FFFFFF` at alpha 0.196 `[S2]` 1 px edge of a band, of a menu.
    pub row_line: Hsla,
    /// `#FFFFFF` at alpha 0.039 `[G]` veil over a hovered band or menu item.
    pub row_hover: Hsla,
    /// `#EEEEEE` `[S]` label on a band.
    pub row_ink: Hsla,
    /// `#A6A6A6` `[GA]` description on a band.
    pub row_ink_secondary: Hsla,
    /// `#EEEEEE` `[S]` white capsule plate, knob, round light button.
    pub capsule: Hsla,
    /// `#FFFFFF` `[GA]` white capsule, hovered.
    pub capsule_hover: Hsla,
    /// `#FFFFFF` at alpha 0.784 `[S]` 1 px edge of a white capsule.
    pub capsule_rim: Hsla,
    /// `#A6A6A6` `[S2]` inner ring and rule on a white capsule.
    pub capsule_ring: Hsla,
    /// `#323232` `[G]` text and glyphs on a white capsule.
    pub capsule_ink: Hsla,
    /// `#AEAEAE` `[S2]` the word on the track beside the knob.
    pub capsule_ink_off: Hsla,
    /// `#000000` at alpha 0.298 `[S]` inner ring and rule on a yellow capsule.
    pub ring_on_yellow: Hsla,
    /// `#5B5B5B` `[S]` capsule track of a switch, a segmented control, a slider on a band.
    pub track: Hsla,
    /// `#444444` `[S]` medallion disc; dark round button.
    pub medal: Hsla,
    /// `#444444` `[G]` dark capsule (secondary action, stepper bar).
    pub pill: Hsla,
    /// `#5B5B5B` `[S]` dark capsule, hovered.
    pub pill_hover: Hsla,
    /// `#FFFFFF` at alpha 0.149 `[G]` inner ring of a dark capsule.
    pub pill_ring: Hsla,
    /// `#363636` `[S]` key cap plate.
    pub keycap: Hsla,
    /// `#FFFFFF` at alpha 0.298 `[G]` 1 px frame of a key cap.
    pub keycap_frame: Hsla,
    /// `#000000` at alpha 0.349 `[G]` laid over any plate while it is pressed.
    pub press_veil: Hsla,

    // Ink on canvas / surface.
    pub ink: Hsla,
    pub ink_body: Hsla,
    pub ink_secondary: Hsla,
    pub ink_muted: Hsla,
    pub ink_ghost: Hsla,

    // Lines, grids, overlays.
    pub line: Hsla,
    pub line_soft: Hsla,
    pub line_strong: Hsla,
    pub ring_line: Hsla,
    pub rule: Hsla,
    pub grid_minor: Hsla,
    pub grid_major: Hsla,
    pub hatch_dark: Hsla,
    pub hatch_light: Hsla,
    pub chart_grid: Hsla,
    pub scrim: Hsla,
    pub shadow: Hsla,
    pub toast: Hsla,
    pub hover_veil: Hsla,
    pub chip_fill: Hsla,

    // Tri-strip `[W]`.
    pub strip_magenta: Hsla,
    pub strip_green: Hsla,
    pub strip_yellow: Hsla,
}

static DARK: LazyLock<Ef> = LazyLock::new(|| Ef::build(true));
static LIGHT: LazyLock<Ef> = LazyLock::new(|| Ef::build(false));

impl Ef {
    /// `OBSIDIAN` palette.
    #[inline]
    pub fn dark() -> &'static Ef {
        &DARK
    }

    /// `ALABASTER` palette.
    #[inline]
    pub fn light() -> &'static Ef {
        &LIGHT
    }

    /// Palette for the active [`crate::EndfieldMode`].
    #[inline]
    pub fn of(cx: &App) -> &'static Ef {
        if EndfieldTokens::try_global(cx).is_some_and(|tokens| tokens.is_dark) {
            &DARK
        } else {
            &LIGHT
        }
    }

    /// Hardware identity hue.
    #[inline]
    pub fn hue(&self, hue: EfHue) -> Hsla {
        match hue {
            EfHue::Cpu => self.yellow_bar,
            EfHue::VCache => self.signal_green,
            EfHue::Gpu => self.data,
            EfHue::Vram => self.ice,
            EfHue::Power => self.notice,
            EfHue::Temp => self.fire,
            EfHue::Net => self.nature,
            EfHue::Disk => self.magenta,
        }
    }

    /// Status tone color (`Neutral` is the secondary ink).
    #[inline]
    pub fn tone(&self, tone: EfTone) -> Hsla {
        match tone {
            EfTone::Neutral => self.ink_secondary,
            EfTone::Ok => self.ok,
            EfTone::Notice => self.notice,
            EfTone::Danger => self.danger,
        }
    }

    fn build(dark: bool) -> Self {
        let pick = |dark_value: Hsla, light_value: Hsla| if dark { dark_value } else { light_value };
        Self {
            dark,

            yellow: hex(0xFFF100),
            yellow_bar: hex(0xFEEF00),
            yellow_line: hex(0xFAE701),
            yellow_tint: hexa(0xFADA27, 0.22),
            yellow_arrow: hex(0xFFD800),
            amber_ring: hexa(0xFF9B00, 0.784),
            on_yellow: hex(0x050505),
            site_yellow: hex(0xFFFA00),

            notice: hex(0xFF7600),
            danger: hex(0xFD4145),
            danger_deep: hex(0xC8324E),
            ok: hex(0x53E394),
            signal_green: hex(0x00FFA2),
            data: hex(0x72E3FF),
            ice: hex(0x20C0D0),
            magenta: hex(0xFF1AAC),
            fire: hex(0xF86038),
            nature: hex(0xC0E050),
            powersave: hex(0xD6D670),

            canvas: pick(hex(0x191919), hex(0xF2F2F2)),
            surface: pick(hex(0x1F1F22), hex(0xFFFFFF)),
            surface_alt: pick(hex(0x2E2E2E), hex(0xFAFAFA)),
            surface_muted: pick(hex(0x35373C), hex(0xE6E6E6)),
            band: hex(0x191919),
            band_selected: hex(0x2E2E2E),
            well: pick(hex(0x0F1113), hex(0xF0F0F0)),
            stage_floor: pick(hex(0x0F1113), hex(0xE6E6E6)),

            plate: pick(hex(0xE7E7E7), hex(0xFFFFFF)),
            plate_hover: pick(hex(0xFFFFFF), hex(0xFAFAFA)),
            plate_pressed: pick(hex(0xA6A6A6), hex(0xE6E6E6)),
            plate_edge_top: hexa(0xFFFFFF, 0.706),
            plate_edge_bottom: hex(0xC8C8C8),
            plate_track: hex(0x2E2E2E),
            plate_ink: pick(hex(0x323232), hex(0x191919)),
            plate_icon: hex(0x313131),
            plate_ink_secondary: hex(0x666666),

            control: hex(0x383838),
            control_hover: hex(0x444444),
            control_pressed: hex(0x353535),
            control_ring: hex(0x444444),
            toggle_track: hex(0x1F1F22),
            knob_off: hex(0x999999),
            tick: hex(0x999999),
            on_dark: hex(0xEEEEEE),
            on_dark_secondary: hexa(0xE8E8E8, 0.588),

            row: hex(0x2D2D2D),
            row_line: hexa(0xFFFFFF, 0.196),
            row_hover: hexa(0xFFFFFF, 0.039),
            row_ink: hex(0xEEEEEE),
            row_ink_secondary: hex(0xA6A6A6),
            capsule: hex(0xEEEEEE),
            capsule_hover: hex(0xFFFFFF),
            capsule_rim: hexa(0xFFFFFF, 0.784),
            capsule_ring: hex(0xA6A6A6),
            capsule_ink: hex(0x323232),
            capsule_ink_off: hex(0xAEAEAE),
            ring_on_yellow: hexa(0x000000, 0.298),
            track: hex(0x5B5B5B),
            medal: hex(0x444444),
            pill: hex(0x444444),
            pill_hover: hex(0x5B5B5B),
            pill_ring: hexa(0xFFFFFF, 0.149),
            keycap: hex(0x363636),
            keycap_frame: hexa(0xFFFFFF, 0.298),
            press_veil: hexa(0x000000, 0.349),

            ink: pick(hex(0xFFFFFF), hex(0x191919)),
            ink_body: pick(hex(0xD3D3D3), hex(0x323232)),
            ink_secondary: pick(hex(0x999999), hex(0x666666)),
            ink_muted: pick(hex(0x666666), hex(0x999999)),
            ink_ghost: pick(hexa(0xFFFFFF, 0.118), hex(0xD9D9D9)),

            line: pick(hex(0x444444), hex(0xC6C6C6)),
            line_soft: pick(hexa(0xFFFFFF, 0.149), hex(0xD9D9D9)),
            line_strong: pick(hex(0x6C6C6C), hex(0x191919)),
            ring_line: pick(hexa(0xFFFFFF, 0.196), hexa(0x191919, 0.2)),
            rule: pick(hexa(0xFFFFFF, 0.2), hexa(0x191919, 0.2)),
            grid_minor: pick(hexa(0xFFFFFF, 0.102), hexa(0x191919, 0.102)),
            grid_major: pick(hexa(0xFFFFFF, 0.196), hexa(0x191919, 0.196)),
            hatch_dark: hexa(0x000000, 0.392),
            hatch_light: pick(hexa(0xFFFFFF, 0.149), hexa(0x191919, 0.149)),
            chart_grid: hexa(0xFFFFFF, 0.118),
            scrim: hexa(0x000000, 0.624),
            shadow: pick(hexa(0x000000, 0.298), hexa(0x000000, 0.118)),
            toast: hexa(0x191919, 0.961),
            hover_veil: hexa(0xFFFFFF, 0.102),
            chip_fill: hexa(0x444444, 0.698),

            strip_magenta: hex(0xFF1AAC),
            strip_green: hex(0x00FFA2),
            strip_yellow: hex(0xFFFA00),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::Rgba;

    use super::*;

    fn rgb8(color: Hsla) -> u32 {
        let rgba = Rgba::from(color);
        let channel = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u32;
        (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
    }

    #[test]
    fn signal_palette_matches_game_and_site_sources_exactly() {
        let ef = Ef::dark();
        for (name, color, expected) in [
            ("yellow", ef.yellow, 0xFFF100),
            ("yellow_bar", ef.yellow_bar, 0xFEEF00),
            ("yellow_line", ef.yellow_line, 0xFAE701),
            ("yellow_tint", ef.yellow_tint, 0xFADA27),
            ("yellow_arrow", ef.yellow_arrow, 0xFFD800),
            ("amber_ring", ef.amber_ring, 0xFF9B00),
            ("on_yellow", ef.on_yellow, 0x050505),
            ("site_yellow", ef.site_yellow, 0xFFFA00),
            ("notice", ef.notice, 0xFF7600),
            ("danger", ef.danger, 0xFD4145),
            ("danger_deep", ef.danger_deep, 0xC8324E),
            ("ok", ef.ok, 0x53E394),
            ("signal_green", ef.signal_green, 0x00FFA2),
            ("data", ef.data, 0x72E3FF),
            ("ice", ef.ice, 0x20C0D0),
            ("magenta", ef.magenta, 0xFF1AAC),
            ("fire", ef.fire, 0xF86038),
            ("nature", ef.nature, 0xC0E050),
            ("powersave", ef.powersave, 0xD6D670),
        ] {
            assert_eq!(rgb8(color), expected, "{name} drifted from its source hex");
        }
        assert_eq!(Ef::light().yellow, ef.yellow, "signal colors are mode-independent");
    }

    #[test]
    fn surfaces_and_ink_match_semantic_table() {
        let dark = Ef::dark();
        let light = Ef::light();
        for (name, color, expected) in [
            ("dark canvas", dark.canvas, 0x191919),
            ("dark surface", dark.surface, 0x1F1F22),
            ("dark surface_alt", dark.surface_alt, 0x2E2E2E),
            ("dark surface_muted", dark.surface_muted, 0x35373C),
            ("dark well", dark.well, 0x0F1113),
            ("dark plate", dark.plate, 0xE7E7E7),
            ("dark plate_pressed", dark.plate_pressed, 0xA6A6A6),
            ("dark plate_ink", dark.plate_ink, 0x323232),
            ("dark ink", dark.ink, 0xFFFFFF),
            ("dark ink_body", dark.ink_body, 0xD3D3D3),
            ("dark line", dark.line, 0x444444),
            ("light canvas", light.canvas, 0xF2F2F2),
            ("light surface", light.surface, 0xFFFFFF),
            ("light surface_alt", light.surface_alt, 0xFAFAFA),
            ("light surface_muted", light.surface_muted, 0xE6E6E6),
            ("light well", light.well, 0xF0F0F0),
            ("light plate", light.plate, 0xFFFFFF),
            ("light ink", light.ink, 0x191919),
            ("light ink_body", light.ink_body, 0x323232),
            ("light line", light.line, 0xC6C6C6),
            ("band is dark in light mode", light.band, 0x191919),
            ("control is dark in light mode", light.control, 0x383838),
            ("plate_icon", light.plate_icon, 0x313131),
        ] {
            assert_eq!(rgb8(color), expected, "{name} drifted from MASTER.md 1.4");
        }
        assert!(dark.dark && !light.dark);
    }

    #[test]
    fn alphas_come_from_the_game_alpha_set() {
        const GAME_ALPHAS: [f32; 21] = [
            0.039, 0.102, 0.118, 0.149, 0.196, 0.2, 0.22, 0.251, 0.298, 0.349, 0.392, 0.4, 0.5,
            0.502, 0.588, 0.6, 0.624, 0.698, 0.706, 0.784, 0.961,
        ];
        for ef in [Ef::dark(), Ef::light()] {
            for color in [
                ef.yellow_tint,
                ef.amber_ring,
                ef.plate_edge_top,
                ef.on_dark_secondary,
                ef.ink_ghost,
                ef.line_soft,
                ef.ring_line,
                ef.rule,
                ef.grid_minor,
                ef.grid_major,
                ef.hatch_dark,
                ef.hatch_light,
                ef.chart_grid,
                ef.scrim,
                ef.shadow,
                ef.toast,
                ef.hover_veil,
                ef.chip_fill,
                ef.row_line,
                ef.row_hover,
                ef.capsule_rim,
                ef.ring_on_yellow,
                ef.pill_ring,
                ef.keycap_frame,
                ef.press_veil,
            ] {
                assert!(
                    color.a >= 0.999 || GAME_ALPHAS.iter().any(|a| (a - color.a).abs() < 1e-3),
                    "alpha {} is not one the game uses",
                    color.a
                );
            }
        }
    }

    #[test]
    fn row_and_capsule_tokens_are_pinned_in_both_palettes() {
        for ef in [Ef::dark(), Ef::light()] {
            for (name, color, expected, alpha) in [
                ("row", ef.row, 0x2D2D2D, 1.0),
                ("row_line", ef.row_line, 0xFFFFFF, 0.196),
                ("row_hover", ef.row_hover, 0xFFFFFF, 0.039),
                ("row_ink", ef.row_ink, 0xEEEEEE, 1.0),
                ("row_ink_secondary", ef.row_ink_secondary, 0xA6A6A6, 1.0),
                ("capsule", ef.capsule, 0xEEEEEE, 1.0),
                ("capsule_hover", ef.capsule_hover, 0xFFFFFF, 1.0),
                ("capsule_rim", ef.capsule_rim, 0xFFFFFF, 0.784),
                ("capsule_ring", ef.capsule_ring, 0xA6A6A6, 1.0),
                ("capsule_ink", ef.capsule_ink, 0x323232, 1.0),
                ("capsule_ink_off", ef.capsule_ink_off, 0xAEAEAE, 1.0),
                ("ring_on_yellow", ef.ring_on_yellow, 0x000000, 0.298),
                ("track", ef.track, 0x5B5B5B, 1.0),
                ("medal", ef.medal, 0x444444, 1.0),
                ("pill", ef.pill, 0x444444, 1.0),
                ("pill_hover", ef.pill_hover, 0x5B5B5B, 1.0),
                ("pill_ring", ef.pill_ring, 0xFFFFFF, 0.149),
                ("keycap", ef.keycap, 0x363636, 1.0),
                ("keycap_frame", ef.keycap_frame, 0xFFFFFF, 0.298),
                ("press_veil", ef.press_veil, 0x000000, 0.349),
            ] {
                assert_eq!(rgb8(color), expected, "{name} drifted from R3-CONTROLS.md 2.1");
                assert!((color.a - alpha).abs() < 1e-3, "{name} alpha {} is not {alpha}", color.a);
            }
        }
    }

    #[test]
    fn hue_and_tone_lookup_are_single_meaning() {
        let ef = Ef::dark();
        assert_eq!(ef.hue(EfHue::Cpu), ef.yellow_bar);
        assert_eq!(ef.hue(EfHue::Gpu), ef.data);
        assert_eq!(ef.hue(EfHue::Power), ef.notice);
        assert_eq!(ef.tone(EfTone::Danger), ef.danger);
        assert_eq!(ef.tone(EfTone::Ok), ef.ok);
    }
}
