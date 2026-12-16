# `corepilot_theme::ef` API contract

The exact public API of the Endfield design system v2. Visual rules are in [MASTER.md](MASTER.md).
Implementers reproduce these names, parameters and behaviours exactly. Nothing here is optional and
nothing may be added to the public surface without updating this file first.

Conventions (all modules):
- Colors come only from `Ef::of(cx)`. No color literals, no `hsla()`, no channel math except
  `motion::mix` between two tokens during a transition.
- Text comes only from `ef_text(...)` / `.ef_text(...)`.
- Components are `#[derive(IntoElement)]` builders implementing `RenderOnce`, constructed with
  `Type::new(id, ...)`. `id: impl Into<ElementId>` is mandatory for anything interactive or animated.
- Click handlers: `impl Fn(&ClickEvent, &mut Window, &mut App) + 'static`.
  Value handlers: `impl Fn(T, &mut Window, &mut App) + 'static`.
- Hover and press state lives in `window.use_keyed_state(ElementId::NamedChild(id, "…"), cx, …)`,
  updated from `.on_hover` / `.on_mouse_down` / `.on_mouse_up_out`.
- When `motion::motion_on(cx)` is false every animation helper returns its end state and requests
  no frames.
- Static geometry is painted from a `canvas(...)` whose closure does no allocation beyond the paths
  it must build; nothing schedules a frame while idle.
- Component modules depend on `tokens`, `typo`, `motion`, `shape`, `crate::icons`, `crate::fonts`,
  `crate::i18n`. A component may use a component of another `ef` module only where COMPONENTS.md
  names it (for example `EfDialog` uses `EfIconButton`). Composite components take children as
  `AnyElement`.
- On a dark-in-both-modes surface (`band`, an `EfDataBand`, an `EfPlate`) only self-colored
  components are placed: `EfButton` `Primary`/`Secondary`/`Danger`, `EfIconButton`, `EfToggle`,
  `EfSegmented`, `EfDropdown`, `EfStepper`, `EfSlider`, `EfSwatch`, `EfCheckbox` without a label,
  `EfChip` `Code`/`Resource`, `EfBadge`, `EfTagPair`, `EfProgress`, `EfSparkline`, `EfCells`,
  `EfReadout`. Components that take `ink` colors (`EfButton` `Text`, `EfChip` `Filter`/`Status`,
  `EfTabs`, `EfInput`, `EfStat`, `EfNumeral`, `EfKeyValue`) sit on `canvas` or `surface` only.

Parameter legend for the builder lists below (the skeleton and every implementation use exactly
these types):

| Written as | Rust type |
|---|---|
| `id` | `impl Into<ElementId>` |
| `text`, `label`, `title`, `name`, `key`, `value` (of a text pair), `value_text`, `code`, `on_text`, `off_text`, `index_text` | `impl Into<SharedString>` |
| `el`, `cell` | `impl IntoElement` (stored as `AnyElement`) |
| `px`, `w`, `h`, `x`, `y`, `fraction`, `min`, `max`, `step`, numeric `value` of a slider, `size` of a gauge or ring | `f32` |
| `b`, `bool` | `bool` |
| `n`, `i`, `col`, `selected` (an index), `page`, `pages`, `count` | `usize` |
| `secs` | `u32` |
| `epoch` | `u64` |
| `f` (click) | `impl Fn(&ClickEvent, &mut Window, &mut App) + 'static` |
| `f(usize)`, `f(bool)`, `f(f32)` | `impl Fn(usize / bool / f32, &mut Window, &mut App) + 'static` |
| `options` | `Vec<SharedString>` |
| `items`, `columns`, `series` | `Vec<…>` of the named item struct |
| crumbs, `parts`, y/x labels (`[..]`) | `impl IntoIterator<Item = impl Into<SharedString>>` |
| `points`, `fractions` | `Arc<[f32]>`; `labels`, `values`: `Arc<[SharedString]>`; `selected` of `EfCells`: `Arc<[bool]>` |
| a color | `Hsla`; an icon: `EndfieldIcon`; `t`, `tone`: `EfTone`; `hue`: `EfHue` |

Every builder method takes `self` and returns `Self`. `new` takes the listed arguments in the
listed order. Components that say `(ParentElement)` implement `ParentElement`.
- No `#[allow(dead_code)]`, no `unwrap()` on layout values, NaN-safe geometry (skip painting when a
  bound is non-finite or below 1 px).

