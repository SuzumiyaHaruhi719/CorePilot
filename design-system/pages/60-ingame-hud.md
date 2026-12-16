# In-game HUD

One design for the two renderers that draw telemetry over a game: the **injected overlay**
(`crates/corepilot-overlay`, Dear ImGui inside the game) and the **desktop OSD plate**
(`crates/corepilot-core/src/desktop_osd.rs`, Direct2D window, used where injection is not possible).
The taskbar plate is not part of this page and stays as it is.

Fact sheet of the current code: `.tmp/inventory/ingame_hud.md` (sections referenced as `inv 3.1` etc.).

## H0. What is wrong today (why this page exists)

- The injected overlay loads no font: it draws Dear ImGui's built-in 13 px bitmap font, has no glyph
  for `—`, `↑`, `↓`, and ignores every user option except the metric rows (always top-left, 16 px,
  scale 1, no plate) (inv 1.A, 2.A, 4).
- The desktop OSD uses the system font "Segoe UI".
- The two renderers format values differently.

After this page: both draw the **same strip from one shared layout model**, in Rajdhani rasterised
at the exact pixel size, and both honour every OSD option.

> Font decision (user, 2026-11-20): HUD numerals, units and micro labels use **Rajdhani**, not the
> app's HarmonyOS Sans. Files: `crates/corepilot-osd-ipc/assets/fonts/` (subsets + `Rajdhani-OFL.txt`).

## H1. Shared model (`crates/corepilot-osd-ipc`)

New module `hud` in `corepilot-osd-ipc` (no new dependencies). It is the only place that knows
formats, order, sizes and colours.

```rust
// The HUD face is Rajdhani (SIL OFL 1.1, Indian Type Foundry): the "technical numerals" role of the endfield-ui
// skill. The two files are subsets (Basic Latin, Latin-1, dashes, arrows; 22 KB each) with the licence next to them.
pub const FONT_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Rajdhani-SemiBold.ttf");
pub const FONT_BOLD: &[u8]     = include_bytes!("../assets/fonts/Rajdhani-Bold.ttf");
pub const FONT_FAMILY: &str = "Rajdhani";            // family name inside both files (weights 600 and 700)

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HudFont { Label, Value, Unit, Hero }       // Label and Hero use FONT_BOLD, Value and Unit FONT_SEMIBOLD
impl HudFont { pub const ALL: [HudFont; 4]; pub fn px(self, scale: f32) -> f32; pub fn bytes(self) -> &'static [u8]; pub fn weight(self) -> u16; }
//  px at scale 1: Label 11, Value 17, Unit 12, Hero 30; result = (base * scale).round().max(8.0)
//
// Text rules, applied by `build` (the renderers only replay commands):
//  - Rajdhani's digits are proportional. Every digit is laid out in a cell as wide as the widest digit of its
//    font role and centred in it, one Text command per digit, so a changing number never shifts its neighbours.
//  - Labels are upper case with 0.14 em of extra advance after every character (one Text command per character).
//  - Everything else is emitted as whole runs.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HudCmd {
    Rect { x: f32, y: f32, w: f32, h: f32, rgba: u32 },              // filled, 0xRRGGBBAA
    Line { x0: f32, y0: f32, x1: f32, y1: f32, width: f32, rgba: u32 },
    Tri  { a: [f32; 2], b: [f32; 2], c: [f32; 2], rgba: u32 },       // filled triangle (arrows)
    Text { x: f32, baseline: f32, font: HudFont, rgba: u32, start: u16, len: u16 },  // bytes of HudFrame::text
}
pub struct HudFrame { pub width: f32, pub height: f32, pub cmds: Vec<HudCmd>, pub text: String }
impl HudFrame { pub fn clear(&mut self); }          // keeps capacity: one frame object is reused forever

pub trait HudMeasure { fn width(&mut self, font: HudFont, scale: f32, text: &str) -> f32;
                       fn ascent(&mut self, font: HudFont, scale: f32) -> f32; }   // baseline to cap top, px

/// Fills `out` (cleared first). Coordinates are px relative to the plate's top-left corner.
pub fn build(block: &OsdSharedBlock, include_fps: bool, m: &mut dyn HudMeasure, out: &mut HudFrame);
/// Top-left corner of the plate inside an area (monitor or swap chain), honouring anchor and offsets.
pub fn place(block: &OsdSharedBlock, area_w: f32, area_h: f32, plate_w: f32, plate_h: f32) -> (f32, f32);
```

