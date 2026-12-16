# `ef` component anatomy (pixel level)

Companion to [MASTER.md](MASTER.md) (law) and [API.md](API.md) (signatures). This file fixes every
dimension, color token, state and transition of every component. Implement exactly this; where a
number is missing, ask rather than guess.

Notation: sizes in logical px; `x,y` from the component's top-left; tokens are fields of `Ef::of(cx)`;
text styles are `EfText::*`; `t(h)` = `motion::toward(id, hovered, dur::HOVER_COLOR)`;
`mix(a, b, t)` = `motion::mix`. Icons are `crate::icons::endfield_icon(icon, size, color)`.
Disabled = whole component at opacity 0.502, no hover, no press, no handlers.
Pointer cursor is `CursorStyle::PointingHand` on every clickable component.

---

## surface

### EfStage
`div` relative, size_full, overflow hidden, children stacked in order above the backdrop.
| Kind | Backdrop (painted once in a canvas, bottom layer) |
|---|---|
| `Field` | fill `canvas`. In the bottom 46 % of the height: `shape::paint_dot_floor(lower_bounds, 12, 64.0, ring_line)`. |
| `Studio` | fill `canvas`. Top 62 %: `shape::paint_blueprint_grid(upper, 48, 192, grid_minor, grid_major)`. Bottom 38 %: fill `stage_floor`, a 1 px `line_soft` horizon on its top edge, then `paint_dot_floor(lower, 10, 72.0, ring_line)`. |
| `Blueprint` | fill `canvas`, then `paint_blueprint_grid(bounds, 24, 96, grid_minor, grid_major)`. |
| `Contour` | fill `canvas`, then `crate::topo::TopographicBackdrop::new(style)` where `style = TopoStyle::map_stage(EndfieldTokens::global(cx))` with `line_color = ring_line`, `index_color = ink_muted`, `highlight_color = yellow_tint`, `highlight_band = None`, `show_grid_ticks = false`, `show_hatched_zone = false`. |
`.ghost(text)`: an `EfGhost` at top −28, right 16.

### EfGhost (module `surface`)
Absolute. `ef_text(EfText::Ghost, uppercase text, ink_ghost)`, single line, no wrap. Never receives pointer events.

### EfPanel
`v_flex`, fill `surface`, no border, no shadow.
- Title band (only when `.title`): height 32, fill `band`, padding-x 12, row centered: a 3×14 `yellow_line` bar, 8 gap, title `EfText::Section` in `on_dark`, flex spacer, code `EfText::Label` in `on_dark_secondary`.
- Body: padding 16 (`.flush()` = 0), children in a `v_flex` with 12 gap.

### EfWell
Fill `well`, padding 12, 2 px bottom border `line_strong`, no other border.

### EfPlate
Width fills the parent. Height 50 / 44 / 56 (`Standard` / `Compact` / `Tall`).
Painted layer (canvas, absolute, inset 0): `shape::paint_plate(bounds, ROW_CUT, mix(plate, plate_hover, t), plate_edge_top, plate_edge_bottom)`; notch quad x 0, width 3, from y `9 − 4t` to `h − 9 + 4t`, color `mix(plate_notch, yellow_line, t)` (with `.tone`: `Ok` → `ok`, `Notice` → `notice`, `Danger` → `danger` as the resting notch color).
Shadow: `0 1.5px 2px shadow` (contact only).
Content row (relative, height 100 %, items centered, padding-left 18, padding-right 12):
1. `.micro(text)`: `EfMicroTag` absolute at x 18, y 4.
2. `.leading(el)` then 8 gap.
3. Label column (`v_flex`, flex 1, min width 0, vertically centered within y 10 … h − 8): label `EfText::RowLabel` in `plate_ink`, truncated with ellipsis; `.sub(text)` 1 px below in `EfText::RowSub`, `plate_ink_secondary`, truncated.
4. Cluster: `h_flex`, 8 gap, never shrinks.
5. `.nav(handler)`: a 6×10 `shape::play_path` in `plate_ink` 10 px after the cluster; the whole plate is the click target.
Hover: the plate shifts +3t px in x (relative `left`), colors as above, and in Overdrive one sheen pass: a band 30 % of the plate width, leaning 15° from vertical, fill `sheen`, centered at `motion::sheen(...)` × width, clipped to the plate bounds.
Press (nav plates only): fill `plate_pressed` while pressed.
`.index(i)`: wrapped in `motion::enter_staggered(…, i, (0.0, 14.0), 0, cx)`.

### EfHeroPlate
Height 88, width fills. `paint_plate` with `ROW_CUT`, fill `plate`. Shadows `0 6px 10px -2px shadow` and `0 1.5px 2px shadow`. Padding-x 18.
Left column: `.tag(text)` as `EfMicroTag` at y 6; name `EfText::ModuleTitle` in `plate_ink`; children (optional) below in a row with 8 gap.
Right column, bottom-aligned, right-aligned: value `EfText::Numeral` in `plate_ink` and unit `EfText::NumeralUnit` in `plate_ink_secondary` on one baseline, 4 gap.