Already implemented (do not modify): `ef::tokens` (`Ef`, `EfHue`, `EfTone`), `ef::typo`
(`EfText`, `EfTextExt`, `ef_text`, `spaced`).

---

## `ef::motion`

```rust
pub mod dur {            // milliseconds, MASTER.md 6.1
    pub const SUMMON: u64 = 750;      pub const DISMISS: u64 = 333;
    pub const HOVER: u64 = 267;       pub const HOVER_COLOR: u64 = 167;
    pub const PRESS: u64 = 33;        pub const BLINK: u64 = 17;
    pub const ENTER: u64 = 380;       pub const LEAVE: u64 = 130;
    pub const STAGGER_BASE: u64 = 60; pub const STAGGER_STEP: u64 = 36;
    pub const PAGE: u64 = 300;        pub const TITLE_WIPE: u64 = 450;
    pub const RULE_WIPE: u64 = 420;   pub const RULE_DELAY: u64 = 50;
    pub const MENU_WIPE: u64 = 180;   pub const TAB_ON: u64 = 200;
    pub const KNOB: u64 = 180;        pub const TOGGLE_LABEL: u64 = 140;
    pub const CARET: u64 = 160;       pub const THUMB: u64 = 120;
    pub const BUBBLE: u64 = 140;      pub const LIST_SLIDE: u64 = 180;
    pub const BAND_IN: u64 = 300;     pub const BAND_OUT: u64 = 180;
    pub const DIM: u64 = 220;         pub const TOAST_HOLD: u64 = 1500;
    pub const TOAST_OUT: u64 = 250;   pub const SHEEN: u64 = 700;
    pub const VALUE: u64 = 150;       pub const CHART_WIPE: u64 = 600;
    pub const SELECT: u64 = 200;      pub const SELECT_BAR: u64 = 140;
    pub const BAR_MORPH: u64 = 200;   pub const PARALLAX_FOLLOW: u64 = 120;
}
pub const STAGGER_CAP: usize = 14;
pub const TRAVEL: f32 = 44.0;        // directional swap distance, px
pub const ENTER_RISE: f32 = 14.0;    // default entrance offset, px
pub const HOVER_ICON_SCALE: f32 = 1.107;
pub const BLINK_DIM: f32 = 0.392;    // hover double-blink low alpha

/// E, SNAP, LIST, SHUTTER are `crate::motion::CubicBezier::{STANDARD, SNAP, LIST_SLIDE, SHUTTER}`.
pub const EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.0);

pub fn motion_on(cx: &App) -> bool;   // FxTier is not Eco and reduce-motion is off
pub fn overdrive(cx: &App) -> bool;   // FxTier::Overdrive and motion_on

/// Linear interpolation between two tokens in sRGB, alpha included. t is clamped to 0..=1.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla;

/// `60 + 36 * min(index, 14)` ms.
pub const fn stagger_delay(index: usize) -> u64;

/// Seconds elapsed (0.0 ..= total) of a one-shot clock keyed by `id`. Restarts from 0 whenever
/// `epoch` differs from the stored one. Requests frames only while running. Returns `total` at once
/// when motion is off. First call with a new id starts the clock.
pub fn clock(id: impl Into<ElementId>, epoch: u64, total_ms: u64, window: &mut Window, cx: &mut App) -> f32;

/// 0..=1 progress of `seconds` inside the window [start, end], eased by `curve`.
pub fn seg(seconds: f32, start: f32, end: f32, curve: CubicBezier) -> f32;

/// Stepped power-on opacity: 0 before `start`; from `start` the value steps every 1/60 s through
/// 0, 1, 0, 1 (2 blinks) or 0, 1, 0, 1, 0, 1 (3 blinks) and stays 1 afterwards. No easing.
pub fn flick(seconds: f32, start: f32, blinks: u8) -> f32;

/// One-shot entrance on mount (replays when `id` changes): opacity 0 → 1 reaching 1 at 60 % of the
/// eased time, sliding from `(dx, dy)` px to rest. Duration `dur::ENTER`, curve E, after `delay_ms`.
pub fn enter<E: IntoElement + Styled + 'static>(el: E, id: impl Into<ElementId>, from: (f32, f32), delay_ms: u64, cx: &App) -> AnyElement;

/// `enter` with `delay_ms = base_delay_ms + stagger_delay(index)`.
pub fn enter_staggered<E: IntoElement + Styled + 'static>(el: E, id: impl Into<ElementId>, index: usize, from: (f32, f32), base_delay_ms: u64, cx: &App) -> AnyElement;

/// One-shot stepped flicker on mount: hidden until `delay_ms`, then `flick` with `blinks`.
pub fn flicker<E: IntoElement + Styled + 'static>(el: E, id: impl Into<ElementId>, blinks: u8, delay_ms: u64, cx: &App) -> AnyElement;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WipeFrom { Left, Top, Center }

/// One-shot reveal on mount by growing a rectangular clip from the left edge, the top edge, or the
/// horizontal center, over `duration_ms` with curve E after `delay_ms`. The child is laid out at
/// its natural size at all times (the clip is a paint-time content mask, not a layout change).
pub fn wipe(child: impl IntoElement, id: impl Into<ElementId>, from: WipeFrom, duration_ms: u64, delay_ms: u64, cx: &App) -> AnyElement;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SwapDir { Forward, Back, Up, Down, Vector(f32, f32), None }
// Forward = new content comes from the right (+TRAVEL, 0); Back = from the left;
// Up = from above (0, -TRAVEL); Down = from below; Vector = normalized × TRAVEL; None = (0, ENTER_RISE).

/// Directional content swap. Remembers the last `key` under `id`. When `key` changes it keeps the
/// previous content mounted for `dur::LEAVE`, fading it out while moving −0.6 × the incoming
/// offset (absolutely positioned over the stage), and plays `enter` on the new content from the
/// incoming offset. `render(key, window, cx)` returns the content for a key, or `None` if that key
/// can no longer be rendered (then only the entrance plays). The container fills its parent.
pub fn swap(id: impl Into<ElementId>, key: u64, dir: SwapDir, render: impl Fn(u64, &mut Window, &mut App) -> Option<AnyElement>, window: &mut Window, cx: &mut App) -> AnyElement;

/// Keyed hover flag stored for `id`: returns (state handle, current value).
pub fn hover_state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (Entity<bool>, bool);
/// Keyed pressed flag, same shape.
pub fn press_state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (Entity<bool>, bool);

/// 0..=1 eased amount following a boolean over `duration_ms` with curve E (interruptible).
pub fn toward(id: impl Into<ElementId>, on: bool, duration_ms: u64, window: &mut Window, cx: &mut App) -> f32;

/// Game hover timeline for an icon: returns (scale, alpha). While `hovered` turns on: scale rises
/// 1.0 → HOVER_ICON_SCALE over HOVER_COLOR; alpha is 1 except BLINK_DIM during 133–167 ms and
/// 200–233 ms. When not hovered or settled: (current scale toward 1.0 over HOVER_COLOR, 1.0).
pub fn hover_icon(id: impl Into<ElementId>, hovered: bool, window: &mut Window, cx: &mut App) -> (f32, f32);

/// Value glide for telemetry numerals (`crate::motion::telemetry_spring`, settles within dur::VALUE).
pub fn glide(id: impl Into<ElementId>, target: f32, window: &mut Window, cx: &mut App) -> f32;

/// Animated height for expand/collapse: `full` when open, 0 when closed, over dur::PAGE, curve E.
pub fn expand(id: impl Into<ElementId>, open: bool, full: f32, window: &mut Window, cx: &mut App) -> f32;

/// Overdrive only: one sheen pass per hover. Returns the band center as a fraction of the plate
/// width, sweeping −1.1 → 1.1 over dur::SHEEN (curve E), or `None` when idle / not overdrive.
pub fn sheen(id: impl Into<ElementId>, hovered: bool, window: &mut Window, cx: &mut App) -> Option<f32>;

/// Overdrive only: smoothed pointer position for parallax, as (x, y) in −1..=1 relative to the
/// window center, following the real pointer with dur::PARALLAX_FOLLOW. Returns (0, 0) when not
/// overdrive. `ParallaxTracker` is mounted once by the hub; it produces frames only after a
/// mouse-move event and settles.
pub struct ParallaxTracker;   // RenderOnce, full-size transparent layer: ParallaxTracker::new(id)
pub fn parallax(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (f32, f32);
```

