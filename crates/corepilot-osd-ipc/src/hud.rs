//! Shared in-game HUD layout model: the only place that knows the formats, order,
//! sizes and colours of the strip.
//!
//! Both renderers (the injected ImGui overlay and the desktop Direct2D OSD) call
//! [`build`] when the shared block's `seq` changes, replay the cached [`HudFrame`]
//! on every draw, and position it with [`place`]. Nothing here allocates once the
//! reused frame has grown to its working size.
//!
//! Text rules, applied by [`build`] (the renderers only replay commands):
//! - Rajdhani's digits are proportional. Every digit is laid out in a cell as wide as the
//!   widest digit of its font role and centred in it, one `Text` command per digit, so a
//!   changing number never shifts its neighbours.
//! - Labels are upper case with 0.14 em of extra advance after every character (one `Text`
//!   command per character).
//! - Everything else is emitted as whole runs.

use std::fmt::{self, Write as _};

use crate::{anchor, OsdSharedBlock};

// The HUD face is Rajdhani (SIL OFL 1.1, Indian Type Foundry): the "technical numerals" role of the
// endfield-ui skill. The two files are subsets (Basic Latin, Latin-1, dashes; 22 KB each) with the
// licence next to them.
/// Rajdhani SemiBold (weight 600): [`HudFont::Value`] and [`HudFont::Unit`].
pub const FONT_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Rajdhani-SemiBold.ttf");
/// Rajdhani Bold (weight 700): [`HudFont::Label`] and [`HudFont::Hero`].
pub const FONT_BOLD: &[u8] = include_bytes!("../assets/fonts/Rajdhani-Bold.ttf");
/// Family name inside both files (weights 600 and 700).
pub const FONT_FAMILY: &str = "Rajdhani";

/// Text role. `Label` and `Hero` use [`FONT_BOLD`], `Value` and `Unit` [`FONT_SEMIBOLD`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HudFont {
    Label,
    Value,
    Unit,
    Hero,
}

impl HudFont {
    pub const ALL: [HudFont; 4] = [HudFont::Label, HudFont::Value, HudFont::Unit, HudFont::Hero];

    /// Pixel size of the role at `scale` (the block's `scale`).
    pub fn px(self, scale: f32) -> f32 {
        let base = match self {
            HudFont::Label => 11.0,
            HudFont::Value => 17.0,
            HudFont::Unit => 12.0,
            HudFont::Hero => 30.0,
        };
        (base * scale).round().max(8.0)
    }

    /// TTF bytes of the role's face.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            HudFont::Label | HudFont::Hero => FONT_BOLD,
            HudFont::Value | HudFont::Unit => FONT_SEMIBOLD,
        }
    }

    /// Weight of the role's face inside [`FONT_FAMILY`] (its OS/2 `usWeightClass`).
    pub fn weight(self) -> u16 {
        match self {
            HudFont::Label | HudFont::Hero => 700,
            HudFont::Value | HudFont::Unit => 600,
        }
    }
}

/// One draw command, in painting order. Coordinates are px relative to the plate's
/// top-left corner, already rounded; colours are `0xRRGGBBAA`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HudCmd {
    /// Filled rectangle.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rgba: u32,
    },
    /// Straight line between two points.
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        rgba: u32,
    },
    /// Filled capsule: a `w × h` rectangle whose short ends are half discs of radius `h / 2`
    /// (the rounded plate). One shape, so a translucent fill has no seams inside it.
    Capsule {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rgba: u32,
    },
    /// Filled triangle (the rate arrows), wound clockwise on screen (y down).
    Tri {
        a: [f32; 2],
        b: [f32; 2],
        c: [f32; 2],
        rgba: u32,
    },
    /// `len` bytes of [`HudFrame::text`] from `start`, left edge at `x`, on `baseline`.
    Text {
        x: f32,
        baseline: f32,
        font: HudFont,
        rgba: u32,
        start: u16,
        len: u16,
    },
}

/// A built plate: its size and the commands that draw it. One frame object is
/// reused forever; [`build`] clears it and keeps its capacity.
#[derive(Default)]
pub struct HudFrame {
    pub width: f32,
    pub height: f32,
    pub cmds: Vec<HudCmd>,
    pub text: String,
}

impl HudFrame {
    /// Empties the frame, keeping the capacity of `cmds` and `text`.
    pub fn clear(&mut self) {
        self.width = 0.0;
        self.height = 0.0;
        self.cmds.clear();
        self.text.clear();
    }
}

/// Text metrics of the renderer's fonts, in px at `scale`.
pub trait HudMeasure {
    /// Advance width of `text`.
    fn width(&mut self, font: HudFont, scale: f32, text: &str) -> f32;
    /// Baseline to cap top.
    fn ascent(&mut self, font: HudFont, scale: f32) -> f32;
}

/// The metric keys; bit `i` of [`OsdSharedBlock::metric_mask`] shows key `i`.
/// Grouped FPS, CPU, GPU, RAM, DISK, NET, in drawing order.
pub const KEYS: [&str; 23] = [
    "fps",
    "fps.low1",
    "fps.low01",
    "fps.frametime",
    "cpu.util",
    "cpu.temp",
    "cpu.power",
    "cpu.freq",
    "gpu.util",
    "gpu.temp",
    "gpu.power",
    "gpu.coreClock",
    "gpu.memClock",
    "gpu.fan",
    "gpu.vramPct",
    "gpu.vramUsed",
    "mem.util",
    "mem.used",
    "disk.util",
    "disk.read",
    "disk.write",
    "net.up",
    "net.down",
];

// --- colours (the HUD is always light text on a dark plate) ---
/// Plate RGB; its alpha is the block's `opacity`.
const PLATE_RGB: u32 = 0x1919_1900;
const VALUE: u32 = 0xEEEE_EEFF;
/// Labels, units, dashes, triangles.
const UNIT: u32 = 0xE8E8_E896;
/// Separators and hatch.
const HAIR: u32 = 0xFFFF_FF1E;
const WARN: u32 = 0xFF76_00FF;
const CRIT: u32 = 0xFD41_45FF;
const SHADOW: u32 = 0x0000_00E0;

// --- geometry, px at scale 1 ---
const BAR_W: f32 = 3.0;
/// Lead bar 3 + padding 10.
const CONTENT_X: f32 = 13.0;
const PAD_RIGHT: f32 = 8.0;
const PLATE_H: f32 = 28.0;
const LABEL_GAP: f32 = 6.0;
const VALUE_GAP: f32 = 7.0;
const UNIT_GAP: f32 = 1.0;
/// Between `1%` / `0.1%` (and the rate arrows) and their value.
const TAG_GAP: f32 = 4.0;
/// Between the FPS hero value and its `FPS` label.
const HERO_GAP: f32 = 5.0;
const FPS_PART_GAP: f32 = 9.0;
const GROUP_GAP: f32 = 10.0;
const HAIR_W: f32 = 1.0;
const HAIR_H: f32 = 12.0;
const HATCH_W: f32 = 12.0;
const HATCH_STEP: f32 = 4.0;
/// `/` lines `k = 1..HATCH_LINES` cross the zone; the next one would only touch its corner.
const HATCH_LINES: usize = ((HATCH_W + PLATE_H) / HATCH_STEP) as usize;
/// Room above and below the `Hero` caps: the FPS value never touches the plate's edge.
const HERO_PAD: f32 = 6.0;
const DASH_W: f32 = 7.0;
const DASH_H: f32 = 1.5;
const ARROW_W: f32 = 6.0;
const ARROW_H: f32 = 5.0;
const ROW_PAD: f32 = 6.0;
const ROW_H: f32 = 22.0;
const FPS_ROW_H: f32 = 30.0;
const LABEL_COL_GAP: f32 = 10.0;
const MARGIN: f32 = 8.0;
const SHADOW_DY: f32 = 1.0;
/// Text gets a shadow while the plate is more transparent than this.
const SHADOW_BELOW_OPACITY: f32 = 0.3;
/// The plate is not drawn below this opacity.
const PLATE_MIN_OPACITY: f32 = 0.02;
/// Extra advance after every label character, in em of the `Label` role.
const LABEL_TRACKING_EM: f32 = 0.14;
/// x-height / cap height of Rajdhani (OS/2 `sxHeight` 510, `sCapHeight` 643 in both
/// weights): places the unavailable dash, since [`HudMeasure`] gives cap height only.
const X_HEIGHT_PER_CAP: f32 = 510.0 / 643.0;

