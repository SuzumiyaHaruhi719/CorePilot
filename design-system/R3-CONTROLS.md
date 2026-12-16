# Revision 3 · page controls as the game draws them

Law for the look of rows, buttons and controls on every page. It **replaces** the anatomy of the
components listed in section 3 in [COMPONENTS.md](COMPONENTS.md) and the matching lines of
[MASTER.md](MASTER.md) sections 3, 5.1, 5.3 and 5.4. Builder APIs ([API.md](API.md)) do not change:
every view keeps compiling and gets the new look.

## 0. Why

Revision 1 and 2 took the shape of rows, buttons and switches from `[H]`, the EndfieldHUD fan
replica's own redesign (cut-corner ceramic rows, rectangular dark buttons, OFF / ON knob with corner
marks). That is the replica's language, not the game's. The game's pages are calmer and rounder:

- a row is a **dark band**; its control is a **white capsule**;
- a switch is a two-segment capsule `ON | OFF` whose chosen half is white;
- an action is a **capsule with a rim, an inner ring, a hairline rule and a round medallion**;
- a section starts with a short yellow bar and a yellow title;
- hover changes colour only. Nothing lifts, slides or shines.

The cut-corner ceramic plate stays where the game has it: the hub's mechanical keys
(`pages/51-hub-watch.md`) and `EfHeroPlate`.

## 1. Sources

| Tag | Source | Where to verify |
|---|---|---|
| `[S]` | Real screens of the game, sampled pixel by pixel on 2026-11-20 | Settings: `img.gamewith.net/img/fef8d9de4868633d5835f0f1c6c7e2a7.png` (710 px wide; ×2.704 = 1080p). Map marker dialog (Cancel / Create capsules): `img.gamewith.net/img/e501e9ae1bed1f534b8e77bd79dc7af9.png` |
| `[S2]` | The same screens measured at 1080p by the session "终末地风格 Insert Panel UI 重设" | `C:\Users\Thomas\Documents\Projects\dcs-acmi-bridge\target\m1570\share\tokens\tokens.json` (`metrics_1080`), `research\R2-buttons.md` |
| `[K]` | The user's own rulebook | `C:\Users\Thomas\Documents\Projects\AGY-EndfieldUI\endfield-aic\.claude\skills\endfield-ui\references\layout.md` section 3 |
| `[G]`, `[GA]`, `[P]` | as in MASTER.md section 0 | |