Unit tests required: `stagger_delay` caps at index 14; `flick` yields 0,1,0,1 at 0, 1/60, 2/60, 3/60 s
for 2 blinks and stays 1 after; `seg` clamps; `mix` endpoints are exact.

---

## `ef::shape`

Pure geometry and painters. No elements, no state. Reuse the path builders in `crate::geometry`
where one already does the job.

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cut { pub tl: bool, pub tr: bool, pub br: bool, pub bl: bool }
impl Cut { pub const NONE: Self; pub const TR: Self; pub const TR_BL: Self; }

pub const ROW_CUT: f32 = 11.0;     pub const BUTTON_CUT: f32 = 9.0;
pub const WEDGE: f32 = 12.0;       pub const HATCH_PITCH: f32 = 3.5;

pub fn chamfer_path(bounds: Bounds<Pixels>, cut: f32, corners: Cut) -> Option<Path<Pixels>>;
/// Rectangle whose right edge slants: top-right at (right, top), bottom-right at (right − slant, bottom).
pub fn wedge_path(bounds: Bounds<Pixels>, slant: f32) -> Option<Path<Pixels>>;
/// Right-pointing solid triangle inscribed in `bounds`.
pub fn play_path(bounds: Bounds<Pixels>) -> Option<Path<Pixels>>;
/// Down-pointing solid triangle inscribed in `bounds` (carets, bubble arrows).
pub fn caret_path(bounds: Bounds<Pixels>) -> Option<Path<Pixels>>;
/// Stroked circular arc (degrees, 0° = east, clockwise), `width` px thick.
pub fn arc_path(center: Point<Pixels>, radius: f32, start_deg: f32, end_deg: f32, width: f32) -> Option<Path<Pixels>>;