const STYLE_VERTICAL: u32 = 1;
/// Shown alone when no group is visible.
const IDLE_LABEL: &str = "COREPILOT";
/// Measured once per role to size the digit cells.
const DIGITS: &str = "0123456789";

/// Text shadow RGBA emitted when the plate opacity is below the shadow threshold.
pub const SHADOW_RGBA: u32 = SHADOW;
/// All runs emitted under [`HudFont::Hero`].
pub const HERO_GLYPHS: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
/// All runs emitted under [`HudFont::Value`].
pub const VALUE_GLYPHS: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", ".", "-"];
/// All single-character runs emitted under [`HudFont::Label`].
pub const LABEL_GLYPHS: &[&str] = &[
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "%", ".", "A", "B", "C", "D", "E", "F",
    "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X",
    "Y", "Z",
];
/// All unit runs emitted under [`HudFont::Unit`].
pub const UNIT_GLYPHS: &[&str] = &["%", "°", "W", "ms", "MHz", "GHz", "GB", "KB/s", "MB/s"];

/// Scaled geometry of fixed non-text HUD primitives for static atlas baking and lookup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeMetrics {
    pub bar_w: u32,
    pub dash: (u32, u32),
    pub hair_w: f32,
    pub hair_h: u32,
    pub arrow: (u32, u32),
    pub hatch_w: u32,
    pub hatch_step: f32,
    pub hatch_lines: usize,
}

/// Computes scaled shape metrics matching [`build`] at `scale`.
pub fn shape_metrics(scale: f32) -> ShapeMetrics {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    ShapeMetrics {
        bar_w: (BAR_W * s).round().max(1.0) as u32,
        dash: (
            (DASH_W * s).round().max(1.0) as u32,
            (DASH_H * s).round().max(1.0) as u32,
        ),
        hair_w: (HAIR_W * s).round().max(1.0),
        hair_h: (HAIR_H * s).round().max(1.0) as u32,
        arrow: (
            (ARROW_W * s).round().max(1.0) as u32,
            (ARROW_H * s).round().max(1.0) as u32,
        ),
        hatch_w: (HATCH_W * s).round().max(1.0) as u32,
        hatch_step: HATCH_STEP * s,
        hatch_lines: HATCH_LINES,
    }
}

const KIB: f64 = 1024.0;
const MIB: f64 = KIB * 1024.0;
const GIB: f64 = MIB * 1024.0;

#[derive(Clone, Copy)]
enum Arrow {
    Up,
    Down,
}

/// How a key is drawn.
#[derive(Clone, Copy)]
enum Kind {
    /// `fps`: `Hero` value, then the label `FPS`.
    Hero,
    /// `fps.low1` / `fps.low01`: preceded by this label.
    Low(&'static str),
    Ms,
    Pct,
    /// `*.util`: `%`, coloured by the load thresholds.
    Load,
    /// `*.temp`: `°`, coloured by the temperature thresholds.
    Temp,
    Watt,
    /// MHz in, GHz from 1000 MHz.
    Clock,
    /// Bytes in, GiB out.
    GiB,
    /// Bytes/s in, KiB/s below 1 MiB/s, else MiB/s; preceded by the arrow.
    Rate(Arrow),
}

/// Reads a key's value from the block in its input unit; `None` = unavailable.
type Reading = fn(&OsdSharedBlock) -> Option<f64>;

/// Per key, same index as [`KEYS`].
const METRICS: [(Kind, Reading); 23] = [
    (Kind::Hero, |b| finite(b.fps)),
    (Kind::Low("1%"), |b| finite(b.low1_fps)),
    (Kind::Low("0.1%"), |b| finite(b.low01_fps)),
    (Kind::Ms, |b| finite(b.frametime_ms)),
    (Kind::Load, |b| finite(b.cpu_load)),
    (Kind::Temp, |b| finite(b.cpu_temp)),
    (Kind::Watt, |b| finite(b.cpu_power_w)),
    (Kind::Clock, |b| finite(b.cpu_clock_mhz)),
    (Kind::Load, |b| finite(b.gpu_load)),
    (Kind::Temp, |b| finite(b.gpu_temp)),
    (Kind::Watt, |b| finite(b.gpu_power_w)),
    (Kind::Clock, |b| finite(b.gpu_clock_mhz)),
    (Kind::Clock, |b| finite(b.gpu_mem_clock_mhz)),
    (Kind::Pct, |b| finite(b.gpu_fan_pct)),
    (Kind::Pct, |b| percent(b.vram_used_mb, b.vram_total_mb)),
    (Kind::GiB, |b| known(b.vram_used_bytes)),
    (Kind::Load, |b| percent(b.ram_used_mb, b.ram_total_mb)),
    (Kind::GiB, |b| known(b.ram_used_bytes)),
    (Kind::Load, |b| finite(b.disk_pct)),
    (Kind::Rate(Arrow::Down), |b| finite(b.disk_read_bps)),
    (Kind::Rate(Arrow::Up), |b| finite(b.disk_write_bps)),
    (Kind::Rate(Arrow::Up), |b| finite(b.net_up_bps)),
    (Kind::Rate(Arrow::Down), |b| finite(b.net_down_bps)),
];

/// A metric group: its label, its keys `first..end` of [`KEYS`], the gap between its parts.
struct Group {
    label: &'static str,
    first: usize,
    end: usize,
    gap: f32,
}

/// Has no leading label: the `FPS` label follows the hero value.
const FPS_GROUP: Group = Group {
    label: "FPS",
    first: 0,
    end: 4,
    gap: FPS_PART_GAP,
};
/// The labelled groups, in drawing order after [`FPS_GROUP`].
const GROUPS: [Group; 5] = [
    Group {
        label: "CPU",
        first: 4,
        end: 8,
        gap: VALUE_GAP,
    },
    Group {
        label: "GPU",
        first: 8,
        end: 16,
        gap: VALUE_GAP,
    },
    Group {
        label: "RAM",
        first: 16,
        end: 18,
        gap: VALUE_GAP,
    },
    Group {
        label: "DISK",
        first: 18,
        end: 21,
        gap: VALUE_GAP,
    },
    Group {
        label: "NET",
        first: 21,
        end: 23,
        gap: VALUE_GAP,
    },
];

fn finite(v: f32) -> Option<f64> {
    v.is_finite().then_some(f64::from(v))
}

fn known(v: u64) -> Option<f64> {
    (v != u64::MAX).then_some(v as f64)
}

fn percent(used: u32, total: u32) -> Option<f64> {
    (used != u32::MAX && total != u32::MAX && total != 0)
        .then(|| f64::from(used) * 100.0 / f64::from(total))
}

/// Value colour against a pair of thresholds.
fn level(v: Option<f64>, warn: f32, crit: f32) -> u32 {
    match v {
        Some(v) if v >= f64::from(crit) => CRIT,
        Some(v) if v >= f64::from(warn) => WARN,
        _ => VALUE,
    }
}

/// The block's scale, or 1 when it is not a usable factor.
fn scale_of(block: &OsdSharedBlock) -> f32 {
    if block.scale.is_finite() && block.scale > 0.0 {
        block.scale
    } else {
        1.0
    }
}

fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn snap(p: [f32; 2]) -> [f32; 2] {
    [p[0].round(), p[1].round()]
}

/// Fills `out` (cleared first). Coordinates are px relative to the plate's top-left corner.
pub fn build(
    block: &OsdSharedBlock,
    include_fps: bool,
    m: &mut dyn HudMeasure,
    out: &mut HudFrame,
) {
    out.clear();
    let s = scale_of(block);
    let opacity = finite_or_zero(block.opacity).clamp(0.0, 1.0);
    let mut fonts = Fonts {
        m,
        s,
        digits: [None; 4],
    };
    let value_ascent = fonts.ascent(HudFont::Value);
    let mut b = Builder {
        block,
        include_fps,
        fonts,
        out,
        s,
        value_ascent,
        baseline: 0.0,
        shadow: opacity < SHADOW_BELOW_OPACITY,
    };
    let vertical = block.style == STYLE_VERTICAL;
    let right_bar = vertical && matches!(block.anchor, anchor::TOP_RIGHT | anchor::BOTTOM_RIGHT);
    let capsule = !vertical && block.rounded == 1;
    let (w, h, inset) = if vertical {
        let (w, h) = b.vertical(right_bar);
        (w, h, 0.0)
    } else {
        b.horizontal(capsule)
    };

    // Plate and lead bar go under everything drawn so far: append, then rotate to the front.
    let first = b.out.cmds.len();
    if opacity >= PLATE_MIN_OPACITY {
        let plate = PLATE_RGB | (opacity * 255.0).round() as u32;
        if capsule {
            b.capsule(w, h, plate);
        } else {
            b.rect(0.0, 0.0, w, h, plate);
        }
    }
    if right_bar {
        b.rect(w - BAR_W * s, 0.0, w, h, block.color_rgba);
    } else {
        b.rect(inset, 0.0, inset + BAR_W * s, h, block.color_rgba);
    }
    let under = b.out.cmds.len() - first;
    b.out.cmds.rotate_right(under);
    b.out.width = w.round();
    b.out.height = h.round();
}

/// Top-left corner of the plate inside an area (monitor or swap chain), honouring anchor and
/// offsets.
pub fn place(
    block: &OsdSharedBlock,
    area_w: f32,
    area_h: f32,
    plate_w: f32,
    plate_h: f32,
) -> (f32, f32) {
    let m = MARGIN * scale_of(block);
    let (px, py) = (finite_or_zero(block.pos_x), finite_or_zero(block.pos_y));
    let (left, right) = (m + px, area_w - plate_w - m - px);
    let (top, bottom) = (m + py, area_h - plate_h - m - py);
    let centre = (area_w - plate_w) / 2.0;
    let (x, y) = match block.anchor {
        anchor::TOP_RIGHT => (right, top),
        anchor::BOTTOM_LEFT => (left, bottom),
        anchor::BOTTOM_RIGHT => (right, bottom),
        anchor::TOP_CENTER => (centre, top),
        anchor::BOTTOM_CENTER => (centre, bottom),
        anchor::FREE => (
            (px * area_w).min(area_w - plate_w).max(0.0),
            (py * area_h).min(area_h - plate_h).max(0.0),
        ),
        // TOP_LEFT and any unknown value.
        _ => (left, top),
    };
    (x.round(), y.round())
}

/// The renderer's metrics at the build's scale; the digit advances of a role are measured
/// once per [`build`].
struct Fonts<'a> {
    m: &'a mut dyn HudMeasure,
    s: f32,
    /// Per role (indexed by `HudFont as usize`): advances of `0`..`9`.
    digits: [Option<[f32; 10]>; 4],
}