### Block version 3

`VERSION = 3`. Fields added to `OsdSharedBlock` (append in this order after `custom_text`; keep it
`#[repr(C)]`, update the size comment and the `Default`):

| Field | Type | Meaning | Default |
|---|---|---|---|
| `style` | u32 | 0 horizontal, 1 vertical | 0 |
| `opacity` | f32 | plate alpha 0..1 | 0.55 |
| `rounded` | u32 | 0 square, 1 capsule ends | 0 |
| `metric_mask` | u32 | bit *i* = key *i* of `hud::KEYS` is shown | the store default metrics |
| `warn_load`, `crit_load`, `warn_temp`, `crit_temp` | f32 | thresholds | 60, 85, 50, 70 |
| `disk_read_bps`, `disk_write_bps` | f32 | | NaN |
| `ram_used_bytes` | u64 | | `u64::MAX` |
| `vram_used_bytes` | u64 | | `u64::MAX` |

Existing fields now really used: `anchor` gains `TOP_CENTER = 4`, `BOTTOM_CENTER = 5`, `FREE = 6`
(with `pos_x`, `pos_y` as 0..1 fractions of the area; otherwise they are offsets in px, already
multiplied by `scale`); `scale` = user scale × DPI scale of the target monitor; `color_rgba` = the
accent (palette `fps` colour, alpha FF). `layout_flags` and `row_colors_rgba` stay in the struct but
the HUD no longer reads them.

`hud::KEYS: [&str; 23]` = the 23 metric keys in the order of `CANONICAL_KEYS` (inv 3.2), grouped
FPS, CPU, GPU, RAM, DISK, NET. Labels: `FPS`, `CPU`, `GPU`, `RAM`, `DISK`, `NET`.

### Formats (value text + unit text; unavailable = a dash command, never a number)

| Key | Value | Unit |
|---|---|---|
| `fps` | `{:.0}` in `Hero` | label `FPS` after it |
| `fps.low1`, `fps.low01` | `{:.0}` | preceded by label `1%` / `0.1%` |
| `fps.frametime` | `{:.1}` | `ms` |
| `*.util`, `gpu.vramPct`, `gpu.fan` | `{:.0}` | `%` |
| `*.temp` | `{:.0}` | `°` |
| `*.power` | `{:.0}` | `W` |
| `cpu.freq`, `gpu.coreClock`, `gpu.memClock` | `{:.1}` when ≥ 1000 MHz, else `{:.0}` | `GHz` / `MHz` |
| `mem.used`, `gpu.vramUsed` | GiB `{:.1}` | `GB` |
| `disk.read`, `disk.write`, `net.up`, `net.down` | `{:.0}` below 1 MiB/s (in KiB/s), else `{:.1}` (MiB/s) | `KB/s` / `MB/s` |

`net.up` / `disk.write` are preceded by an up triangle, `net.down` / `disk.read` by a down triangle
(`Tri`, 6 × 5 px at scale 1, colour of the unit). Unavailable (NaN, ±inf, `u32::MAX`, `u64::MAX`):
`Rect` 7 × 1.5 px at the x-height centre, colour `UNIT`, no unit.

### Colours (fixed; the HUD is always light text on a dark plate)

| Name | Value | Used for |
|---|---|---|
| `PLATE` | `0x191919` at alpha = `opacity` | plate fill (not drawn when `opacity` < 0.02) |
| `ACCENT` | `color_rgba` (Endfield palette: `0xFEEF00`) | lead bar |
| `VALUE` | `0xEEEEEEFF` | values |
| `UNIT` | `0xE8E8E896` | labels, units, dashes, triangles |
| `HAIR` | `0xFFFFFF1E` | separators, hatch |
| `WARN` | `0xFF7600FF` | a `*.util` value ≥ `warn_load`, a `*.temp` value ≥ `warn_temp` |
| `CRIT` | `0xFD4145FF` | ≥ `crit_load` / `crit_temp` |
| `SHADOW` | `0x000000E0` | every text is drawn twice: first in `SHADOW` at +1 px y, only while `opacity` < 0.3 |