### EfDivider
1 px `line_soft`; full width (or full height with `.vertical()`); `.length(px)` fixes the long side instead of filling.

### EfHatch
Fill `surface_alt`, then `shape::paint_hatch(bounds, hatch_light)` (`.dark(true)`: fill `control`, hatch `hatch_dark`). Children centered.

### EfTriStrip
`width` × 3 px, `shape::paint_tri_strip`.

### EfMicroTag
Row, height 7: a `on_yellow`-free dark block (fill `band`, padding-x 4) containing the text in `EfText::Micro`, color `on_dark`; then a 44×7 block filled with `shape::paint_hatch(bounds, hatch_dark)` over `plate_pressed`.

---

## header

### EfChamberHeader
Height 81, width fills. Rows from the top:
- y 0, h 14: crumbs row. Left: `//` then each crumb separated by `/`, all `EfText::Crumb` in `ink_secondary`, 6 gap; the last crumb in `ink`. Right: code `EfText::Crumb` in `ink_secondary`, 6 gap, then a 34×7 block of `paint_hatch(hatch_light)`.
- y 20, h 30: title row. `.back(handler)`: `EfIconButton` kind `Back` (30×30) at x 0, then 10 gap. Title `EfText::ChamberTitle` in `ink`; 12 gap; subtitle `EfText::TitleSub` in `ink_secondary`, bottom-aligned 4 px above the title's bottom. Actions: right-aligned, 8 gap, vertically centered.
- y 60, h 9: rule row (canvas). 1 px line `rule` at y 4, full width. Lead: 56×3 `yellow` at x 0, y 3. Ladder: `paint_tick_ladder` in a 90×9 box whose right edge is 46 px left of the right end, pitch 9, color `ink_secondary`. Counter: text `EfText::Counter` in `yellow` on a `band` block with 3 px horizontal padding, 12 px tall, flush right, y −2.
- 12 px bottom margin.
Entrance (replays when `.epoch` changes): title group `motion::wipe(…, WipeFrom::Left, dur::TITLE_WIPE, 0)`; rule row `wipe(…, Left, dur::RULE_WIPE, dur::RULE_DELAY)`; crumbs, code and actions `enter_staggered(…, i, (0.0, 0.0), 0)`.

### EfSectionTitle
Row, height 24, items centered: 3×16 `ink` bar; 8 gap; title `EfText::Section` in `ink`; 8 gap; `.tag` in `EfText::Label`, `ink_secondary`; a 1 px `line_soft` rule filling the remaining width (margin-x 12); `.index` in `EfText::Label`, `ink_secondary`; `.action(el)` after it with 8 gap.

### EfBracketTitle
Row, baseline-aligned, 6 gap: `[` in `EfText::ChamberTitle` `ink_muted`, name in `EfText::ChamberTitle` `ink`, `]` in `ink_muted`.

---

## nav

### EfTabs
- `Wedge`: row, height 40, 4 gap, sitting on a 2 px `line_strong` bottom border spanning the full width. Each tab: padding-left 16, padding-right 28, label `EfText::Tab`; optional 15 px icon before the label with 8 gap; optional badge (`EfText::Chip` on a `surface_muted` pill, 6 px padding-x, 16 px tall) after it. Selected: `shape::paint_wedge(bounds, WEDGE, yellow)` behind, label and icon `on_yellow`. Unselected: no fill, `ink_secondary`; hover `ink` plus a 2 px `ink` underline that wipes in from the left over `dur::TAB_ON`. On selection change the yellow wedge wipes in from the left over `dur::TAB_ON`. `.keycaps(a, b)` puts an `EfKeycap` before the first and after the last tab with 8 gap.
- `Capsule`: row, 6 gap. Each tab: pill, height 28, padding-x 14, `EfText::Tab`. Selected: fill `ink`, text `canvas`. Unselected: 1 px `line`, text `ink_secondary`; hover text `ink`, border `line_strong`.
- `Block`: row, 2 gap, height 32. Each tab: padding-x 14, `EfText::Tab`, text `ink_secondary`. Selected: fill `surface_muted`, text `ink`, the label shifts 4 px left and a 5×8 `play_path` in `ink` fades in at the right (`dur::TAB_ON`). Hover: fill `surface_alt`.
Disabled tab: opacity 0.502, not clickable.

### EfKeycap
22×22 (wider for longer text: padding-x 6), fill `surface_alt`, 1 px `line`, text `EfText::Chip` in `ink_secondary`, centered.

### EfAvatarSwitcher
`v_flex`, 10 gap. Each item is a 44 px circle: fill `surface_alt`, icon 20 px in `ink_secondary`; the item's code (`EfText::Chip`, `ink_muted`) is centered 4 px below the circle; hover: fill `surface_muted`, icon `ink`. Selected: fill `plate`, icon `plate_icon`, plus a 2 px `yellow` ring 4 px outside the circle (arc path) and `shape::paint_tick_ring` at radius 30 with 24 ticks of 3 px in `ring_line`; its code turns `ink`. Locked: a 12 px `Lock` icon in `notice` at the circle's bottom-right. Selection change: the ring fades in over `dur::SELECT`.