Measured `[S]`: band `#292B2D` (over the blurred scene), capsule `#EEECEC` / `#EDEDED`, switch track
`#5B5B5B`, medallion `#444444`, yellow capsule `#F3EF13` (= `#FEEF00` after the capture's scaling),
inner ring on yellow `#989300` (= black α 0.298 over `#FEEF00`), active tab `#FEEE00`.
Sizes `[S2]`, 1080p: row 76 high, gap 7, radius 2; control 400 × 50; switch knob 217 of 400;
action capsule 61 high, rim 2, inner ring 2 wide and 5 inside, rule from x 38, at most 100 and at
least 24 long, tick 4, medallion 38 with 14 to the right end, label ends 16 before the medallion,
label size 26.

CorePilot keeps its own box sizes (rows 50 / 44 / 56, buttons 26 / 32 / 40, controls 26 and 30) so no
page reflows; every inner measure below is the game's measure scaled by `h / 61` for buttons and
rounded to whole pixels.

## 2. Foundation (`tokens.rs`, `typo.rs`, `motion.rs`)

### 2.1 New tokens (identical in OBSIDIAN and ALABASTER: these surfaces are pinned)

| Token | Value | Source | Job |
|---|---|---|---|
| `row` | `#2D2D2D` | `[P]`, the ladder step next to the sampled `#292B2D` `[S]` (the sample carries the blue of the scene behind it; `[K]` demands neutral greys) | fill of a row band |
| `row_line` | `#FFFFFF` α 0.196 | `[S2]` edge 0.21 → the game alpha next to it | 1 px edge of a band, of a menu |
| `row_hover` | `#FFFFFF` α 0.039 | `[G]` lightest overlay step | veil over a hovered band or menu item |
| `row_ink` | `#EEEEEE` | `[S]` labels `#EEEEEC` | label on a band |
| `row_ink_secondary` | `#A6A6A6` | `[GA]` | description on a band |
| `capsule` | `#EEEEEE` | `[S]` `#EEECEC`, `[G]` | white capsule plate, knob, round light button |
| `capsule_hover` | `#FFFFFF` | `[GA]` Highlighted tint 1.0 | the same, hovered |
| `capsule_rim` | `#FFFFFF` α 0.784 | `[S]` brighter 2 px edge | 1 px edge of a white capsule |
| `capsule_ring` | `#A6A6A6` | `[S2]` ring on light | inner ring and rule on a white capsule |
| `capsule_ink` | `#323232` | `[G]` text on light tiles | text and glyphs on a white capsule |
| `capsule_ink_off` | `#AEAEAE` | `[S2]` unselected word | the word on the track beside the knob |
| `ring_on_yellow` | `#000000` α 0.298 | `[S]` olive ring `#989300` | inner ring and rule on a yellow capsule |
| `track` | `#5B5B5B` | `[S]` | capsule track of a switch, of a segmented control, of a slider on a band |
| `medal` | `#444444` | `[S]` | medallion disc; dark round button |
| `pill` | `#444444` | `[G]` MoneyCell plate | dark capsule (secondary action, stepper bar) |
| `pill_hover` | `#5B5B5B` | `[S]` | the same, hovered |
| `pill_ring` | `#FFFFFF` α 0.149 | `[G]` `bg_walletbar_2` | inner ring of a dark capsule |
| `keycap` | `#363636` | `[S]` Q / E caps, `[G]` | key cap plate |
| `keycap_frame` | `#FFFFFF` α 0.298 | `[G]` | 1 px frame of a key cap |
| `press_veil` | `#000000` α 0.349 | `[G]` `m_PressedColor` `#A6A6A6` is a multiply by 0.651 = black over at 0.349 | laid over any plate while it is pressed |

`#5B5B5B` and `#AEAEAE` join the neutral ladder as `[S]`; 0.349 joins the allowed alpha set (extend
the unit test `alphas_come_from_the_game_alpha_set`). Add one test that pins every value of this
table for both palettes. No existing token changes its value or its name.

### 2.2 Type

`EfText::Button` 13, `ButtonSm` 11, `ButtonLg` 17; all three weight **Medium**, **not** uppercased
and **not** tracked (remove them from the spaced set). The game sets `Cancel`, `Create`,
`Reset Settings` in plain Medium `[S]`.

### 2.3 Motion

Add `pub fn slide(id: impl Into<ElementId>, target: f32, duration_ms: u64, window: &mut Window, cx: &mut App) -> f32`
in `motion.rs`: the number glides to `target` over `duration_ms` with curve E, interruptible, exactly
as `toward` does for 0 / 1 (same private transition, same Eco behaviour: with motion off it returns
`target`). It schedules frames only while it is moving. Unit test: the pure part, if any is split
out. Nothing else in motion changes; every duration below is an existing constant.

## 3. Components

Notation as in COMPONENTS.md. "Veil" = an absolutely placed child, inset 0, same corner radius as its
parent, filled with the named token at the given opacity. `p` = pressed (`motion::press_state`),
`t` = `toward(id, hovered, dur::HOVER_COLOR)`. Every plate here is a plain `div` with `bg`, `border`
and `rounded`: **no canvas, no path** in rows, buttons or controls.
Pressed state everywhere: a `press_veil` veil at opacity 1 while `p`, removed at once on release.
Disabled: opacity 0.502, no hover, no press, no handlers (unchanged).

### 3.1 `EfPlate` (`surface.rs`): the row band

- Box: width fills; height 50 / 44 / 56. Fill `row`, 1 px border `row_line`, radius 2. No chamfer,
  no top or bottom light edge, no shadow, no notch.
- Left bar: absolute, x 0, y 0, width 3, full height. Without `.tone` it is `yellow_line` at opacity
  `t` (invisible at rest). With `.tone`: colour `mix(tone colour, yellow_line, t)` at opacity 1
  (`Ok` → `ok`, `Notice` → `notice`, `Danger` → `danger`).
- Hover: a `row_hover` veil at opacity `t`. The band does **not** move; no sheen in any tier.
- Content row (padding-left 18, padding-right 12, unchanged): label `EfText::RowLabel` in `row_ink`;
  `.sub` in `EfText::RowSub`, `row_ink_secondary`; `.micro` tag unchanged; `.leading`, cluster and
  `.index` unchanged; the `.nav` chevron is `row_ink`.
- Press (nav plates only): the `press_veil` veil.

### 3.2 `EfSectionTitle` (`header.rs`)

Row, height 24: a 4 × 18 `yellow_bar` block; 8 gap; title `EfText::Section` in `yellow_bar` when the
palette is dark and in `ink` when it is light (no yellow text on a light surface); the rest
(`.tag`, the `line_soft` rule, `.index`, `.action`) unchanged.

### 3.3 `EfKeycap` (`nav.rs`)

22 × 22 (padding-x 6 for longer text), fill `keycap`, 1 px `keycap_frame`, radius 3, text
`EfText::Chip` in `on_dark`. The same in both palettes; `.dark(pinned)` keeps its signature and has
nothing left to change. Clickable (`.id` + `.on_click`): fill `mix(keycap, track, t)`, `press_veil`
while pressed. Replace the test `keycap_fill_runs_control_to_hover_to_pressed` with one for the new
pair of colours.

### 3.4 `EfButton` (`button.rs`)

Heights 26 / 32 / 40 (`Small` / `Regular` / `Large`), radius = height / 2 for every kind but `Text`.
Label `EfText::ButtonSm` / `Button` / `ButtonLg`, one line, never wrapped. Minimum width 2.4 × height.

Measures by height `h` (26 / 32 / 40):

| Measure | Rule | 26 | 32 | 40 |
|---|---|---|---|---|
| `pad` left padding | 0.38 h | 10 | 12 | 15 |
| `gap` label to medallion | 16 h / 61 | 7 | 8 | 10 |
| `d` medallion diameter | 38 h / 61 | 16 | 20 | 25 |
| `end` medallion to right end | (h − d) / 2 + 1 | 6 | 7 | 9 |
| `glyph` icon size in the medallion | 0.6 d | 10 | 12 | 15 |
| `inset` of the inner ring | 5 h / 61 | 2 | 3 | 3 |
| `rule_x` start of the rule | 38 h / 61 | 16 | 20 | 25 |
| `rule_max` | 100 h / 61 | 43 | 52 | 66 |
| `rule_min` | 24 h / 61 | 10 | 13 | 16 |
| `rule_gap` rule end to label | 14 h / 61 | 6 | 7 | 9 |

**Action capsule** (kinds `Primary` and `Light`), parts from back to front:

1. Shadow `0 2px 4px shadow`.
2. Plate: `Primary` fill `yellow_bar`; `Light` fill `mix(capsule, capsule_hover, t)` with a 1 px
   border `capsule_rim`. `Primary` hover: a `hover_veil` veil at opacity `t`.
3. Inner ring: absolute, inset `inset` on all four sides, radius (h − 2 · inset) / 2, 1 px border,
   no fill; `Light` → `capsule_ring`, `Primary` → `ring_on_yellow`.
4. Medallion: a disc of diameter `d`, fill `medal`, vertically centred, its right edge `end` from
   the capsule's right end. Glyph centred, size `glyph`: the icon given with `.icon(...)`; without
   one `Check` for `Primary` and `ChevronRight` for `Light`. Glyph colour: `Light` → `capsule`,
   `Primary` → `yellow_bar` (the game draws the tick yellow on the yellow capsule `[S]`).
5. Label: `Light` → `capsule_ink`, `Primary` → `on_yellow`. It ends `gap` left of the medallion.
   Sized to its content the capsule is `pad` + label + `gap` + `d` + `end` wide.
6. Rule, only when the capsule is wider than its content (`.full_width()` or a parent that stretches
   it): the label stays right-aligned against the medallion; in the free space on the left a 1 px
   line in the ring colour of part 3, vertically centred, from `rule_x` to `min(rule_x + rule_max,
   label_left − rule_gap)`, with a 1 × 3 px tick of the same colour centred on each of its ends. Not
   drawn when it would be shorter than `rule_min`. Build it as a flex spacer between `pad` and the
   label: the spacer holds the line (`max-width rule_max`, left margin `rule_x − pad`, right margin
   `rule_gap`) and hides itself below `rule_min` (GPUI `min_w` on the line plus `overflow_hidden` on
   the spacer).
7. Pressed: `press_veil` veil. No movement in any state.

**Dark capsule** (kind `Secondary`): fill `mix(pill, pill_hover, t)`; inner ring as part 3 in
`pill_ring`; label `on_dark`, centred; padding-x 11 / 14 / 18. With `.icon(...)`: the icon at size
0.5 h (13 / 16 / 20) in `on_dark` before the label, 6 gap; no medallion, no rule, no shadow. Pressed:
`press_veil` veil. The bar-to-triangle morph is removed.

**Danger capsule** (kind `Danger`): as the dark capsule with fill `mix(danger_deep, danger, t)`, inner
ring `row_line`, label and icon white (`ink` of the dark palette).

**`Text`**: unchanged.

`.busy(true)`: unchanged (label at 0.502, the 2 px indeterminate bar on the bottom edge, inset by
the corner radius on both sides so it stays inside the capsule). `.full_width()`: stretches; the
action capsule then shows its rule (part 6), the dark and danger capsules centre their content.

### 3.5 `EfIconButton` (`button.rs`)

30 × 30 (`.big()` 44 × 44), **a circle in every kind**; icon 15 (big 20; `Back` 14).

| Kind | Rest | Hover | Pressed |
|---|---|---|---|
| `Dark` | fill `medal`, icon `on_dark` (both palettes) | fill `mix(medal, track, t)`; icon uses `motion::hover_icon` (unchanged) | `press_veil` |
| `On` | fill `yellow_bar`, icon `on_yellow` | `hover_veil` veil at `t` | `press_veil` |
| `Light` | fill `capsule`, 1 px `capsule_rim`, shadow `0 2px 4px shadow`, icon `capsule_ink` | fill `mix(capsule, capsule_hover, t)`; icon `hover_icon` | `press_veil` |
| `Back` | unchanged | unchanged | unchanged |
| `Close` | fill `capsule`, icon `Close` in `capsule_ink` | fill `capsule_hover` | `press_veil` |

### 3.6 `EfToggle` (`control.rs`): `ON | OFF`

- Box 88 × 26 (104 × 26 under the existing long-label rule), radius 13. Track fill `track`, no ring.
- The **first** word is the on state, as in the game `[S]`: the left half reads the on label
  (default `ON`), the right half the off label (default `OFF`). `.labels(off, on)` keeps its
  argument order; only the drawing order is on-left.
- Knob: width = `round(0.5425 × W)` (48 of 88, 56 of 104), full height 26, radius 13, fill
  `mix(capsule, capsule_hover, t)`, 1 px `capsule_rim`. x = 0 when on, `W − knob width` when off;
  it slides with the existing `toward(…, dur::KNOB)` on curve SNAP.
- Words: `EfText::ButtonSm`. Each is centred on the knob's two resting positions (centre x =
  `knob width / 2` for the on word, `W − knob width / 2` for the off word). The word under the knob
  is `capsule_ink`, the other `capsule_ink_off`; they cross-fade over `dur::TOGGLE_LABEL`.