### Geometry (px at scale 1; multiply by `scale` and round each final coordinate)

Horizontal (`style` 0): one line.

```
|bar 3|pad 10| FPS group |10| hair |10| CPU group |10| hair |10| … |pad 8| hatch 12 |
height 28
```
- Lead bar: `Rect` x 0, y 0, w 3, h 28, `ACCENT`.
- Baseline of all text: y = 14 + ascent(Value) / 2 (values are vertically centred on their caps).
- Group = label, gap 6, then its values each separated by 7; a unit follows its value after 1.
- FPS group: the `Hero` value, gap 5, label `FPS`; then, each after gap 9: label `1%` gap 4 value;
  label `0.1%` gap 4 value; frametime value + unit. Parts whose key is off are skipped. The FPS
  group is omitted when `include_fps` is false or none of its keys is on.
- Between groups: a `Line` 1 px wide, 12 high, vertically centred, `HAIR`.
- Hatch end cap: 45° `Line`s 1 px wide every 4 px across a 12 px wide zone, clipped to the plate
  height, `HAIR`.
- `rounded` = 1: the plate fill is drawn as a rect inset by 14 px at both ends plus two half discs
  approximated by 8 `Tri` each; the lead bar is drawn 14 px in from the left; no hatch.
- Nothing selected: the label `COREPILOT` alone.

Vertical (`style` 1): one row per group.
- Padding 6 top and bottom; row height 22, FPS row 30; lead bar over the full height.
- Label column starts at x 13; its width is the widest label + 10. Values start after it, laid out
  as in the horizontal group. No hair lines, no hatch.

Width = the right-most extent + right padding 8 (horizontal: after the hatch zone).

### Placement (`place`)

Margin 8 × `scale`. `TOP_LEFT` (m + pos_x, m + pos_y); `TOP_RIGHT` (W − w − m − pos_x, m + pos_y);
`BOTTOM_LEFT`, `BOTTOM_RIGHT` likewise; `TOP_CENTER` ((W − w) / 2, m + pos_y); `BOTTOM_CENTER`
((W − w) / 2, H − h − m − pos_y); `FREE` (pos_x × W, pos_y × H) clamped so the plate stays inside.

### Tests (in `hud`)

A fake `HudMeasure` (every glyph 8 px wide, ascent 10): formats of every key including the
unavailable case; threshold colours at the boundaries; group order; a key that is off is absent;
`place` for all seven anchors; `build` reuses the frame's capacity (second call allocates nothing:
compare `cmds.capacity()` and `text.capacity()` before and after).

## H2. Writer (`corepilot-core/src/overlay_inject.rs`, `store.rs`)

- `publish_metrics` fills every block field from the resolved `OsdConfig` of the target game
  (per-game patch applied): `style`, `opacity`, `rounded`, `metric_mask` (from `metrics`),
  thresholds (`warn_load` …), `anchor` + `pos_x` / `pos_y` (from `position`, `free_x`, `free_y`;
  offsets 0 for the fixed anchors), `scale` = `cfg.scale.clamp(0.75, 2.0)` × DPI scale of the
  monitor the game window is on, `color_rgba` = palette `fps`, the new byte and rate fields.
  The line that forces `anchor::TOP_LEFT` is removed.
- `store.rs`: the `endfield` palette's `fps` becomes `#feef00` (exact token). Nothing else changes.

## H3. Injected overlay (`crates/corepilot-overlay`)

- `format.rs` and the row builder of `render.rs` are deleted; the DLL calls `hud::build`.
- Fonts: implement `ImguiRenderLoop::initialize`: add `HudFont::bytes()` at `HudFont::px(scale)`
  for the four roles (glyph range Basic Latin + Latin-1), with `oversample_h` 2, `oversample_v` 1,
  pixel snapping on. `scale` comes from the block if it is already valid, else 1.0.