### EfSideRail
`v_flex`, width 64, fill `surface`, full height, 2 gap. Item 64×64: icon 20 px above label `EfText::Chip`, 6 gap, centered, color `ink_secondary`; hover fill `surface_alt`, color `ink`. Selected: fill `plate`, color `plate_ink`, and a 4 px `yellow` bar on the outer edge (left edge for `RailEdge::Left`, right edge for `Right`) that grows from its center over `dur::SELECT_BAR`.

### EfBreadcrumb
Same crumbs row as the chamber header (without code and tail).

### EfPager
Row, 8 gap: `EfIconButton` `Dark` with `ChevronLeft`; `01 / 12` (`page` is zero-based, shown one-based) where the page is `EfText::Counter` in `ink` and the rest in `ink_secondary`; `EfIconButton` `Dark` with `ChevronRight`. Ends disable at the limits.

---

## button

### EfButton
Height 26 / 32 / 40; padding-x 11 / 16 / 22; label `EfText::ButtonSm` / `Button` / `ButtonLg`. Optional 15 px icon before the label, 8 gap. Minimum width 64. `.full_width()` stretches and centers content.
| Kind | Rest | Hover `t` | Pressed |
|---|---|---|---|
| `Primary` | `paint_chamfer(bounds, BUTTON_CUT, Cut::TR, yellow)`, label/icon `on_yellow`, a 4×4 `on_yellow` quad at right 6, bottom 5 | overlay `hover_veil` at opacity `t`; shifts −1t px in y | fill `yellow_bar`; shifts +1 px in y |
| `Secondary` | fill `control`, square; label/icon `on_dark`; padding-left 22 (20 small); a 4×12 `yellow_line` bar at x 8, vertically centered | fill `mix(control, control_hover, t)`; the bar morphs to a right-pointing triangle (bar points (0,0)(4,0)(4,12)(0,12) → triangle points (2,2.4)(9,6)(9,6)(2,9.6), interpolated by `toward(…, dur::BAR_MORPH)`) | fill `control_pressed` |
| `Light` | `paint_plate(bounds, BUTTON_CUT, plate, plate_edge_top, plate_edge_bottom)`, label/icon `plate_ink` | fill `mix(plate, plate_hover, t)`; shifts −1t px in y | fill `plate_pressed`; shifts +1 px |
| `Danger` | fill `danger_deep`, square, label/icon white (`ink` of the dark palette) | fill `mix(danger_deep, danger, t)` | shifts +1 px |
| `Text` | no fill, label `ink` | a 1 px `ink` underline wipes in from the left over `dur::TAB_ON` | label `ink_secondary` |
`.busy(true)`: label at opacity 0.502, a 2 px `EfProgress::new((id, "busy"), 0.0, Indeterminate).height(2.0)` along the bottom edge (absolute, left 0, right 0, bottom 0), clicks ignored.
Shadows: `Primary` and `Light` get `0 1.5px 2px shadow`.

### EfIconButton
30×30 (`.big()` 44×44); icon 15 (big 20; `Back` 14).
| Kind | Rest | Hover | Pressed |
|---|---|---|---|
| `Dark` | fill `surface_alt`, 1 px `control_ring`, icon `on_dark` (dark mode) / `ink` (light mode) | ring `control_ring_hover`; icon uses `motion::hover_icon` (scale and double blink) | fill `control_pressed` |
| `On` | fill `yellow`, icon `on_yellow`, no ring | overlay `hover_veil` | fill `yellow_bar` |
| `Light` | fill `plate`, 1 px `line`, icon `plate_icon` | fill `plate_hover` | fill `plate_pressed` |
| `Back` | circle, no fill, 2 px ring `ink_body`, icon `ChevronLeft` in `ink` | fill `ink`, icon `canvas` (120 ms) | opacity 0.706 |
| `Close` | circle, fill `ink`, icon `Close` in `canvas` | fill `danger`, icon white | opacity 0.706 |
`.tooltip(text)` attaches `overlay::tooltip(text)` through GPUI's `.tooltip(...)` (the framework's own delay and placement).

### EfPill
Height 38, min width 150, radius 19, padding-left 16, padding-right 5. Row: a 1 px line (at least 22 px wide, flexes) in the label color at opacity 0.4; 8 gap; label `EfText::RowLabel`; 10 gap; a 28 px disc with a 14 px icon.
| Kind | Plate | Label | Disc / icon | Outer ring |
|---|---|---|---|---|
| `Confirm` | `plate` | `plate_ink` | `band` / `on_dark` | 1 px `plate` ring 3 px outside |
| `Cancel` | `chip_fill` | `on_dark` | `on_dark` fill / `band` icon | none |
| `Danger` | `plate` | `plate_ink` | `danger` / white | 1 px `danger` ring 3 px outside |
Hover: plate → `plate_hover` (Cancel: `control_hover`) in 120 ms; line opacity → 0.706; Press: opacity 0.706.