- No yellow, no corner marks. Click anywhere toggles. Pressed: `press_veil` veil on the knob.

### 3.7 `EfSegmented` (`control.rs`)

- Row, height 30, radius 15, **no gaps**: one `track` capsule under all cells. Equal-width cells
  (total `.width(px)`, or content-sized with padding-x 14 each).
- Active capsule: one element, cell-sized, radius 15, fill `capsule` with 1 px `capsule_rim`
  (`.yellow()`: fill `yellow_bar`, no rim). Its x = `slide(id, selected as f32, dur::KNOB) × cell
  width`: on a selection change it travels to the new cell. First mount: at rest on the selected
  cell.
- Labels `EfText::Tab`, centred in their cell, above the capsule: selected `capsule_ink`
  (`.yellow()`: `on_yellow`); others `capsule_ink_off`, hovered other `capsule`. The colour follows
  the capsule: a label is "selected" when the capsule's centre is within half a cell of it.
- Pressed cell: `press_veil` veil on the active capsule only when the pressed cell is the active one.

### 3.8 `EfSlider` (`control.rs`)

Unchanged except: track fill `track` when `.on_plate(true)` (`surface_muted` otherwise); thumb
10 × 18, radius 2, fill `capsule`, 1 px `capsule_rim`, no dark ring. Fill, ticks, readout, bubble,
dragging and keyboard unchanged.