- When `scale` later changes by more than 2 %: rebuild the atlas at the new sizes if the hudhook
  version in the lock file exposes a way to do it from `before_render` (read its sources under
  `$CARGO_HOME/registry/src/*/hudhook-*`); if it does not, keep the atlas and draw with
  `set_window_font_scale(new / baked)`. State in the report which of the two was implemented.
- `HudMeasure` = `font.calc_text_size`; ascent from the ImGui font's `ascent`. Measurements are
  made only when the block's `seq` changes; between changes the cached `HudFrame` is replayed:
  `Rect` → `add_rect_filled`, `Line` → `add_line`, `Tri` → `add_triangle_filled`, `Text` →
  `add_text` with the role's font pushed. Zero heap allocations per `Present` (existing rule).
- The window keeps its flags; its position = `hud::place(block, display_w, display_h, …)`,
  padding 0, and it draws through the window draw list at that origin.

## H4. Desktop OSD (`corepilot-core/src/desktop_osd.rs`)

- Its own formatting, grouping and geometry code is deleted; it fills a block from its inputs (the
  same function the writer of H2 uses) and calls `hud::build` and `hud::place`.
- Fonts: the two bundled TTFs through a DirectWrite in-memory font collection
  (`IDWriteFactory5::CreateInMemoryFontFileLoader` + font set builder), one `IDWriteTextFormat`
  per role with family `hud::FONT_FAMILY`, weight `HudFont::weight()` and size `HudFont::px(scale)`;
  rebuilt only when `scale` changes (existing cache-key rule).
  If the factory does not support version 5: keep "Segoe UI" for that session and log once.
- `HudMeasure` = `IDWriteTextLayout` metrics; replay with Direct2D (`FillRectangle`, `DrawLine`,
  filled path for `Tri`, `DrawTextLayout` at baseline − ascent).
- Window, tick, digest fast path, OLED shift, topmost logic, visibility rules: unchanged. The OLED
  shift offset is added to the result of `place`.

## H5. Settings preview

The preview in `views/proto_osd.rs` (40-protocols.md P1) will draw the same `HudFrame` with GPUI
quads and text; that change belongs to the view's owner and is done after H1–H4 are merged.

## H6. Acceptance

- `cargo check -p corepilot-osd-ipc -p corepilot-core -p corepilot-overlay`, tests of H1 pass, zero
  warnings.
- A game that is injected shows the same strip, at the same place and size, as the desktop OSD
  would for the same settings.
- No text in either renderer is drawn with a system or built-in font.

---

## Corrections after the first implementation (2026-11-20)

- **H3, font size.** ImGui 1.89 sizes a font by its ascender-to-descender height, not by its em. The
  overlay adds each role with `size_pixels = HudFont::px(scale) × (hhea ascender − descender) / unitsPerEm`
  (1.276 for Rajdhani, read from the embedded file), so the em equals `px` exactly as in DirectWrite.
- **H1 / H3 / H4, ascent.** `HudMeasure::ascent` is the cap height (OS/2 `sCapHeight`, 0.643 em for
  Rajdhani) in every renderer. A renderer's own font ascent is used only to turn a `Text` baseline
  into the top edge its API wants (ImGui `add_text`, DirectWrite `DrawTextLayout`).
- **Rate arrows** are `Tri` commands; the Rajdhani subsets hold no arrow glyphs.
- **H4, fallback.** Segoe UI is used only when the DirectWrite factory is older than
  `IDWriteFactory5`; any later failure to build the in-memory collection leaves the plate undrawn
  and is logged once.
- **H3.** `crates/corepilot-overlay/src/format.rs` is deleted.
- Judgement calls of the implementation that now are the rule: an unavailable value keeps its label
  (`FPS`, `1%`, `0.1%`) and its rate triangle and drops only real units; a rate triangle sits 4 px
  before its value, centred on the value's caps; with `rounded = 1` the lead bar and the content
  move 14 px right together and the right end has no hatch; `rounded` applies to the horizontal
  style only; in the vertical style the FPS row has no label-column entry and the column disappears
  when no labelled row is visible; the text shadow offset is `round(1 × scale)`.