impl Fonts<'_> {
    fn ascent(&mut self, font: HudFont) -> f32 {
        self.m.ascent(font, self.s)
    }

    /// Advance of `text` and the inset of its glyph from the pen: a lone digit sits centred in
    /// a cell as wide as the widest digit of its role, anything else takes its own width.
    fn slot(&mut self, font: HudFont, text: &str) -> (f32, f32) {
        let &[d @ b'0'..=b'9'] = text.as_bytes() else {
            return (self.m.width(font, self.s, text), 0.0);
        };
        let widths = self.digit_widths(font);
        let cell = widths.iter().fold(0.0_f32, |cell, &w| cell.max(w));
        (cell, (cell - widths[usize::from(d - b'0')]) / 2.0)
    }

    fn digit_widths(&mut self, font: HudFont) -> [f32; 10] {
        let role = font as usize;
        if let Some(widths) = self.digits[role] {
            return widths;
        }
        let widths = std::array::from_fn(|d| self.m.width(font, self.s, &DIGITS[d..=d]));
        self.digits[role] = Some(widths);
        widths
    }
}

/// Layout state of one [`build`] call. Positions are kept unrounded (px at the final
/// scale) and rounded only when a command is emitted.
struct Builder<'a> {
    block: &'a OsdSharedBlock,
    include_fps: bool,
    fonts: Fonts<'a>,
    out: &'a mut HudFrame,
    s: f32,
    value_ascent: f32,
    baseline: f32,
    shadow: bool,
}