### 3.9 `EfStepper` (`control.rs`): the wallet bar

Row, height 30. Bar: a capsule 24 high, vertically centred, spanning the full width, fill `pill`,
with an inner ring (inset 2, 1 px `pill_ring`). Value: `EfText::Readout` in `on_dark`, centred,
minimum 48 wide between the buttons. At each end a 30 px disc (it is taller than the bar, as in the
game): fill `mix(capsule, capsule_hover, t)`, 1 px `capsule_rim`, shadow `0 2px 4px shadow`, icon
`Minus` / `Plus` 12 px in `capsule_ink`; pressed `press_veil`. Between each disc and the value a
1 × 11 px line `keycap_frame`, 5 px from the disc.

### 3.10 `EfReadout` (`control.rs`)

`.on_plate(true)`: value `row_ink`, brackets `row_ink_secondary`. Default unchanged (the value
inherits the parent's colour; brackets `ink_muted`). Update `readout_colors` and its test.

### 3.11 `EfDropdown` and `EfMenu` (`field.rs`)

- Field: height 30, radius 15, `.width(px)` (default 160), fill `mix(capsule, capsule_hover, t)`,
  1 px `capsule_rim`; padding-left 16; value `EfText::Tab` in `capsule_ink`, truncated; a 9 × 5
  `caret_path` in `capsule_ink` whose centre is 17 px from the right end, flipping over `dur::CARET`
  when open. Pressed: `press_veil`.
- Menu: fill `surface` of the dark palette, 1 px `row_line`, radius 8, overflow hidden, shadow
  `0 0 24px shadow`. **No** yellow strip. Label row and `Heading` unchanged. Items: height 30,
  padding-x 12; label `EfText::Tab` in `on_dark`; hover: a `row_hover` veil and a 3 px `yellow_line`
  bar on the left edge, both at the hover amount. Checked item: label `yellow_bar` and a 10 px
  `Check` icon in `yellow_bar` 10 px from the right edge (no left bar unless hovered). Danger,
  disabled, separator (now `row_line`), shortcut, entrance wipe and stagger unchanged.

## 4. What does not change

`EfHeroPlate`, `EfPanel`, `EfWell`, `EfDataBand`, tables, charts, `EfTabs`, `EfInput`, `EfCheckbox`,
`EfSwatch`, `EfPill`, overlays, flow, every `plate*` and `control*` token, every duration.
Views are not edited by this revision. Four views paint `plate_ink` text of their own on an
`EfPlate`; they are corrected in the review wave that follows (`row_ink` / `row_ink_secondary`).

## 5. Acceptance

1. `cargo check` and the `ef::` unit tests pass with zero warnings; no `#[allow]`, no dead code.
2. A still page renders zero frames: every veil and slide above is finite.
3. In the gallery example every revised component matches this file in both palettes; rows are dark
   in both.
4. No yellow text on a light surface; yellow fills only on `Primary`, `IconButtonKind::On`, the
   `.yellow()` segmented capsule, the section bar and progress.

## 6. Follow-ups after the first build (2026-11-20)

Found on the first screenshots and in the implementers' reports. Same rules as above; builder APIs
stay except where a line says otherwise.

### 6.1 `EfSlider` readout on a band (`control.rs`)

With `.on_plate(true)` the slider's `EfReadout` is built with `.on_plate(true)` (value `row_ink`,
brackets `row_ink_secondary`, section 3.10) and the wrapper that set `plate_ink` around it is
removed. Without `.on_plate` nothing changes.

### 6.2 `EfPanel` title band (`surface.rs`)

The title band reads like a section title: the bar is 4 x 16 in `yellow_bar` and the title is
`EfText::Section` in `yellow_bar`, in both palettes (the band is dark in both). Height 32, padding,
code and everything else unchanged.

### 6.3 `EfCells::dark(pinned)`: withdrawn

Not needed. `EfCells` lives in `ef/chart.rs` and reads only tokens that are the same in both
palettes (`band`, `band_selected`, `on_dark`, `yellow_line`, the hues), so it already is pinned; its
unlit cells are `band` (#191919) in both palettes by design.

### 6.4 What Revision 3 left without a caller (`motion.rs`, `tokens.rs`, `geometry.rs`, `lib.rs`)

Remove each of these if, and only if, nothing in the workspace (crates and examples) reads it any
more, together with the tests and doc lines that exist only for it: `motion::sheen`, `dur::SHEEN`,
`dur::BAR_MORPH`, the tokens `sheen`, `plate_notch` and `control_ring_hover`, and
`geometry::parallelogram_path` with its re-export. `dur::PRESS` stays (it is the game's own press
time). Report what you removed and what you had to keep because something still reads it.