---

## control

### EfToggle
88×26 (104×26 when either label is longer than 3 ASCII characters or contains CJK). Track fill `toggle_track`, 1 px `control_ring` (hover: `control_ring_hover`). Two equal cells with labels `EfText::Chip` centered (defaults `OFF`, `ON`). Knob: (cell width − 2) × 22 at y 2; x 2 when off, cell width when on; slides with `toward(…, dur::KNOB)` using curve SNAP. Knob color `mix(knob_off, yellow, k)` where `k` is the knob progress. Two 5 px L corner marks (1 px, `on_yellow`) at the knob's top-left and top-right corners. The label under the knob is `on_yellow`; the other is `ink_muted`; they cross-fade over `dur::TOGGLE_LABEL`. Click anywhere toggles.

### EfSegmented
Row, height 30, 4 gap, equal-width columns (total `.width(px)` or content-sized with padding-x 12 each). Unselected: fill `control`, 1 px `control_ring`, label `EfText::Tab` in `on_dark`; hover ring `control_ring_hover`, label white. Selected: fill `plate`, no ring, label `plate_ink`, a 3 px `band` bar on its left edge. `.yellow()`: selected = fill `yellow`, label `on_yellow`, no bar. Selection change: the selected fill fades in over `dur::TAB_ON`.

### EfSlider
Height 30, width fills (or `.width(px)` fixed). Track: 4 px tall, vertically centered, fill `plate_track` when `.on_plate(true)` else `surface_muted`. Fill: `yellow_bar` from the left to the thumb. Ticks: `.ticks(n)` 1×4 px marks in `tick`, 6 px below the track (`paint_ticks`). Thumb: 12×18, fill `plate`, 1 px `band` ring, centered on the value; moves with `toward`-style glide of `dur::THUMB` on click-to-set, immediately while dragging. `.readout(text)`: an `EfReadout` 12 px to the right, fixed 64 px wide, right-aligned.
Dragging: pointer down on the track or thumb captures; value = clamped, snapped to `.step`; `on_change` fires on every changed value, `on_commit` on release. While dragging, a bubble above the thumb (8 px gap): fill `yellow`, padding 3×6, text `EfText::Readout` in `on_yellow`, with a 6×4 `caret_path` in `yellow` under it; it fades in over `dur::BUBBLE` and out on release. Keyboard: Left/Right step when focused.

### EfCheckbox
Row, 8 gap: a 16 px square, 1 px `line_strong`, fill `well`; checked: fill `yellow`, no border, a 10 px `Check` icon in `on_yellow` that fades in over `dur::HOVER_COLOR`. Label `EfText::Body` in `ink`. Hover: border `ink`.

### EfStepper
Row, height 30: `−` cell 30 wide, value cell (min 48, `EfText::Readout` in `on_dark`, centered), `+` cell 30 wide; all fill `control`, separated by 1 px `control_ring`; cells hover `control_hover`, press `control_pressed`; `Minus` / `Plus` icons 12 px in `on_dark`.

### EfSwatch
24×24 square filled with the given color, 1 px `band` ring. Selected: a 2 px `band` ring 2 px outside and a 3 px `yellow` ring outside that. Hover: grows 2 px on every side over `dur::HOVER_COLOR`.