pub fn paint_chamfer(window: &mut Window, bounds: Bounds<Pixels>, cut: f32, corners: Cut, fill: Hsla);
/// Plate surface: chamfered fill, 1 px top edge `edge_top`, 2 px bottom edge `edge_bottom`
/// (both stop short of the cut).
pub fn paint_plate(window: &mut Window, bounds: Bounds<Pixels>, cut: f32, fill: Hsla, edge_top: Hsla, edge_bottom: Hsla);
pub fn paint_wedge(window: &mut Window, bounds: Bounds<Pixels>, slant: f32, fill: Hsla);
/// 45° hatch, lines running bottom-left to top-right, 1 px thick every `HATCH_PITCH` px, clipped to bounds.
pub fn paint_hatch(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla);
/// 45° two-color hazard stripes, each `stripe` px wide, clipped to bounds.
pub fn paint_hazard(window: &mut Window, bounds: Bounds<Pixels>, a: Hsla, b: Hsla, stripe: f32);
/// 1 px vertical ticks every `pitch` px across bounds.
pub fn paint_tick_ladder(window: &mut Window, bounds: Bounds<Pixels>, pitch: f32, color: Hsla);
/// `count` 1 px ticks spread evenly across bounds, both ends included.
pub fn paint_ticks(window: &mut Window, bounds: Bounds<Pixels>, count: usize, color: Hsla);
pub fn paint_crosshair(window: &mut Window, center: Point<Pixels>, size: f32, color: Hsla);
/// Four L marks of arm `len`, `thick` px, placed `outset` px outside bounds.
pub fn paint_corner_marks(window: &mut Window, bounds: Bounds<Pixels>, len: f32, thick: f32, outset: f32, color: Hsla);
/// Square dots of `dot` px every `pitch` px, aligned to the bounds origin.
pub fn paint_dot_grid(window: &mut Window, bounds: Bounds<Pixels>, pitch: f32, dot: f32, color: Hsla);
/// 1 px lines: minor every `minor` px, major every `major` px.
pub fn paint_blueprint_grid(window: &mut Window, bounds: Bounds<Pixels>, minor: f32, major: f32, minor_color: Hsla, major_color: Hsla);
/// Three equal hard bands left to right: strip_magenta, strip_green, strip_yellow.
pub fn paint_tri_strip(window: &mut Window, bounds: Bounds<Pixels>, ef: &Ef);
/// Square dots of `dot` px every `gap` px along the segment.
pub fn paint_dotted_line(window: &mut Window, from: Point<Pixels>, to: Point<Pixels>, dot: f32, gap: f32, color: Hsla);
/// Axis-aligned polyline through `points` (consecutive points must share x or y), `width` px.
pub fn paint_ortho_line(window: &mut Window, points: &[Point<Pixels>], width: f32, color: Hsla);
/// The first `fraction` (0..=1) of that polyline's length.
pub fn paint_ortho_progress(window: &mut Window, points: &[Point<Pixels>], width: f32, fraction: f32, color: Hsla);
/// Ring with `ticks` radial ticks of `tick_len` px, plus a 1 px circle at `radius`.
pub fn paint_tick_ring(window: &mut Window, center: Point<Pixels>, radius: f32, ticks: usize, tick_len: f32, color: Hsla);
/// Perspective dot floor: `rows` rows of square dots receding toward the top center of bounds;
/// row spacing and dot size shrink linearly from `near_pitch`/3 px at the bottom to 40 % at the top.
pub fn paint_dot_floor(window: &mut Window, bounds: Bounds<Pixels>, rows: usize, near_pitch: f32, color: Hsla);
```

Unit tests required: every `*_path` returns `None` for zero, negative or non-finite bounds.

---

## `ef::surface`

```rust
pub enum StageKind { Field, Studio, Blueprint, Contour }
/// Full-bleed chamber background. `.ghost("NEXUS")` draws the Ghost word top-right, clipped.
pub struct EfStage;  // EfStage::new(kind).ghost(text).child(el)…   (ParentElement)
pub struct EfPanel;  // EfPanel::new().title(text).code(text).flush().child(el)…   (ParentElement)
pub struct EfWell;   // EfWell::new().child(el)…                                   (ParentElement)