impl Builder<'_> {
    /// Width, height and capsule end radius (0 when square) of the one-row plate.
    fn horizontal(&mut self, capsule: bool) -> (f32, f32, f32) {
        let s = self.s;
        let fps = self.include_fps && self.on(&FPS_GROUP);
        let hero = if fps && self.is_on(FPS_GROUP.first) {
            self.fonts.ascent(HudFont::Hero)
        } else {
            0.0
        };
        // The plate holds the Hero caps with `HERO_PAD` above and below.
        let h = (PLATE_H * s).max(hero + 2.0 * HERO_PAD * s).round();
        // Capsule ends are half discs of the plate's height; content keeps clear of both.
        let inset = if capsule { h / 2.0 } else { 0.0 };
        let cy = h / 2.0;
        self.centre_on(cy);
        let mut x = inset + CONTENT_X * s;
        let mut any = false;
        if fps {
            // The FPS parts sit on the Hero's baseline, its caps centred in the plate.
            if hero > 0.0 {
                self.baseline = (cy + hero / 2.0).round();
            }
            x = self.parts(x, &FPS_GROUP);
            self.centre_on(cy);
            any = true;
        }
        for g in &GROUPS {
            if !self.on(g) {
                continue;
            }
            if any {
                let hx = x + GROUP_GAP * s;
                self.hair(hx, cy - HAIR_H * s / 2.0, hx, cy + HAIR_H * s / 2.0);
                x = hx + (HAIR_W + GROUP_GAP) * s;
            }
            let vx = x + self.label(x, g.label) + LABEL_GAP * s;
            x = self.parts(vx, g);
            any = true;
        }
        if !any {
            x += self.label(x, IDLE_LABEL);
        }
        let end = x + PAD_RIGHT * s;
        if capsule {
            return (end + inset, h, inset);
        }
        self.hatch(end, h);
        (end + HATCH_W * s, h, inset)
    }

    fn vertical(&mut self, right_bar: bool) -> (f32, f32) {
        let s = self.s;
        // Mirror horizontal padding when the vertical lead bar docks on the right edge.
        let (left_pad, right_pad) = if right_bar {
            (PAD_RIGHT * s, CONTENT_X * s)
        } else {
            (CONTENT_X * s, PAD_RIGHT * s)
        };
        let label_x = left_pad;
        let mut widest: Option<f32> = None;
        for g in &GROUPS {
            if self.on(g) {
                let w = self.label_width(g.label);
                widest = Some(widest.map_or(w, |prev| prev.max(w)));
            }
        }
        let values_x = label_x + widest.map_or(0.0, |w| w + LABEL_COL_GAP * s);

        let mut top = ROW_PAD * s;
        let mut right = label_x;
        let mut any = false;
        if self.include_fps && self.on(&FPS_GROUP) {
            let h = FPS_ROW_H * s;
            self.centre_on(top + h / 2.0);
            right = right.max(self.parts(values_x, &FPS_GROUP));
            top += h;
            any = true;
        }
        for g in &GROUPS {
            if !self.on(g) {
                continue;
            }
            let h = ROW_H * s;
            self.centre_on(top + h / 2.0);
            right = right.max(label_x + self.label(label_x, g.label));
            right = right.max(self.parts(values_x, g));
            top += h;
            any = true;
        }
        if !any {
            let h = ROW_H * s;
            self.centre_on(top + h / 2.0);
            right = label_x + self.label(label_x, IDLE_LABEL);
            top += h;
        }
        (right + right_pad, top + ROW_PAD * s)
    }

    /// Puts the baseline so that `Value` caps are vertically centred on `cy`.
    fn centre_on(&mut self, cy: f32) {
        self.baseline = (cy + self.value_ascent / 2.0).round();
    }

    fn is_on(&self, key: usize) -> bool {
        self.block.metric_mask & (1 << key) != 0
    }

    fn on(&self, g: &Group) -> bool {
        (g.first..g.end).any(|key| self.is_on(key))
    }

    /// The group's parts whose key is on, in [`KEYS`] order, from `x`; returns the end x.
    fn parts(&mut self, mut x: f32, g: &Group) -> f32 {
        let mut first = true;
        for (key, &(kind, read)) in METRICS.iter().enumerate().take(g.end).skip(g.first) {
            if !self.is_on(key) {
                continue;
            }
            if !first {
                x += g.gap * self.s;
            }
            first = false;
            x = self.part(x, kind, read(self.block));
        }
        x
    }

    /// One key with its decorations from `x`; returns the end x.
    fn part(&mut self, mut x: f32, kind: Kind, v: Option<f64>) -> f32 {
        let b = self.block;
        let (rgba, v, prec, unit) = match kind {
            Kind::Hero => {
                let lx = self.value(x, HudFont::Hero, VALUE, v, 0, "") + HERO_GAP * self.s;
                return lx + self.label(lx, FPS_GROUP.label);
            }
            Kind::Low(tag) => {
                x += self.label(x, tag) + TAG_GAP * self.s;
                (VALUE, v, 0, "")
            }
            Kind::Ms => (VALUE, v, 1, "ms"),
            Kind::Pct => (VALUE, v, 0, "%"),
            Kind::Load => (level(v, b.warn_load, b.crit_load), v, 0, "%"),
            Kind::Temp => (level(v, b.warn_temp, b.crit_temp), v, 0, "°"),
            Kind::Watt => (VALUE, v, 0, "W"),
            Kind::Clock => match v {
                Some(mhz) if mhz >= 1000.0 => (VALUE, Some(mhz / 1000.0), 1, "GHz"),
                _ => (VALUE, v, 0, "MHz"),
            },
            Kind::GiB => (VALUE, v.map(|n| n / GIB), 1, "GB"),
            Kind::Rate(dir) => {
                x += self.arrow(x, dir) + TAG_GAP * self.s;
                match v {
                    Some(bps) if bps >= MIB => (VALUE, Some(bps / MIB), 1, "MB/s"),
                    _ => (VALUE, v.map(|bps| bps / KIB), 0, "KB/s"),
                }
            }
        };
        self.value(x, HudFont::Value, rgba, v, prec, unit)
    }

    /// A number with `prec` decimals and its unit; unavailable draws the dash and no
    /// unit. Returns the end x.
    fn value(
        &mut self,
        x: f32,
        font: HudFont,
        rgba: u32,
        v: Option<f64>,
        prec: usize,
        unit: &str,
    ) -> f32 {
        let Some(v) = v else {
            return x + self.dash(x, font);
        };
        let end = x + self.text(x, font, rgba, format_args!("{v:.prec$}"));
        if unit.is_empty() {
            return end;
        }
        let ux = end + UNIT_GAP * self.s;
        ux + self.text(ux, HudFont::Unit, UNIT, format_args!("{unit}"))
    }

    /// Extra advance after every label character, px.
    fn tracking(&self) -> f32 {
        LABEL_TRACKING_EM * HudFont::Label.px(self.s)
    }

    /// Draws `label` upper case from `x`, one command per character, each followed by the
    /// tracking. Returns the advance.
    fn label(&mut self, x: f32, label: &str) -> f32 {
        let tracking = self.tracking();
        let mut pen = x;
        for c in label.chars() {
            let start = self.out.text.len();
            self.out.text.push(c.to_ascii_uppercase());
            let (advance, inset) = self.fonts.slot(HudFont::Label, &self.out.text[start..]);
            let len = self.out.text.len() - start;
            self.glyph(pen + inset, HudFont::Label, UNIT, start, len);
            pen += advance + tracking;
        }
        pen - x
    }

    /// The advance [`Builder::label`] gives `label`, without drawing it.
    fn label_width(&mut self, label: &str) -> f32 {
        let tracking = self.tracking();
        let mut buf = [0; 4];
        label
            .chars()
            .map(|c| {
                let c = c.to_ascii_uppercase().encode_utf8(&mut buf);
                self.fonts.slot(HudFont::Label, c).0 + tracking
            })
            .sum()
    }

    /// Appends `args` to the frame's text and draws it from `x`: every digit centred in its
    /// cell with a command of its own, the other characters as whole runs. Returns the advance.
    fn text(&mut self, x: f32, font: HudFont, rgba: u32, args: fmt::Arguments<'_>) -> f32 {
        let mut at = self.out.text.len();
        // Writing into a `String` fails only when a `Display` impl does; ours are numbers, `&str`.
        let _ = self.out.text.write_fmt(args);
        let end = self.out.text.len();
        let mut pen = x;
        while at < end {
            let rest = &self.out.text.as_bytes()[at..end];
            let len = if rest[0].is_ascii_digit() {
                1
            } else {
                rest.iter()
                    .position(u8::is_ascii_digit)
                    .unwrap_or(rest.len())
            };
            let (advance, inset) = self.fonts.slot(font, &self.out.text[at..at + len]);
            self.glyph(pen + inset, font, rgba, at, len);
            pen += advance;
            at += len;
        }
        pen - x
    }

    /// One `Text` command for `len` bytes of the frame's text from `start`, at `x` on the
    /// current baseline, after its shadow while the plate is nearly transparent.
    fn glyph(&mut self, x: f32, font: HudFont, rgba: u32, start: usize, len: usize) {
        let (x, start, len) = (x.round(), start as u16, len as u16);
        if self.shadow {
            let baseline = (self.baseline + SHADOW_DY * self.s).round();
            self.out.cmds.push(HudCmd::Text {
                x,
                baseline,
                font,
                rgba: SHADOW,
                start,
                len,
            });
        }
        let baseline = self.baseline;
        self.out.cmds.push(HudCmd::Text {
            x,
            baseline,
            font,
            rgba,
            start,
            len,
        });
    }

    /// Unavailable value: a short bar at the x-height centre of `font`. Returns its width.
    fn dash(&mut self, x: f32, font: HudFont) -> f32 {
        let cy = self.baseline - self.fonts.ascent(font) * X_HEIGHT_PER_CAP / 2.0;
        let (w, h) = (DASH_W * self.s, DASH_H * self.s);
        self.rect(x, cy - h / 2.0, x + w, cy + h / 2.0, UNIT);
        w
    }

    /// Rate direction triangle, centred on the `Value` caps. Returns its width.
    fn arrow(&mut self, x: f32, dir: Arrow) -> f32 {
        let (w, h) = (ARROW_W * self.s, ARROW_H * self.s);
        let cy = self.baseline - self.value_ascent / 2.0;
        let (top, bottom) = (cy - h / 2.0, cy + h / 2.0);
        match dir {
            Arrow::Up => self.tri([x + w / 2.0, top], [x + w, bottom], [x, bottom], UNIT),
            Arrow::Down => self.tri([x, top], [x + w, top], [x + w / 2.0, bottom], UNIT),
        }
        w
    }

    /// `/` lines every [`HATCH_STEP`] across the end-cap zone starting at `x`, clipped to it.
    fn hatch(&mut self, x: f32, h: f32) {
        let (w, step) = (HATCH_W * self.s, HATCH_STEP * self.s);
        for k in 1..HATCH_LINES {
            // The line x + y = c, from its bottom-left to its top-right end inside the zone.
            let c = x + k as f32 * step;
            let (x0, x1) = ((c - h).max(x), c.min(x + w));
            self.hair(x0, c - x0, x1, c - x1);
        }
    }

    /// The rounded plate as one shape. A fan of translucent triangles showed its seams as
    /// lighter spokes in the ends: each triangle is antialiased on its own.
    fn capsule(&mut self, w: f32, h: f32, rgba: u32) {
        let (w, h) = (w.round(), h.round());
        self.out.cmds.push(HudCmd::Capsule {
            x: 0.0,
            y: 0.0,
            w,
            h,
            rgba,
        });
    }

    /// Filled rect between two corners; each final coordinate is rounded.
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgba: u32) {
        let (x, y) = (x0.round(), y0.round());
        let (w, h) = (x1.round() - x, y1.round() - y);
        self.out.cmds.push(HudCmd::Rect { x, y, w, h, rgba });
    }

    fn tri(&mut self, a: [f32; 2], b: [f32; 2], c: [f32; 2], rgba: u32) {
        let (a, b, c) = (snap(a), snap(b), snap(c));
        self.out.cmds.push(HudCmd::Tri { a, b, c, rgba });
    }

    /// A [`HAIR_W`] line in the hair colour.
    fn hair(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let width = (HAIR_W * self.s).round().max(1.0);
        let ([x0, y0], [x1, y1]) = (snap([x0, y0]), snap([x1, y1]));
        self.out.cmds.push(HudCmd::Line {
            x0,
            y0,
            x1,
            y1,
            width,
            rgba: HAIR,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every glyph 8 px wide, cap height 10 px, at any scale.
    struct Fake;

    impl HudMeasure for Fake {
        fn width(&mut self, _: HudFont, _: f32, text: &str) -> f32 {
            8.0 * text.chars().count() as f32
        }
        fn ascent(&mut self, _: HudFont, _: f32) -> f32 {
            10.0
        }
    }

    /// Like [`Fake`], but `1` is 4 px wide: proportional digits.
    struct NarrowOne;

    impl HudMeasure for NarrowOne {
        fn width(&mut self, _: HudFont, _: f32, text: &str) -> f32 {
            text.chars().map(|c| if c == '1' { 4.0 } else { 8.0 }).sum()
        }
        fn ascent(&mut self, _: HudFont, _: f32) -> f32 {
            10.0
        }
    }

    const ALL_KEYS: u32 = (1 << KEYS.len()) - 1;
    /// Label tracking under [`Fake`] at scale 1: 0.14 × 11 px.
    const TRACK: f32 = 0.14 * 11.0;

    fn bit(key: &str) -> u32 {
        1 << KEYS.iter().position(|k| *k == key).expect("known key")
    }

    fn mask(keys: &[&str]) -> u32 {
        keys.iter().fold(0, |m, k| m | bit(k))
    }

    fn frame(b: &OsdSharedBlock, include_fps: bool) -> HudFrame {
        let mut f = HudFrame::default();
        build(b, include_fps, &mut Fake, &mut f);
        f
    }

    /// Every metric available.
    fn full_block() -> OsdSharedBlock {
        let mut b = OsdSharedBlock::default();
        b.fps = 144.0;
        b.low1_fps = 120.0;
        b.low01_fps = 98.0;
        b.frametime_ms = 6.9;
        b.cpu_load = 11.0;
        b.cpu_temp = 22.0;
        b.cpu_power_w = 33.0;
        b.cpu_clock_mhz = 444.0;
        b.gpu_load = 12.0;
        b.gpu_temp = 44.0;
        b.gpu_power_w = 320.0;
        b.gpu_clock_mhz = 2730.0;
        b.gpu_mem_clock_mhz = 10_500.0;
        b.gpu_fan_pct = 45.0;
        b.vram_used_mb = 6144;
        b.vram_total_mb = 24_576;
        b.vram_used_bytes = 6 << 30;
        b.ram_used_mb = 8192;
        b.ram_total_mb = 32_768;
        b.ram_used_bytes = 8 << 30;
        b.disk_pct = 3.0;
        b.disk_read_bps = 2048.0;
        b.disk_write_bps = 4096.0;
        b.net_up_bps = 1024.0;
        b.net_down_bps = 8192.0;
        b
    }

    struct Drawn<'f> {
        text: &'f str,
        font: HudFont,
        rgba: u32,
        x: f32,
        baseline: f32,
        start: usize,
        end: usize,
    }

    /// Drawn `Text` commands (glyphs and runs), shadows excluded.
    fn texts(f: &HudFrame) -> Vec<Drawn<'_>> {
        f.cmds
            .iter()
            .filter_map(|c| match *c {
                HudCmd::Text {
                    x,
                    baseline,
                    font,
                    rgba,
                    start,
                    len,
                } if rgba != SHADOW => {
                    let (start, end) = (usize::from(start), usize::from(start + len));
                    Some(Drawn {
                        text: &f.text[start..end],
                        font,
                        rgba,
                        x,
                        baseline,
                        start,
                        end,
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// The drawn commands joined back into the words they were cut from: same role, colour
    /// and baseline, adjacent in the frame's text and no more than one glyph slot apart.
    fn words(f: &HudFrame) -> Vec<Drawn<'_>> {
        let mut out: Vec<Drawn<'_>> = Vec::new();
        let mut last_x = f32::MIN;
        for t in texts(f) {
            let x = t.x;
            match out.last_mut() {
                Some(w)
                    if w.font == t.font
                        && w.rgba == t.rgba
                        && w.baseline == t.baseline
                        && w.end == t.start
                        && x > last_x
                        && x - last_x <= 12.0 =>
                {
                    w.end = t.end;
                    w.text = &f.text[w.start..w.end];
                }
                _ => out.push(t),
            }
            last_x = x;
        }
        out
    }

    fn strings(f: &HudFrame) -> Vec<&str> {
        words(f).into_iter().map(|t| t.text).collect()
    }

    fn count(f: &HudFrame, pred: impl Fn(&HudCmd) -> bool) -> usize {
        f.cmds.iter().filter(|c| pred(c)).count()
    }

    fn dashes(f: &HudFrame) -> usize {
        count(f, |c| matches!(c, HudCmd::Rect { rgba: UNIT, .. }))
    }

    fn tris(f: &HudFrame) -> usize {
        count(f, |c| matches!(c, HudCmd::Tri { .. }))
    }

    fn hairs(f: &HudFrame) -> usize {
        count(f, |c| matches!(c, HudCmd::Line { x0, x1, .. } if x0 == x1))
    }

    #[test]
    fn hud_formats_every_key_and_the_unavailable_case() {
        type Case = (
            &'static str,
            fn(&mut OsdSharedBlock),
            &'static [&'static str],
            &'static [&'static str],
        );
        let cases: [Case; 23] = [
            ("fps", |b| b.fps = 143.6, &["144", "FPS"], &["FPS"]),
            ("fps.low1", |b| b.low1_fps = 98.2, &["1%", "98"], &["1%"]),
            (
                "fps.low01",
                |b| b.low01_fps = 61.0,
                &["0.1%", "61"],
                &["0.1%"],
            ),
            (
                "fps.frametime",
                |b| b.frametime_ms = 6.94,
                &["6.9", "ms"],
                &[],
            ),
            (
                "cpu.util",
                |b| b.cpu_load = 37.4,
                &["CPU", "37", "%"],
                &["CPU"],
            ),
            (
                "cpu.temp",
                |b| b.cpu_temp = 41.2,
                &["CPU", "41", "°"],
                &["CPU"],
            ),
            (
                "cpu.power",
                |b| b.cpu_power_w = 94.0,
                &["CPU", "94", "W"],
                &["CPU"],
            ),
            (
                "cpu.freq",
                |b| b.cpu_clock_mhz = 5520.0,
                &["CPU", "5.5", "GHz"],
                &["CPU"],
            ),
            (
                "gpu.util",
                |b| b.gpu_load = 12.0,
                &["GPU", "12", "%"],
                &["GPU"],
            ),
            (
                "gpu.temp",
                |b| b.gpu_temp = 44.0,
                &["GPU", "44", "°"],
                &["GPU"],
            ),
            (
                "gpu.power",
                |b| b.gpu_power_w = 320.4,
                &["GPU", "320", "W"],
                &["GPU"],
            ),
            (
                "gpu.coreClock",
                |b| b.gpu_clock_mhz = 2730.0,
                &["GPU", "2.7", "GHz"],
                &["GPU"],
            ),
            (
                "gpu.memClock",
                |b| b.gpu_mem_clock_mhz = 875.0,
                &["GPU", "875", "MHz"],
                &["GPU"],
            ),
            (
                "gpu.fan",
                |b| b.gpu_fan_pct = 45.0,
                &["GPU", "45", "%"],
                &["GPU"],
            ),
            (
                "gpu.vramPct",
                |b| {
                    b.vram_used_mb = 6144;
                    b.vram_total_mb = 24_576;
                },
                &["GPU", "25", "%"],
                &["GPU"],
            ),
            (
                "gpu.vramUsed",
                |b| b.vram_used_bytes = 13 << 29,
                &["GPU", "6.5", "GB"],
                &["GPU"],
            ),
            (
                "mem.util",
                |b| {
                    b.ram_used_mb = 8192;
                    b.ram_total_mb = 32_768;
                },
                &["RAM", "25", "%"],
                &["RAM"],
            ),
            (
                "mem.used",
                |b| b.ram_used_bytes = (12 << 30) + (300 << 20),
                &["RAM", "12.3", "GB"],
                &["RAM"],
            ),
            (
                "disk.util",
                |b| b.disk_pct = 3.0,
                &["DISK", "3", "%"],
                &["DISK"],
            ),
            (
                "disk.read",
                |b| b.disk_read_bps = 512.0 * 1024.0,
                &["DISK", "512", "KB/s"],
                &["DISK"],
            ),
            (
                "disk.write",
                |b| b.disk_write_bps = 3.5 * 1_048_576.0,
                &["DISK", "3.5", "MB/s"],
                &["DISK"],
            ),
            (
                "net.up",
                |b| b.net_up_bps = 48.0 * 1024.0,
                &["NET", "48", "KB/s"],
                &["NET"],
            ),
            (
                "net.down",
                |b| b.net_down_bps = 1.2 * 1_048_576.0,
                &["NET", "1.2", "MB/s"],
                &["NET"],
            ),
        ];
        assert_eq!(cases.map(|c| c.0), KEYS);
        for (key, set, shown, unavailable) in cases {
            let arrows = usize::from(
                key.starts_with("net.") || key.starts_with("disk.r") || key.starts_with("disk.w"),
            );
            let mut b = OsdSharedBlock::default();
            b.metric_mask = bit(key);
            set(&mut b);
            let f = frame(&b, true);
            assert_eq!(strings(&f), shown, "{key}");
            assert_eq!((dashes(&f), tris(&f)), (0, arrows), "{key}");

            // Defaults: every metric unavailable.
            b = OsdSharedBlock::default();
            b.metric_mask = bit(key);
            let f = frame(&b, true);
            assert_eq!(strings(&f), unavailable, "{key} unavailable");
            assert_eq!((dashes(&f), tris(&f)), (1, arrows), "{key} unavailable");
        }

        // Roles: hero value, label, value, unit.
        let mut b = full_block();
        b.metric_mask = mask(&["fps", "cpu.util"]);
        let fonts: Vec<HudFont> = words(&frame(&b, true)).iter().map(|t| t.font).collect();
        assert_eq!(
            fonts,
            [
                HudFont::Hero,
                HudFont::Label,
                HudFont::Label,
                HudFont::Value,
                HudFont::Unit
            ]
        );

        // Clock and rate unit switches at their boundaries.
        b.metric_mask = mask(&["cpu.freq", "net.up"]);
        b.cpu_clock_mhz = 999.0;
        b.net_up_bps = 1_048_575.0;
        assert_eq!(
            strings(&frame(&b, true)),
            ["CPU", "999", "MHz", "NET", "1024", "KB/s"]
        );
        b.cpu_clock_mhz = 1000.0;
        b.net_up_bps = 1_048_576.0;
        assert_eq!(
            strings(&frame(&b, true)),
            ["CPU", "1.0", "GHz", "NET", "1.0", "MB/s"]
        );
    }

    #[test]
    fn hud_digits_sit_in_cells_and_labels_are_tracked() {
        let mut b = full_block();
        b.metric_mask = mask(&["fps", "fps.low1", "fps.frametime"]);
        b.fps = 111.0;
        b.low1_fps = 88.0;
        b.frametime_ms = 11.1;
        let mut f = HudFrame::default();
        build(&b, true, &mut NarrowOne, &mut f);
        let drawn: Vec<(&str, HudFont, f32)> =
            texts(&f).iter().map(|t| (t.text, t.font, t.x)).collect();
        // Cells are 8 wide (the widest digit); a 4 px `1` sits 2 px in. Labels advance by
        // their glyph (or digit cell) + 1.54. `.` and the unit are whole runs.
        let fps_label = 13.0 + 24.0 + 5.0;
        let low = fps_label + 3.0 * (8.0 + TRACK) + 9.0;
        let low_value = low + 2.0 * (8.0 + TRACK) + 4.0;
        let ms = low_value + 16.0 + 9.0;
        let expect = [
            ("1", HudFont::Hero, 15.0),
            ("1", HudFont::Hero, 23.0),
            ("1", HudFont::Hero, 31.0),
            ("F", HudFont::Label, fps_label),
            ("P", HudFont::Label, fps_label + 8.0 + TRACK),
            ("S", HudFont::Label, fps_label + 2.0 * (8.0 + TRACK)),
            ("1", HudFont::Label, low + 2.0),
            ("%", HudFont::Label, low + 8.0 + TRACK),
            ("8", HudFont::Value, low_value),
            ("8", HudFont::Value, low_value + 8.0),
            ("1", HudFont::Value, ms + 2.0),
            ("1", HudFont::Value, ms + 10.0),
            (".", HudFont::Value, ms + 16.0),
            ("1", HudFont::Value, ms + 26.0),
            ("ms", HudFont::Unit, ms + 32.0 + 1.0),
        ]
        .map(|(t, font, x)| (t, font, f32::round(x)));
        assert_eq!(drawn, expect);

        // A changing number keeps its neighbours in place.
        b.fps = 888.0;
        build(&b, true, &mut NarrowOne, &mut f);
        let xs: Vec<f32> = texts(&f).iter().map(|t| t.x).collect();
        assert_eq!(xs[..3], [13.0, 21.0, 29.0]);
        assert_eq!(xs[3..], expect[3..].iter().map(|e| e.2).collect::<Vec<_>>());
    }

    #[test]
    fn hud_threshold_colours_at_the_boundaries() {
        fn colour(key: &str, set: fn(&mut OsdSharedBlock, f32), v: f32) -> u32 {
            let mut b = OsdSharedBlock::default();
            b.metric_mask = bit(key);
            set(&mut b, v);
            words(&frame(&b, true))[1].rgba
        }
        type Set = fn(&mut OsdSharedBlock, f32);
        let loads: [(&str, Set); 4] = [
            ("cpu.util", |b, v| b.cpu_load = v),
            ("gpu.util", |b, v| b.gpu_load = v),
            ("mem.util", |b, v| {
                b.ram_total_mb = 10_000;
                b.ram_used_mb = (v * 100.0) as u32;
            }),
            ("disk.util", |b, v| b.disk_pct = v),
        ];
        for (key, set) in loads {
            assert_eq!(colour(key, set, 59.0), VALUE, "{key}");
            assert_eq!(colour(key, set, 60.0), WARN, "{key}");
            assert_eq!(colour(key, set, 84.5), WARN, "{key}");
            assert_eq!(colour(key, set, 85.0), CRIT, "{key}");
        }
        let temps: [(&str, Set); 2] = [
            ("cpu.temp", |b, v| b.cpu_temp = v),
            ("gpu.temp", |b, v| b.gpu_temp = v),
        ];
        for (key, set) in temps {
            assert_eq!(colour(key, set, 49.0), VALUE, "{key}");
            assert_eq!(colour(key, set, 50.0), WARN, "{key}");
            assert_eq!(colour(key, set, 69.5), WARN, "{key}");
            assert_eq!(colour(key, set, 70.0), CRIT, "{key}");
        }
        // Other percentages have no thresholds.
        assert_eq!(colour("gpu.fan", |b, v| b.gpu_fan_pct = v, 99.0), VALUE);
        // The thresholds come from the block.
        let mut b = OsdSharedBlock::default();
        b.metric_mask = bit("cpu.util");
        b.cpu_load = 30.0;
        b.warn_load = 30.0;
        assert_eq!(words(&frame(&b, true))[1].rgba, WARN);
    }

    #[test]
    fn hud_groups_in_order_and_values_in_key_order() {
        let mut b = full_block();
        b.metric_mask = ALL_KEYS;
        let f = frame(&b, true);
        let all = words(&f);
        let labels: Vec<&str> = all
            .iter()
            .filter(|t| t.font == HudFont::Label)
            .map(|t| t.text)
            .collect();
        assert_eq!(
            labels,
            ["FPS", "1%", "0.1%", "CPU", "GPU", "RAM", "DISK", "NET"]
        );
        assert!(
            all.windows(2).all(|w| w[0].x < w[1].x),
            "one line, left to right"
        );
        assert_eq!(hairs(&f), 5);
        let cpu = all.iter().position(|t| t.text == "CPU").expect("CPU group");
        let cpu_parts: Vec<&str> = all[cpu..cpu + 9].iter().map(|t| t.text).collect();
        assert_eq!(
            cpu_parts,
            ["CPU", "11", "%", "22", "°", "33", "W", "444", "MHz"]
        );

        let f = frame(&b, false);
        let labels: Vec<&str> = words(&f)
            .iter()
            .filter(|t| t.font == HudFont::Label)
            .map(|t| t.text)
            .collect();
        assert_eq!(labels, ["CPU", "GPU", "RAM", "DISK", "NET"]);
        assert_eq!(hairs(&f), 4);
    }

    #[test]
    fn hud_key_that_is_off_is_absent() {
        let mut b = full_block();
        b.metric_mask = mask(&["cpu.util", "cpu.power"]);
        b.cpu_temp = 61.0;
        assert_eq!(strings(&frame(&b, true)), ["CPU", "11", "%", "33", "W"]);
        b.metric_mask = mask(&["fps.low1", "fps.frametime"]);
        assert_eq!(strings(&frame(&b, true)), ["1%", "120", "6.9", "ms"]);
    }

    #[test]
    fn hud_nothing_selected_draws_the_idle_label() {
        let mut b = full_block();
        b.metric_mask = 0;
        assert_eq!(strings(&frame(&b, true)), [IDLE_LABEL]);
        b.metric_mask = mask(&["fps", "fps.low1"]);
        assert_eq!(strings(&frame(&b, false)), [IDLE_LABEL]);
        b.style = STYLE_VERTICAL;
        let f = frame(&b, false);
        assert_eq!(strings(&f), [IDLE_LABEL]);
        let width = 13.0 + 9.0 * (8.0 + TRACK) + 8.0;
        assert_eq!((f.width, f.height), (width.round(), 6.0 + 22.0 + 6.0));
    }

    #[test]
    fn hud_horizontal_geometry() {
        let mut b = full_block();
        b.metric_mask = mask(&["cpu.util", "gpu.util"]);
        b.color_rgba = 0xFEEF_00FF;
        let f = frame(&b, true);
        // CPU 13 / 23 / 32 ..41.62 | 47.62 "11" 63.62 | 64.62 "%" 72.62 | hair 82.62
        // | GPU 93.62 / 103.16 / 112.70 ..122.24 | 128.24 "12" 144.24 | 145.24 "%" 153.24
        // | pad 8 | hatch 161.24..173.24
        assert_eq!((f.width, f.height), (173.0, 28.0));
        assert_eq!(
            f.cmds[0],
            HudCmd::Rect {
                x: 0.0,
                y: 0.0,
                w: 173.0,
                h: 28.0,
                rgba: 0x1919_198C
            }
        );
        assert_eq!(
            f.cmds[1],
            HudCmd::Rect {
                x: 0.0,
                y: 0.0,
                w: 3.0,
                h: 28.0,
                rgba: 0xFEEF_00FF
            }
        );
        let glyphs: Vec<(&str, f32)> = texts(&f).iter().map(|t| (t.text, t.x)).collect();
        assert_eq!(
            glyphs,
            [
                ("C", 13.0),
                ("P", 23.0),
                ("U", 32.0),
                ("1", 48.0),
                ("1", 56.0),
                ("%", 65.0),
                ("G", 94.0),
                ("P", 103.0),
                ("U", 113.0),
                ("1", 128.0),
                ("2", 136.0),
                ("%", 145.0)
            ]
        );
        assert!(texts(&f).iter().all(|t| t.baseline == 19.0));
        let sep = HudCmd::Line {
            x0: 83.0,
            y0: 8.0,
            x1: 83.0,
            y1: 20.0,
            width: 1.0,
            rgba: HAIR,
        };
        assert!(f.cmds.contains(&sep));
        let hatch: Vec<HudCmd> = f
            .cmds
            .iter()
            .copied()
            .filter(|c| matches!(c, HudCmd::Line { x0, x1, .. } if x0 != x1))
            .collect();
        assert_eq!(hatch.len(), 9);
        for c in hatch {
            let HudCmd::Line { x0, y0, x1, y1, .. } = c else {
                unreachable!()
            };
            assert_eq!(x1 - x0, y0 - y1, "45°");
            assert!((161.0..=173.0).contains(&x0) && (161.0..=173.0).contains(&x1));
            assert!((0.0..=28.0).contains(&y0) && (0.0..=28.0).contains(&y1));
        }
        // Arrows point the right way.
        b.metric_mask = mask(&["net.up", "net.down"]);
        let f = frame(&b, true);
        let arrows: Vec<HudCmd> = f
            .cmds
            .iter()
            .copied()
            .filter(|c| matches!(c, HudCmd::Tri { .. }))
            .collect();
        let [HudCmd::Tri {
            a: up, b: up_base, ..
        }, HudCmd::Tri {
            a: down_base,
            c: down,
            ..
        }] = arrows[..]
        else {
            panic!("two arrows: {arrows:?}");
        };
        assert!(up[1] < up_base[1] && down[1] > down_base[1]);
    }

    #[test]
    fn hud_vertical_geometry() {
        let mut b = full_block();
        b.style = STYLE_VERTICAL;
        b.metric_mask = mask(&["fps", "cpu.util"]);
        let f = frame(&b, true);
        // Label column 13 + "CPU" 28.62 + 10 = 51.62. FPS row 6..36, CPU row 36..58.
        // FPS row: "144" 51.62..75.62, "FPS" 80.62..109.24.
        assert_eq!((f.width, f.height), (117.0, 6.0 + 30.0 + 22.0 + 6.0));
        let rows: Vec<(&str, f32, f32)> = words(&f)
            .iter()
            .map(|t| (t.text, t.x, t.baseline))
            .collect();
        assert_eq!(
            rows,
            [
                ("144", 52.0, 26.0),
                ("FPS", 81.0, 26.0),
                ("CPU", 13.0, 52.0),
                ("11", 52.0, 52.0),
                ("%", 69.0, 52.0)
            ]
        );
        assert_eq!(
            f.cmds[1],
            HudCmd::Rect {
                x: 0.0,
                y: 0.0,
                w: 3.0,
                h: 64.0,
                rgba: b.color_rgba
            }
        );
        assert_eq!(
            count(&f, |c| matches!(c, HudCmd::Line { .. })),
            0,
            "no hair lines, no hatch"
        );
        // Rounded is a horizontal shape: vertical stays square.
        b.rounded = 1;
        assert_eq!(count(&frame(&b, true), |c| matches!(c, HudCmd::Capsule { .. })), 0);
        // Without labelled rows the value column starts where the labels would.
        b.metric_mask = bit("fps");
        assert_eq!(texts(&frame(&b, true))[0].x, 13.0);
    }

    #[test]
    fn hud_vertical_right_anchor_moves_bar_to_right() {
        for a in [anchor::TOP_RIGHT, anchor::BOTTOM_RIGHT] {
            let mut b = full_block();
            b.style = STYLE_VERTICAL;
            b.anchor = a;
            b.metric_mask = mask(&["fps", "cpu.util"]);
            let f = frame(&b, true);
            assert_eq!((f.width, f.height), (117.0, 64.0));
            assert_eq!(
                f.cmds[1],
                HudCmd::Rect {
                    x: 114.0,
                    y: 0.0,
                    w: 3.0,
                    h: 64.0,
                    rgba: b.color_rgba,
                }
            );
            let rows: Vec<(&str, f32, f32)> = words(&f)
                .iter()
                .map(|t| (t.text, t.x, t.baseline))
                .collect();
            assert_eq!(
                rows,
                [
                    ("144", 47.0, 26.0),
                    ("FPS", 76.0, 26.0),
                    ("CPU", 8.0, 52.0),
                    ("11", 47.0, 52.0),
                    ("%", 64.0, 52.0),
                ]
            );
        }
        for a in [anchor::TOP_LEFT, anchor::TOP_CENTER, anchor::BOTTOM_CENTER] {
            let mut b = full_block();
            b.style = STYLE_VERTICAL;
            b.anchor = a;
            b.metric_mask = mask(&["fps", "cpu.util"]);
            let f = frame(&b, true);
            assert_eq!(
                f.cmds[1],
                HudCmd::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 3.0,
                    h: 64.0,
                    rgba: b.color_rgba,
                }
            );
        }
    }

    #[test]
    fn hud_rounded_capsule() {
        let mut b = full_block();
        b.rounded = 1;
        b.metric_mask = bit("cpu.util");
        let f = frame(&b, true);
        // Bar 14..17, CPU 27..55.62, "11" 61.62..77.62, "%" 78.62..86.62, pad 8, the right cap
        // 14 (the content stays clear of the curve), no hatch.
        assert_eq!(f.width, 109.0);
        // One shape for the whole plate: a fan of translucent pieces showed seams.
        assert_eq!(
            f.cmds[0],
            HudCmd::Capsule {
                x: 0.0,
                y: 0.0,
                w: 109.0,
                h: 28.0,
                rgba: 0x1919_198C
            }
        );
        assert_eq!(tris(&f), 0);
        assert_eq!(
            f.cmds[1],
            HudCmd::Rect {
                x: 14.0,
                y: 0.0,
                w: 3.0,
                h: 28.0,
                rgba: b.color_rgba
            }
        );
        assert_eq!(texts(&f)[0].x, 27.0);
        assert_eq!(count(&f, |c| matches!(c, HudCmd::Line { .. })), 0);
    }

    /// Hero caps 24 px tall, every other role 10 px: a real face's FPS value.
    struct TallHero;

    impl HudMeasure for TallHero {
        fn width(&mut self, _: HudFont, _: f32, text: &str) -> f32 {
            8.0 * text.chars().count() as f32
        }
        fn ascent(&mut self, font: HudFont, _: f32) -> f32 {
            if font == HudFont::Hero { 24.0 } else { 10.0 }
        }
    }

    /// The FPS value once filled the 28 px plate to its top edge: the plate grows to keep
    /// `HERO_PAD` around its caps, the capsule ends follow the height, other groups stay centred.
    #[test]
    fn hud_hero_has_room() {
        let mut b = full_block();
        b.rounded = 1;
        b.metric_mask = bit("fps") | bit("cpu.util");
        let mut f = HudFrame::default();
        build(&b, true, &mut TallHero, &mut f);
        // 24 + 2 × 6.
        assert_eq!(f.height, 36.0);
        assert!(matches!(f.cmds[0], HudCmd::Capsule { h: 36.0, .. }));
        // Bar where the left half disc (radius 18) ends.
        assert!(matches!(f.cmds[1], HudCmd::Rect { x: 18.0, h: 36.0, .. }));
        let t = texts(&f);
        let hero: Vec<_> = t.iter().filter(|d| d.font == HudFont::Hero).collect();
        assert!(!hero.is_empty());
        // Caps 6..30: 6 px of plate above and below.
        assert!(hero.iter().all(|d| d.baseline == 30.0));
        assert_eq!(t[0].x, 18.0 + 13.0);
        // The CPU value's caps stay centred: baseline 18 + 10 / 2.
        assert!(t.iter().any(|d| d.font == HudFont::Value && d.baseline == 23.0));
        // Without the FPS value the plate keeps its 28 px.
        b.metric_mask = bit("cpu.util");
        build(&b, true, &mut TallHero, &mut f);
        assert_eq!(f.height, 28.0);
    }

    #[test]
    fn hud_plate_opacity_and_shadows() {
        let mut b = full_block();
        b.metric_mask = bit("cpu.util");
        assert!(frame(&b, true)
            .cmds
            .iter()
            .all(|c| !matches!(c, HudCmd::Text { rgba: SHADOW, .. })));
        b.opacity = 0.2;
        let f = frame(&b, true);
        assert!(matches!(
            f.cmds[0],
            HudCmd::Rect {
                rgba: 0x1919_1933,
                ..
            }
        ));
        let text: Vec<HudCmd> = f
            .cmds
            .iter()
            .copied()
            .filter(|c| matches!(c, HudCmd::Text { .. }))
            .collect();
        // "C" "P" "U" "1" "1" "%", each after its shadow.
        assert_eq!(text.len(), 12);
        for pair in text.chunks(2) {
            let [HudCmd::Text {
                x: sx,
                baseline: sb,
                rgba: SHADOW,
                start: ss,
                len: sl,
                ..
            }, HudCmd::Text {
                x,
                baseline,
                start,
                len,
                ..
            }] = *pair
            else {
                panic!("shadow first: {pair:?}");
            };
            assert_eq!((sx, sb, ss, sl), (x, baseline + 1.0, start, len));
        }
        b.opacity = 0.01;
        let f = frame(&b, true);
        assert_eq!(
            f.cmds[0],
            HudCmd::Rect {
                x: 0.0,
                y: 0.0,
                w: 3.0,
                h: 28.0,
                rgba: b.color_rgba
            },
            "no plate"
        );
    }

    #[test]
    fn hud_place_for_all_anchors() {
        let mut b = OsdSharedBlock::default();
        b.scale = 1.0;
        b.pos_x = 4.0;
        b.pos_y = 6.0;
        let expect = [
            (anchor::TOP_LEFT, (12.0, 14.0)),
            (anchor::TOP_RIGHT, (1808.0, 14.0)),
            (anchor::BOTTOM_LEFT, (12.0, 1038.0)),
            (anchor::BOTTOM_RIGHT, (1808.0, 1038.0)),
            (anchor::TOP_CENTER, (910.0, 14.0)),
            (anchor::BOTTOM_CENTER, (910.0, 1038.0)),
        ];
        for (a, xy) in expect {
            b.anchor = a;
            assert_eq!(place(&b, 1920.0, 1080.0, 100.0, 28.0), xy, "anchor {a}");
        }
        b.anchor = anchor::FREE;
        b.pos_x = 0.5;
        b.pos_y = 0.25;
        assert_eq!(place(&b, 1920.0, 1080.0, 100.0, 28.0), (960.0, 270.0));
        b.pos_x = 0.99;
        b.pos_y = 0.99;
        assert_eq!(
            place(&b, 1920.0, 1080.0, 100.0, 28.0),
            (1820.0, 1052.0),
            "kept inside"
        );
        // The margin scales.
        b.anchor = anchor::TOP_LEFT;
        b.scale = 2.0;
        b.pos_x = 0.0;
        b.pos_y = 0.0;
        assert_eq!(place(&b, 1920.0, 1080.0, 100.0, 28.0), (16.0, 16.0));
    }

    #[test]
    fn hud_build_reuses_the_frame_capacity() {
        let mut b = full_block();
        b.metric_mask = ALL_KEYS;
        b.opacity = 0.2;
        b.rounded = 1;
        let mut f = HudFrame::default();
        build(&b, true, &mut Fake, &mut f);
        let before = (
            f.cmds.capacity(),
            f.text.capacity(),
            f.cmds.as_ptr(),
            f.text.as_ptr(),
        );
        build(&b, true, &mut Fake, &mut f);
        assert_eq!(
            (
                f.cmds.capacity(),
                f.text.capacity(),
                f.cmds.as_ptr(),
                f.text.as_ptr()
            ),
            before
        );
    }

    #[test]
    fn hud_default_mask_is_the_store_default() {
        let b = OsdSharedBlock::default();
        let on: Vec<&str> = KEYS
            .iter()
            .enumerate()
            .filter(|(i, _)| b.metric_mask & (1 << i) != 0)
            .map(|(_, k)| *k)
            .collect();
        assert_eq!(
            on,
            [
                "fps",
                "fps.low1",
                "cpu.util",
                "cpu.temp",
                "gpu.util",
                "gpu.temp",
                "gpu.power",
                "mem.util"
            ]
        );
    }

    /// `usWeightClass`, `sxHeight` and `sCapHeight` from a TrueType file's OS/2 table.
    fn os2(face: &[u8]) -> (u16, u16, u16) {
        let be16 = |at: usize| u16::from_be_bytes([face[at], face[at + 1]]);
        let record = (0..usize::from(be16(4)))
            .map(|i| 12 + 16 * i)
            .find(|&r| &face[r..r + 4] == b"OS/2")
            .expect("OS/2 table");
        let at = u32::from_be_bytes([
            face[record + 8],
            face[record + 9],
            face[record + 10],
            face[record + 11],
        ]) as usize;
        (be16(at + 4), be16(at + 86), be16(at + 88))
    }

    #[test]
    fn hud_font_sizes_and_faces() {
        let px = |s: f32| HudFont::ALL.map(|f| f.px(s));
        assert_eq!(px(1.0), [11.0, 17.0, 12.0, 30.0]);
        assert_eq!(px(1.25), [14.0, 21.0, 15.0, 38.0]);
        assert_eq!(px(0.5), [8.0, 9.0, 8.0, 15.0]);
        assert_ne!(FONT_SEMIBOLD, FONT_BOLD);
        let bold = HudFont::ALL.map(|f| f.bytes() == FONT_BOLD);
        assert_eq!(bold, [true, false, false, true]);
        assert!(HudFont::ALL
            .iter()
            .all(|f| f.bytes() == FONT_BOLD || f.bytes() == FONT_SEMIBOLD));
        assert_eq!(HudFont::ALL.map(HudFont::weight), [700, 600, 600, 700]);
        let family: Vec<u8> = FONT_FAMILY
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        for font in HudFont::ALL {
            let face = font.bytes();
            assert_eq!(face[..4], [0u8, 1, 0, 0], "TrueType");
            let (weight, x_height, cap_height) = os2(face);
            assert_eq!(weight, font.weight(), "{font:?}");
            assert_eq!(
                X_HEIGHT_PER_CAP,
                f32::from(x_height) / f32::from(cap_height)
            );
            assert!(
                face.windows(family.len()).any(|w| w == family),
                "family name"
            );
        }
    }
}