### EfReadout
Row, 4 gap: `[` in `ink_muted`, value in `EfText::Readout` (color: `ink` on canvas; pass-through of the parent's text color on plates), `]` in `ink_muted`.

---

## field

### EfInput
Wraps `gpui_kit::component::input::Input` bound to the given `InputState`. Height 32, fill `well`, no border except a 2 px bottom line `line_strong`; padding-x 10; text `EfText::Body` in `ink`; placeholder `ink_muted`; optional 14 px leading icon in `ink_secondary`. Focus: a 2 px underline (`yellow_line` in dark mode, `ink` in light mode) wipes in from the left over `dur::PAGE` on top of the bottom line.

### EfDropdown
Height 30, `.width(px)` (default 160), fill `control`, 1 px `control_ring` (hover `control_ring_hover`), padding-x 10; value `EfText::Tab` in `on_dark`, truncated; an 8×5 `caret_path` in `yellow_line` at the right that flips vertically over `dur::CARET` when open. Opens an `EfMenu` directly below (2 px gap), same width, anchored with `gpui_kit` anchored/deferred popover so it is not clipped; closes on pick, on outside click and on Escape.

### EfMenu
`v_flex`, fill `surface` of the dark palette (`#1F1F22` in both modes), 1 px `control_ring`, with a `yellow` strip 2 px tall and 50 % of the width on the top edge at the left. Optional label row: `// LABEL` in `EfText::Label`, `on_dark_secondary`, padding 8×10. Items: height 30, padding-x 10, row with optional 14 px icon, label `EfText::Tab` in `on_dark`, spacer, shortcut in `EfText::Chip` `on_dark_secondary`. Checked item: 3 px `yellow_line` left bar, label white. Hover: fill `surface_alt` (dark palette). Danger item: label `danger`. Disabled: opacity 0.502. `Separator`: a 1 px `control_ring` line with 4 px margin above and below, full width. `Heading`: `// LABEL` in `EfText::Label`, `on_dark_secondary`, height 24, padding-x 10, not hoverable. Appears with `motion::wipe(…, WipeFrom::Top, dur::MENU_WIPE, 0)`; items `enter_staggered` with `(0.0, 4.0)`.

---

## data

### EfStat
Row: a 3 px `ink` bar (full height of the block), 10 gap, column: label `EfText::Label` in `ink_secondary`; 4 gap; row baseline-aligned: value `EfText::StatValue` in `ink` (tone `Notice`/`Danger`/`Ok` recolors the value and the bar), unit `EfText::StatUnit` in `ink_secondary` 4 px after; `.delta(text)` as an `EfChip` `Gain` 8 px after. `.glide(id)`: when the value text parses as a number it animates with `motion::glide` and is reformatted with the same number of decimals.

### EfNumeral
Column: `.label` `EfText::Label` in `ink_secondary`; 6 gap; row baseline-aligned: value `EfText::Numeral` in `ink` (tone recolors), unit `EfText::NumeralUnit` in `yellow` on dark surfaces / `ink_secondary` in light mode; `.underline(true)`: 8 gap then a 56×3 `yellow` bar.

### EfTagPair
Row, height 22, no gap: key block fill `band`, padding-x 8, text `EfText::Chip` in `on_dark`; value block fill `surface_alt`, padding-x 8, text `EfText::Counter` in `ink`. `.emphasis(true)`: value block fill `yellow`, text `on_yellow`.

### EfChip
Pill, height 20, padding-x 9, `EfText::Chip`.
| Kind | Rest | Selected / notes |
|---|---|---|
| `Filter` | 1 px `line`, text `ink_secondary`; hover text `ink` | fill `ink`, text `canvas` |
| `Resource` | fill `chip_fill`, 12 px icon and tabular text in `on_dark` | |
| `Status` | no fill, a 6 px dot in the tone color then text `ink_body` | |
| `Gain` | fill `nature`, text `on_yellow` | |
| `Code` | fill `band`, text `on_dark` (square corners, not a pill) | |

### EfBadge
`Count`: 16 px square (wider for 2+ digits, padding-x 4), fill `notice`, text `EfText::Chip` in `on_yellow`. `Dot`: 6 px square rotated 45°, fill `notice`. `New`: height 14, padding-x 5, fill `yellow`, text `NEW` (or `.label(text)`) in `EfText::Chip`, `on_yellow`. `.on_click` makes any badge clickable (hover: overlay `hover_veil`).

### EfProgress
- `Bar`: height 6 (`.height`), track `surface_muted`, fill `yellow_bar` to `fraction`; width changes glide over `dur::VALUE`.
- `Segmented(n)`: n cells 8 wide × height 10, 2 gap; lit cells `yellow_bar`; unlit `surface_muted`. With `.warn_at(f)` / `.danger_at(f)`: lit cells at or beyond those fractions are `notice` / `danger`.
- `Indeterminate`: track `surface_muted`; a 30 %-wide `yellow_bar` block travels left to right (its left edge from −30 % to 100 % of the width, linear) in 1200 ms, repeating **only while the component is mounted** (callers mount it only during real work). Loop recipe: keep a loop counter `n: u64` in keyed state; `s = motion::clock((id, "loop"), n, 1200, window, cx)`; position = `s / 1.2`; when `s >= 1.2` increment `n` and call `window.request_animation_frame()` once. With motion off the block is static and centered.
`.tone(Danger)` makes the fill `danger`; `.tone(Notice)` → `notice`.

### EfDataBand
Row, height 40, fill `band` (selected: `band_selected`), 2 px margin-bottom, padding-right 12. From the left: a 4 px bar in `hue` (selected: `yellow`); 10 gap; a 6 px dot in the status tone color (omitted for `Neutral`); 8 gap; name `EfText::Tab` in `on_dark`, flex 1, truncated; `.spark(el)` (fixed 120×24); 12 gap; `.secondary` `EfText::Caption` in `on_dark_secondary`, right-aligned; 12 gap; `.value` `EfText::StatValue` in `on_dark`, right-aligned, min width 72; `.trailing(el)`. Hover: fill `band_selected`. `.index(i)`: `enter_staggered(…, i, (0.0, 8.0))`.

`.bar(color)` overrides the hue bar color. `.meter(fraction)` paints a 2 px `yellow_bar` line along the bottom edge from the left to `fraction` of the width (glides over `dur::VALUE`). `.on_secondary_click` fires on right-click.

### EfTableHead / EfColumn
Row, height 28, fill `band`, padding-x 12. Each column: fixed `width` or `flex`; label `EfText::Label` in `on_dark_secondary`, right-aligned when `right`. Sortable columns are clickable: hover label `on_dark`; the sorted column's label is `yellow` followed by a 6×4 caret (`caret_path`, flipped when ascending).

### EfTableRow
Row, height 36, padding-x 12, 1 px bottom border `line_soft`, no vertical rules; children are the cells, laid out by the caller with the same widths as the head. Hover: fill `surface_alt`. Selected: fill `surface_alt`, a 4 px `yellow` bar on the left edge (grows from center over `dur::SELECT_BAR`), and an `EfCornerBrackets`. Text defaults: `EfText::Body` in `ink_body`; numbers right-aligned.

`.height(px)` overrides the 36 px row height (rows with a second text line use 44).

### EfCornerBrackets
Absolute overlay, inset 0. `shape::paint_corner_marks(bounds, 8, 1.5, o, yellow_line)` where the outset `o` travels 12 → 4 px over `dur::SELECT` when `active` turns true; nothing painted when inactive.

### EfCallout
Absolute. `shape::paint_dotted_line(anchor, at, 2, 4, ring_line)`; a 5 px square in the hue at the anchor; at `at`: a block with a 2 px left bar in the hue, 8 gap, label `EfText::Label` in `ink_secondary` above value `EfText::StatValue` in `ink`.

A neutral banner (`EfTone::Neutral`) uses `ink_secondary` for its strip and icon colors.

### EfEmpty
Centered column inside an `EfHatch`: title `EfText::Section` in `ink`, 6 gap, description `EfText::Caption` in `ink_secondary` (max width 360), 12 gap, action.

### EfKeyValue
Row, height 28, 1 px bottom border `line_soft`: key `EfText::Caption` in `ink_secondary`; spacer; value `EfText::Body` in `ink`, right-aligned, tabular.

---

## chart

All charts paint inside a dark surface (`band`), in both modes.

### EfSparkline
Fixed `size(w, h)` (default 120×24). Fill `band` is NOT painted by the sparkline (its parent band shows through). Area under the curve in the hue at alpha 0.196; stroke 1.5 px in the hue. No axes, no labels. Range defaults to the data min/max (flat data draws a centered line). Fewer than 2 points: a 1 px `chart_grid` baseline. First draw and every `.epoch` change: `motion::wipe(…, WipeFrom::Left, dur::CHART_WIPE, 0)`.

### EfChartFrame
Fill `band`, padding 12/12/20/40 (top/right/bottom/left). Plot area: horizontal grid lines at each y label in `chart_grid`; y labels `EfText::Label` in `on_dark_secondary`, right-aligned in the left gutter; x labels along the bottom, same style. Each series: stroke 1.5 px in its hue; the first series also gets an area fill at alpha 0.196. Legend: top-right, row with 12 gap; each entry is a 10×2 bar in the hue then the label `EfText::Label` `on_dark_secondary`. `.overlay(el)` is placed absolutely over the plot area. Wipe on first draw / epoch change as the sparkline.

### EfGauge
Square `size` (default 120). Track ring: `arc_path` 135° → 405° (270° sweep), 6 px, `surface_muted`. Value arc: same start, sweep 270° × fraction, 6 px, `yellow_bar` (tone recolors). Center: value `EfText::StatValue` in `on_dark`/`ink` and label `EfText::Label` below. Value changes glide over `dur::VALUE`.

### EfTickRing
Square. `paint_tick_ring(center, size/2 − 8, 40, 5, ring_line)`; two arcs at radius `size/2 − 2`: −90° → −30° (5 px) and 120° → 165° (4 px) in `ring_line`. `.center(el)` centered.

### EfCells
Grid of `.columns(n)` cells of `.cell(w, h)` (default 44×28), 4 gap. Each cell: fill `band`; a bar rising from the bottom to `fraction` × height in the hue at alpha 0.5 (and a 2 px line at its top in the hue); label `EfText::Chip` in `on_dark_secondary` at top-left (3, 3); `.values` text in `EfText::Counter`, `on_dark`, at bottom-right (3, 3). Selected: 1.5 px `yellow_line` corner marks (4 px arms, inset 0) and label `on_dark`. Hover: fill `band_selected`. Fraction changes glide over `dur::VALUE`.

---

## overlay

### EfScrim
Absolute, inset 0, fill `scrim`, fades in over `dur::DIM`; click calls `on_click`; children centered.

### EfDialog
Inside an `EfScrim`. Panel: `.width(px)` (default 520), fill `surface`, shadow `0 6px 10px -2px shadow`. Header: height 64, fill `band` with `paint_hatch(chart_grid)` over its right half (a white hatch: the band is dark in both modes); padding-x 20; title `EfText::ModuleTitle` in `on_dark`; `.code` in `EfText::Label` `on_dark_secondary` under the title; `EfIconButton` `Close` at the right. Body: padding 20. Footer: padding 16×20, a 1 px `line_soft` top border, content right-aligned with 8 gap. Entrance: header `wipe(…, Center, dur::BAND_IN)`, then body `enter` from `(0.0, 14.0)` after 80 ms. Escape calls `on_close`.

### EfConfirmBar
Full-width band docked to the bottom of its container: height 72, fill `band`, padding-x 24. `.danger(true)`: an 8 px `paint_hazard(notice, on_yellow, 6)` strip on the left edge. Row: title `EfText::Section` in `on_dark` above description `EfText::Caption` in `on_dark_secondary`; spacer; `.countdown(secs)` in `EfText::NumeralUnit` `yellow`; 16 gap; `EfPill` `Cancel`; 8 gap; `EfPill` `Confirm` (or `Danger`). Entrance: band `wipe(…, Center, dur::BAND_IN)`; text `enter` after 120 ms; pills `enter_staggered` after 160 ms.

### EfToast
Absolute, top 16, right 16; fill `toast`; height 40; padding-x 14; a 4 px tone bar on the left edge (`ok` / `notice` / `danger`, `ink_secondary` for neutral); text `EfText::Body` in `on_dark`. Entrance: `enter` from `(24.0, 0.0)` combined with a 2-blink `flicker`. The caller removes it after `dur::TOAST_HOLD`; exit is handled by the caller's `swap`/unmount.

### EfTooltip
`v_flex`, 2 gap, max width 320. Fill `band`, padding 6×8, text `EfText::Caption` in `on_dark`, a `yellow` strip 2 px tall and 50 % wide on the top edge at the left; fades in over `dur::BUBBLE`. `.detail(text)`: a second line in `EfText::Counter`, `on_dark_secondary`. `.hint(text)`: a last line in `EfText::Label`, `on_dark_secondary`.
`overlay::tooltip(text)` returns the closure GPUI's `.tooltip(...)` expects; it creates a small view (`cx.new`) whose `render` returns `EfTooltip::new(text)`.

### EfHazardBanner
Row, min height 44, fill `surface`, no border: an 8 px `paint_hazard(tone color, on_yellow, 6)` strip on the left edge; 12 gap; a 16 px `Warn` icon in the tone color; 8 gap; title `EfText::Section` in `ink` and description `EfText::Caption` in `ink_secondary`; spacer; `.action(el)`; `.on_dismiss` adds an `EfIconButton` `Dark` with `Close`. Entrance: `wipe(…, Left, dur::BAND_IN)` plus a 3-blink `flicker` on the icon.

---

## flow

### EfFlowNode
`.width(px)` (default 132) × 56. `paint_plate(bounds, BUTTON_CUT, fill, …)`. Row padding-x 10: code block (fill `band`, 22×22, text `EfText::Counter` in `yellow`), 8 gap, column: label `EfText::Tab` and `.detail` `EfText::RowSub`. A 6 px state dot at top-right (8, 8).
| State | Plate fill | Label / detail | Dot |
|---|---|---|---|
| `Idle` | `plate` | `plate_ink` / `plate_ink_secondary` | `tick` |
| `Running` | `yellow` | `on_yellow` / `on_yellow` | `on_yellow`, with a 2-blink flicker when it becomes running |
| `Done` | `plate` | `plate_ink` / `plate_ink_secondary` | `ok` |
| `Failed` | `plate` | `plate_ink` / `danger_deep` | `danger` |
| `Skipped` | `plate` at opacity 0.502 | same | none |
Clickable when `on_click` is set: hover fill `plate_hover` (not in `Running`).

### EfFlowLink
Absolute overlay painted in the parent's bounds. `paint_ortho_line(points, 2, ring_line)`; `.chevrons(true)`: a 5×8 `play_path` in `yellow_arrow` at the midpoint of each segment longer than 48 px, pointing along the segment. `.active(true)`: `paint_ortho_progress(points, 2, progress, yellow_bar)` on top; `progress` is supplied by the caller (bounded by the real operation).

### EfFlowLane
Relative block, fill `canvas`, `paint_blueprint_grid(bounds, 24, 96, grid_minor, grid_major)`, an `EfGhost` with the lane index at top −40, left 8, a title row (`EfSectionTitle`) with 12 padding, then children.

---

## Revision 2

| Component | Change |
|---|---|
| `motion::swap` | Stable id namespace per generation `("ef-swap", n)`: the content of swap number n is rendered under it both while entering and while leaving. First mount at rest (no entrance). No entering layer when the new content is `None`. Timings and offsets unchanged. |
| `EfPanel.fill()` | Root: `flex_1`, `min_h_0`, column. Body: `flex_1`, `min_h_0` (keeps gap 12 and padding 16; with `.flush()` still no padding). |
| `EfKeycap.on_click` | Needs `.id`. Cursor pointer; fill goes `control` → `control_hover` over `HOVER_COLOR` on hover and to `control_pressed` within `PRESS` while down; label colour unchanged. |
| `EfKeycap.dark(true)`, `EfInput.dark(true)` | All colours from `Ef::dark()` instead of `Ef::of(cx)`. |
| `EfTabs.on_keycap` | The two caps drawn by `.keycaps(a, b)` become clickable keycaps with ids `(tabs id, "cap-a")` / `(tabs id, "cap-b")`; the handler gets `SwapDir::Back` / `SwapDir::Forward`. |
| `EfTabs.none_selected()` | No tab gets the active fill, bar or brackets; hover and click as usual. |
| `EfReadout.on_plate` | Text colour `ink`; with `on_plate(true)` `plate_ink`. Brackets `ink_muted` / `plate_ink_secondary`. |
| `EfStat.caption` | One line under the value: `EfText::Label`, `ink_muted`, margin-top 2. |
| `EfTableHead.id` | Column hover state keyed `(id, column index)`; default id `"ef-table-head"`. |
| `EfProgress` `Bar` | Fill colour `yellow_bar`; `notice` when fraction ≥ `warn_at`; `danger` when ≥ `danger_at` (same rule as `Segmented`). |
| `EfSparkline.fill_width` | Width 100 % of the parent (the canvas uses its own bounds); height still from `size`. |
| `EfSparkline.reference(v)` | 1 px horizontal line in `chart_grid` at the y of `v`, drawn under the series. |
| `EfScrim.free()` | The scrim is a full-cover relative container; children are added as given (they position themselves, usually `absolute`) and must `.occlude()` themselves. Dim and click-to-close unchanged. |
| `EfDialog` | Close medallion only with `on_close`. `dismiss_on_scrim(true)`: a scrim click calls `on_close`. |
| `EfMenu` | Panel `.occlude()`. |
| `ef::mod` | Re-exports `EfWell` and `WEDGE_ROW_H` (= 42.0, made `pub` in `nav`). |

---

## Revision 3

Rows, buttons and controls are drawn as the game draws them: see [R3-CONTROLS.md](R3-CONTROLS.md).
That file replaces the anatomy above of `EfPlate`, `EfSectionTitle`, `EfKeycap`, `EfButton`,
`EfIconButton`, `EfToggle`, `EfSegmented`, `EfSlider` (track and thumb), `EfStepper`, `EfReadout`
(`.on_plate`), `EfDropdown` and `EfMenu`. Builder APIs are unchanged.

---

## Revision 4 and 4.1

The contract is [R4-CAPABILITIES.md](R4-CAPABILITIES.md); this is the per-component summary.

| Component | Keyboard | Leaving and other additions |
|---|---|---|
| every clickable component | A tab stop while enabled; `Enter` / `Space` do what a click does (a held key does not repeat). The 2 px `yellow_line` mark shows for keyboard focus only. | |
| mark `Outside` (3 px outside the edge) | every tab stop not listed in the next row (`EfSegmented` is one tab stop: the mark surrounds its track) | |
| mark `Inside` (on the element's own edge) | `EfCells` cells, `EfSideRail` items, `EfTabs` `Block`, `EfMenu` rows, `EfTableRow`, `EfDataBand`, `EfSwatch`, a sortable `EfTableHead` column | |
| `EfButton` | busy: stays a tab stop, ignores `Enter` / `Space` | `.selected(bool)` (`Secondary` only): the active look of an `EfSegmented` cell, fading over `dur::TAB_ON` |
| `EfSegmented` | `Left` / `Up` and `Right` / `Down` pick the previous / next enabled option and hold at the ends; with nothing selected they pick the last / first; `Enter` / `Space` call `on_reselect` | `.on_reselect(f)`: a pick of the selected option |
| `EfSlider` | `Left` / `Right` (also `Down` / `Up`) step; `PageDown` / `PageUp` move a tenth of the range, snapped to `step`; `Home` / `End` go to the ends; each key fires `on_change` and `on_commit` | |
| `EfDropdown` | `Enter` / `Space` / `Down` open; focus moves to the checked row (else the first enabled one); `Up` / `Down` move among enabled rows; `Escape` or a pick closes and returns focus to the field | its menu leaves over `dur::LEAVE`; `.on_reselect(f)` |
| `EfMenu` | rows are tab stops | `.presence(t)`: opacity `t` and a top-down clip; `.inert(bool)`: no hover, pick or tab stop |
| `EfInput` | the clean disc is a tab stop | `.cleanable(bool)`: 16 px `pill` disc with a 9 px `Close` glyph, 8 px from the right end, while the text is not empty; `.disabled(bool)`: own parts at 0.502, not a tab stop |
| `EfDialog` | holds a focus trap: `Tab` stays inside; `Escape` calls `on_close` | `.presence(t)`: panel opacity `t`, offset `(1 - t) x 14` px down; its scrim fades with it |
| `EfConfirmBar` | holds a focus trap | `.presence(t)`: visible height x `t` toward its centre line, content opacity `t` (leave `dur::BAND_OUT`) |
| `EfScrim` | | `.presence(t)`: the dim layer's opacity |
| `EfHazardBanner` | | `.presence(t)`: opacity; `.collapse(true)`: also height x `t` of its measured height |
| `motion` | | `presence(id, show, leave_ms, ..)` rises over `dur::ENTER` and falls over `leave_ms`; `leaving(..)` is 1 at once on open and only falls (for components with their own entrance); `Lingering<T>` keeps the data of something that is closing; `collapse(id, t, child, ..)` |