pub enum PlateSize { Standard /*50*/, Compact /*44*/, Tall /*56*/ }
/// Row plate. `.cluster(el)` appends a right-aligned control (repeatable, 8 px gaps).
/// `.nav(handler)` makes the whole plate clickable and adds the chevron. `.index(i)` staggers the
/// entrance. `.leading(el)` puts an element before the label. `.tone(EfTone)` recolors the notch.
pub struct EfPlate;  // EfPlate::new(id, label).sub(text).size(PlateSize).cluster(el).nav(f).index(i).leading(el).tone(t).disabled(b).micro(text)
pub struct EfHeroPlate; // EfHeroPlate::new(id, name).value(text).unit(text).tag(text).child(el)
/// Thin divider line (`line_soft`), horizontal by default; `.vertical()`; `.length(px)` fixes its long side.
pub struct EfDivider;   // EfDivider::new().vertical().length(px)
/// Hatched block (empty states, disabled wells): EfHatch::new().dark(bool).child(el)
pub struct EfHatch;
/// 3 px tri-strip, width px: EfTriStrip::new(width)
pub struct EfTriStrip;
/// Micro tag block + 44×7 hatch tail: EfMicroTag::new(text)
pub struct EfMicroTag;
/// Absolute, clipped Ghost word: EfGhost::new(text)
pub struct EfGhost;
```

## `ef::header`

```rust
/// 81 px chamber header (MASTER.md 5.2).
pub struct EfChamberHeader;
// EfChamberHeader::new(id, title)            // ChamberTitle
//   .crumbs(["COREPILOT", "NEXUS", "PROCESSES"])
//   .code("NXS-02").subtitle("PROCESS MATRIX").counter("815")
//   .back(handler)                             // shows the 30×30 back button
//   .action(el)                                // right-aligned slot, repeatable
//   .epoch(u64)                                // replays the entrance when it changes
pub struct EfSectionTitle;  // EfSectionTitle::new(title).tag("VISUAL").index("01").action(el)   // .action is repeatable
pub struct EfBracketTitle;  // EfBracketTitle::new(name)  -> "[ name ]" with brackets in ink_muted
```

## `ef::nav`

```rust
pub enum TabsKind { Wedge, Capsule, Block }
pub struct EfTab { pub label: SharedString, pub icon: Option<EndfieldIcon>, pub badge: Option<SharedString>, pub disabled: bool }
// EfTab::new(label).icon(EndfieldIcon).badge(text).disabled(b)
pub struct EfTabs;   // EfTabs::new(id, kind, items, selected).on_select(f(usize)).keycaps("Q","E")
pub struct EfKeycap; // EfKeycap::new("ESC")
pub struct EfAvatar { pub icon: EndfieldIcon, pub code: SharedString, pub label: SharedString, pub locked: bool }
// EfAvatar::new(icon, code, label).locked(b)
pub struct EfAvatarSwitcher; // EfAvatarSwitcher::new(id, items, selected).on_select(f(usize))
pub struct EfRailItem { pub icon: EndfieldIcon, pub label: SharedString }   // EfRailItem::new(icon, label)
pub enum RailEdge { Left, Right }
pub struct EfSideRail;  // EfSideRail::new(id, edge, items, selected).on_select(f(usize))
pub struct EfBreadcrumb; // EfBreadcrumb::new(parts)
pub struct EfPager;     // EfPager::new(id, page, pages).on_change(f(usize))
```

## `ef::button`

```rust
pub enum ButtonKind { Primary, Secondary, Light, Danger, Text }
pub enum ButtonSize { Small /*26*/, Regular /*32*/, Large /*40*/ }
pub struct EfButton;  // EfButton::new(id, label, kind).size(s).icon(EndfieldIcon).on_click(f).disabled(b).busy(b).full_width()
pub enum IconButtonKind { Dark, On, Light, Back, Close }
pub struct EfIconButton; // EfIconButton::new(id, icon, kind).big().on_click(f).disabled(b).tooltip(text)
pub enum PillKind { Confirm, Cancel, Danger }
pub struct EfPill;    // EfPill::new(id, label, icon, kind).on_click(f)
```
`busy(true)` swaps the label for an indeterminate 2 px bar along the bottom edge and blocks clicks.

## `ef::control`

```rust
pub struct EfToggle;     // EfToggle::new(id, on).labels(on_text, off_text).on_change(f(bool)).disabled(b)
pub struct EfSegmented;  // EfSegmented::new(id, options, selected).yellow().width(px).on_change(f(usize)).disabled(b)
pub struct EfSlider;     // EfSlider::new(id, value, min, max).step(s).ticks(n).readout(text).width(px).on_change(f(f32)).on_commit(f(f32)).disabled(b).on_plate(bool)
pub struct EfCheckbox;   // EfCheckbox::new(id, checked).label(text).on_change(f(bool)).disabled(b)
pub struct EfStepper;    // EfStepper::new(id, value_text).on_dec(f).on_inc(f).disabled(b)
pub struct EfSwatch;     // EfSwatch::new(id, color).selected(b).on_click(f)
pub struct EfReadout;    // EfReadout::new(text)  -> "[ text ]"
```

## `ef::field`

```rust
pub struct EfInput;      // EfInput::new(id, InputState entity).placeholder(text).leading(icon).width(px)
// EfInput draws the placeholder itself: always pass the placeholder text here (one set on the InputState is not shown).
pub struct EfDropdown;   // EfDropdown::new(id, options, selected).width(px).on_change(f(usize)).disabled(b)
pub enum MenuItemKind { Item, Separator, Heading }
pub struct EfMenuItem { pub kind: MenuItemKind, pub label: SharedString, pub icon: Option<EndfieldIcon>, pub shortcut: Option<SharedString>, pub danger: bool, pub disabled: bool, pub checked: bool }
// EfMenuItem::new(label).icon(EndfieldIcon).shortcut(text).danger(b).disabled(b).checked(b)
// EfMenuItem::separator()      a 1 px rule, never picked
// EfMenuItem::heading(label)   a "// LABEL" caption row, never picked
pub struct EfMenu;       // EfMenu::new(id, items).label("ACTION").on_pick(f(usize)).width(px)
```
`on_pick` receives the index into `items` (separators and headings keep their index but are never
reported). `EfMenu` is only the panel: the caller mounts it, positions it and closes it.

## `ef::data`

```rust
pub struct EfStat;       // EfStat::new(label, value).unit(text).tone(EfTone).delta(text).glide(id)
pub struct EfNumeral;    // EfNumeral::new(value_text).unit(text).label(text).underline(bool).tone(EfTone)
pub struct EfTagPair;    // EfTagPair::new(key, value).emphasis(bool)
pub enum ChipKind { Filter, Resource, Status, Gain, Code }
pub struct EfChip;       // EfChip::new(id, label, kind).icon(i).selected(b).tone(t).on_click(f)
pub enum BadgeKind { Count, Dot, New }
pub struct EfBadge;      // EfBadge::new(kind).count(n).label(text).on_click(f)      // label replaces "NEW" for BadgeKind::New
pub enum ProgressKind { Bar, Segmented(usize), Indeterminate }
pub struct EfProgress;   // EfProgress::new(id, fraction, kind).tone(t).warn_at(f).danger_at(f).height(px)
pub struct EfDataBand;   // EfDataBand::new(id, name).hue(EfHue).bar(Hsla).status(EfTone).value(text).secondary(text).trailing(el).spark(el).meter(fraction).selected(b).on_click(f).on_secondary_click(f).index(i)
pub struct EfTableHead;  // EfTableHead::new(columns: Vec<EfColumn>).sorted(col, ascending).on_sort(f(usize))
pub struct EfColumn { pub label: SharedString, pub width: Option<f32>, pub flex: f32, pub right: bool, pub sortable: bool }
// EfColumn::fixed(label, px)  /  EfColumn::flex(label, flex: f32)   then .right().sortable()
pub struct EfTableRow;   // EfTableRow::new(id).height(px).selected(b).on_click(f).on_secondary_click(f).child(cell)…  (ParentElement)
pub struct EfCornerBrackets; // EfCornerBrackets::new(id, active)   absolute overlay for a selected item
pub struct EfCallout;    // EfCallout::new(label, value).hue(EfHue).anchor(x, y).at(x, y)   absolute leader + label
pub struct EfEmpty;      // EfEmpty::new(title).desc(text).action(el)
pub struct EfKeyValue;   // EfKeyValue::new(key, value)   one property row, key ink_secondary, value ink tabular right
```

## `ef::chart`

```rust
pub struct EfSparkline;  // EfSparkline::new(id, points: Arc<[f32]>, hue).range(min, max).size(w, h).area(bool).epoch(u64)
pub struct EfSeries { pub points: Arc<[f32]>, pub hue: EfHue, pub label: SharedString }   // EfSeries::new(points, hue, label)
pub struct EfChartFrame; // EfChartFrame::new(id, series: Vec<EfSeries>).range(min, max).y_labels(["100%","50%","0%"])   /* top to bottom */.x_labels([..]).height(px).epoch(u64).overlay(el)
pub struct EfGauge;      // EfGauge::new(id, fraction).size(px).label(text).value(text).tone(t)
pub struct EfTickRing;   // EfTickRing::new(size).center(el)
pub struct EfCells;      // EfCells::new(id, fractions: Arc<[f32]>, hue).columns(n).cell(w, h).labels(Arc<[SharedString]>).values(Arc<[SharedString]>).selected(Arc<[bool]>).on_click(f(usize))
```
Charts never allocate per frame: paths are rebuilt only when `points`, bounds or `epoch` change
(cache in keyed state), and inputs longer than 2 × the pixel width are decimated with
`crate::geometry::decimate_min_max`.

## `ef::overlay`

```rust
pub struct EfDialog;     // EfDialog::new(id, title).code(text).width(px).on_close(f).body(el).footer(el)
pub struct EfConfirmBar; // EfConfirmBar::new(id, title).desc(text).countdown(secs).danger(bool).on_confirm(f).on_cancel(f).confirm_label(text).cancel_label(text)
pub struct EfToast;      // EfToast::new(id, text).tone(t).epoch(u64)
pub struct EfTooltip;    // EfTooltip::new(text).detail(text).hint(text)
/// Tooltip builder for GPUI's `.tooltip(...)`: a view that renders `EfTooltip::new(text)`.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static;
pub struct EfHazardBanner; // EfHazardBanner::new(id, title).desc(text).tone(t).action(el).on_dismiss(f)   // .action is repeatable; default tone Neutral
pub struct EfScrim;      // EfScrim::new(id).on_click(f).child(el)
```

## `ef::flow`

```rust
pub enum FlowState { Idle, Running, Done, Failed, Skipped }
pub struct EfFlowNode;   // EfFlowNode::new(id, code, label).state(s).detail(text).on_click(f).width(px)
/// Orthogonal link drawn in the parent's coordinate space between absolute points.
pub struct EfFlowLink;   // EfFlowLink::new(id, points: Vec<(f32, f32)>).progress(fraction).active(bool).chevrons(bool)
pub struct EfFlowLane;   // EfFlowLane::new(index_text).title(text).child(el)…   (ParentElement) blueprint grid + ghost number
```

---

## Revision 2 (after the first migration)

Additions only: every existing call keeps compiling and looks the same. Anatomy: COMPONENTS.md, section "Revision 2".

```rust
// ef (mod.rs)
pub use surface::EfWell;                 // was missing from the re-exports
pub use nav::WEDGE_ROW_H;                // 42.0, height of a Wedge tab strip

// ef::motion::swap  (signature unchanged, behaviour fixed)
//  - Every generation keeps ONE element-id namespace for its whole life: the content shown for swap number n
//    is always rendered under the id ("ef-swap", n), both while it enters and later while it leaves.
//  - First mount (no previous key): the content is at rest at once, no entrance.
//  - If `render(new key)` returns None, no entering layer is mounted and no frames are produced for it.
//  - If two keys map to the same entity, the caller returns None for the old key (an entity cannot render twice).

// ef::surface
impl EfPanel { pub fn fill(self) -> Self; }          // the panel takes the remaining height of a flex column
// ef::nav
impl EfKeycap { pub fn id(self, id: impl Into<ElementId>) -> Self;
                pub fn on_click(self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self;
                pub fn dark(self, pinned: bool) -> Self; }                 // use Ef::dark() inside dark-only surfaces
impl EfTabs   { pub fn on_keycap(self, f: impl Fn(SwapDir, &mut Window, &mut App) + 'static) -> Self;   // Back for the first cap, Forward for the second
                pub fn none_selected(self) -> Self; }                      // no tab is drawn as active
// ef::control
impl EfReadout { pub fn on_plate(self, on_plate: bool) -> Self; }          // ink by default, plate_ink on plates
// ef::field
impl EfInput  { pub fn dark(self, pinned: bool) -> Self; }
// ef::data
impl EfStat      { pub fn caption(self, text: impl Into<SharedString>) -> Self; }
impl EfTableHead { pub fn id(self, id: impl Into<ElementId>) -> Self; }    // scopes the per-column hover state
// EfProgress: ProgressKind::Bar now honours warn_at / danger_at exactly like Segmented.
// ef::chart
impl EfSparkline { pub fn fill_width(self) -> Self;                        // 100 % of the container instead of size().0
                   pub fn reference(self, value: f32) -> Self; }           // a level line across the plot
// ef::overlay
impl EfScrim  { pub fn free(self) -> Self; }                               // children are not centred or wrapped
impl EfDialog { pub fn dismiss_on_scrim(self, yes: bool) -> Self; }        // a click on the scrim calls on_close
// EfDialog: the close medallion is drawn only when on_close is set.
// EfMenu: the panel occludes the pointer (a press on an item never reaches a backdrop below).
```

---

## Revision 3 additions

- `EfChip::dark(self, pinned: bool) -> Self` and `EfCallout::dark(self, pinned: bool) -> Self`
  (`ef::data`): when pinned, every colour of the component comes from `Ef::dark()` instead of
  `Ef::of(cx)`. For content that sits on a surface that is dark in both palettes (the hub's lens
  disc and banner card). Default `false`.
- `motion::slide(id, target: f32, duration_ms, window, cx) -> f32`: a number glides to `target`
  with curve E, interruptible; with motion off it returns `target`.
- New pinned tokens: see R3-CONTROLS.md section 2.1.
- `EfKeycap::dark(pinned)` has no effect any more (the key cap is pinned dark); it goes away with
  its call sites in the cleanup pass.

---

## Revision 4 and 4.1 additions

The contract is R4-CAPABILITIES.md (sections 1 to 9, then "Revision 4.1", whose answers hold where
they differ). This is the index of what those add to the public surface.

- `ef::focus` (new module): `FocusMark { Outside, Inside, Gap(f32) }`; `focusable(el, id, enabled,
  on_activate, window, cx)` and `focusable_with(.., mark, ..)` make an element a tab stop with the
  keyboard mark and `Enter` / `Space` activation (a held key does not repeat); `handle(id, window,
  cx) -> FocusHandle` and `focused(id, window, cx) -> bool` for a component that moves or reads
  focus; `trap(id, window, cx) -> FocusHandle` and `active_trap(cx) -> Option<FocusHandle>` keep
  `Tab` inside a modal overlay (4.1 H).
- Every clickable component is a tab stop; which mark each uses is 4.1 B and I. `EfSegmented`
  takes the arrow keys and `Enter` / `Space` (4.1 E); `EfDropdown` / `EfMenu` move focus into the
  open menu and back (4.1 D).
- `ef::overlay`: `EfScrim::presence`, the leaving states of `EfToast`, `EfDialog` and
  `EfConfirmBar` (section 3), and their focus traps (4.1 H).
- App side (`corepilot-ui`, `app_model.rs`): the toast queue and the install flag on
  `CorePilotGlobal` (section 4), `CorePilotGlobal::request_theme(cx, mode)` (4.1 F).
- Keys: `Tab` / `Shift+Tab` are `FocusNext` / `FocusPrev` (4.1 H); `ToggleOrbital` has no key.
- `ef::motion`: `presence(id, show, leave_ms, window, cx) -> Option<f32>` (enters and leaves),
  `leaving(..)` with the same signature (1 at once on open, only the leave moves: the one views
  use for bars, dialogs, menus and banners, 4.1 J), `Lingering<T>` and `collapse(..)` (section 3).
- Components: `.presence(t)` on `EfDialog`, `EfConfirmBar`, `EfScrim`, `EfMenu`, `EfHazardBanner`
  (with `.collapse(bool)`); `EfMenu::inert(bool)`; `EfInput::cleanable(bool)` / `.disabled(bool)`;
  `EfButton::selected(bool)`; `EfSegmented::on_reselect(f)` / `EfDropdown::on_reselect(f)`.
- How the views use all of this, site by site: [R5-ADOPTION.md](R5-ADOPTION.md).
