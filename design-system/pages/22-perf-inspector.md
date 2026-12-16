# Q. The performance page's inspector (Control Nexus, section 01)

Files: `crates/corepilot-theme/src/ef/shape.rs`, `crates/corepilot-theme/src/ef/chart.rs`,
`crates/corepilot-ui/src/shell/root_shell.rs`, `crates/corepilot-ui/src/views/nexus_perf.rs`,
`crates/corepilot-ui/src/views/nexus_perf_stage.rs`. One task, after both tasks of 21-perf-stage.md.

Asked for by the user on 2026-11-20, on the page's right side: "这个部分会不会有点编排 / 扁平"; the
re-composition was shown as `.tmp/shots/perf/perf_mock_v2.png` (whole page) and
`perf_mock_v2_insp.png` (the inspector, enlarged) and accepted ("按这个做"). Those two pictures
are the reference for everything below; where a number here differs from a picture, the number
holds. This page replaces "Right inspector (R3)" of 20-nexus.md N1. Data, formats, thresholds,
ids of glides and flickers, and every handler stay exactly as they are unless a line below says
otherwise.

What it is, top to bottom: the subsystem's **name plate**, a ceramic key that reaches out of the
inspector toward the scene, with a leader to the selected unit; a **dial** that straddles the
inspector's left edge, with the hero reading inside it; beside the dial the hardware's
**identity** and three **data rows**; then, scrolling, the **scope** with its record switch and
a ceramic **peak tag**, and the **breakdown**, where a core under heavy load lifts off as a
ceramic chip.

## Q1. Shared painters (`corepilot-theme`, `ef/shape.rs`; `shell/root_shell.rs`)

- `round_poly`, `poly_path`, `poly_stroke` and `line_quad` (with the private `poly_ok` and
  `trace_poly`) move from `root_shell.rs` to `ef/shape.rs` as `pub fn`, bodies and doc comments
  unchanged; their tests move with them. `root_shell.rs` calls them as `shape::…` and changes in
  nothing else.
- New in `shape.rs`:
  ```rust
  /// Colours of a floating ceramic plate (00-global-shell.md S4 Revision C) on a palette.
  #[derive(Clone, Copy, Debug, PartialEq)]
  pub struct Ceramic {
      pub face_top: Hsla, pub face_bottom: Hsla, pub rim: Hsla, pub back: Hsla,
      pub ink: Hsla, pub ink_secondary: Hsla, pub icon: Hsla,
  }
  impl Ceramic { pub fn of(ef: &Ef) -> Self }
  ```
  | Field | Dark palette (`ef.dark`) | Light palette |
  |---|---|---|
  | `face_top` | `plate` α 0.961 | `control` α 0.961 |
  | `face_bottom` | `plate` α 0.784 | `control` α 0.882 |
  | `rim` | `capsule_hover` (white) α 0.784 | `ink` α 0.784 |
  | `back` | `capsule_hover` α 0.392 | `ink` α 0.196 |
  | `ink` | `plate_ink` | `on_dark` |
  | `ink_secondary` | `plate_ink_secondary` | `on_dark_secondary` |
  | `icon` | `plate_icon` | `on_dark` |

  (The dark column is S4 Revision C's key. On the light page the plate turns dark: the selected
  thing is the one plate of the opposite polarity.)
  ```rust
  /// The backing of a ceramic plate: `points` moved by `offset`, rounded by `radius + 2`, filled
  /// `c.back` with an outline 1.0 wide in `c.back`.
  pub fn paint_ceramic_backing(window: &mut Window, points: &[(f32, f32)], radius: f32, offset: (f32, f32), c: &Ceramic);
  /// The face of a ceramic plate: `points` rounded by `radius`, filled with the gradient
  /// `linear_gradient(180., linear_color_stop(c.face_top, 0.), linear_color_stop(c.face_bottom, 1.))`,
  /// then its outline 1.3 wide in `c.rim`.
  pub fn paint_ceramic_face(window: &mut Window, points: &[(f32, f32)], radius: f32, c: &Ceramic);
  ```
  Both do nothing when `poly_path` gives `None`. The palette's own key is not rewritten on them.
- `ef/chart.rs`: `EfSparkline` gains `pub fn color(mut self, color: Hsla) -> Self` ("Stroke and
  area in this colour instead of the hue's"): a field `color: Option<Hsla>`, and in `render`
  `let stroke = self.color.unwrap_or_else(|| ef.hue(self.hue));`. Nothing else in the file changes.
- Tests: the moved tests keep passing in `shape.rs`; new: `Ceramic::of(Ef::dark())` and
  `Ceramic::of(Ef::light())` equal the table.

## Q2. The column (`views/nexus_perf.rs`)

Constants (new; `PANEL_PAD` becomes 20.0 and is the column's side padding):

| Name | Value | Meaning |
|---|---|---|
| `COL_FOOT` | 14.0 | the column ends this far above the page's bottom (its backing shows under it) |
| `PLATE_CUT` | 30.0 | the cut of the plate's bottom-left corner |
| `PLATE_R` | 6.0 | the plate's corner radius |
| `PLATE_BACK` | (-10.0, 10.0) | offset of the plate's backing: left and down |
| `KEY_YC` | 34.0 | the key's middle, from the column's top |
| `KEY_OUT` | 36.0 | how far the key's left end reaches out of the column |
| `KEY_OVER` | 12.0 | how far it runs past the column's right edge (cut by the page) |
| `KEY_HL`, `KEY_HR` | 46.0, 38.0 | the key's height at its left and right end |
| `KEY_R` | 5.0 | its corner radius |
| `KEY_BACK` | (6.0, 5.0) | offset of its backing |
| `KEY_LIP` | 3.0 | height of the yellow lip under it |
| `KEY_SLOPE` | 12.0 / 42.0 | the screen's one slope (S4 Revision B) |
| `BODY_TOP` | 68.0 | where the content under the key starts |
| `DIAL_CX`, `DIAL_CY` | 62.0, 178.0 | the dial's centre, from the column's top-left |
| `DIAL_R` | 96.0 | radius of its tick ring |
| `DIAL_WELL` | 106.0 | radius of its well |
| `DIAL_TRACK_R`, `DIAL_TRACK_W` | 76.0, 8.0 | its arc |
| `DIAL_INNER_R` | 60.0 | its inner ring |
| `DIAL_START`, `DIAL_SWEEP` | 135.0, 270.0 | degrees (0 = east, clockwise) |
| `SIDE_X` | 186.0 | left edge of what stands beside the dial |
| `HERO_H` | 224.0 | height of the fixed block under the key (dial, identity, rows) |
| `ROW_H`, `ROW_GAP` | 30.0, 4.0 | a data row |
| `CORE_GAP` | 10.0 | gap between core cells (the engine grid keeps `GRID_GAP`) |
| `CORE_CELL_H` | 44.0 | height of a core cell |
| `HOT_AT` | 75.0 | per-core load (%) from which a core lifts off |

The column is `div().absolute().top_0().right_0().bottom(px(COL_FOOT)).w(px(inspector_w)).occlude()`
(it keeps the `.occlude()` of 21-perf-stage.md P4), with these children, in this order (`w`, `h` =
its own size):

1. **The plate**, a canvas (`absolute().inset_0()`), painting with
   `S = [(0, 0), (w, 0), (w, h), (PLATE_CUT, h), (0, h - PLATE_CUT)]`:
   backing = `round_poly(S moved by PLATE_BACK, PLATE_R + 2)` filled `ef.ink.opacity(0.06)`, then its
   outline 1.0 wide in `ef.ring_line`; face = `round_poly(S, PLATE_R)` filled
   `ef.surface.opacity(0.886)`, then its outline 1.0 wide in `ef.ink.opacity(0.392)`.
   This replaces `EfPanel`. The scene shows through it (21-perf-stage.md: the stage runs under the column).
2. **The dial** (Q4): `absolute().left(px(DIAL_CX - DIAL_WELL)).top(px(DIAL_CY - DIAL_WELL)).size(px(DIAL_WELL * 2))`.
   It is outside the swap and outside every clip: its left 44 px stand outside the column.
3. **The body**: `absolute().top(px(BODY_TOP)).left_0().right_0().bottom_0()`, holding
   `motion::swap("perf-inspector", subsystem index, SwapDir::Up, …)` as today, whose content is a
   `v_flex().size_full()` of:
   - the side block (Q5): `flex_none().h(px(HERO_H)).pl(px(SIDE_X)).pr(px(PANEL_PAD)).pt(px(14.))`;
   - the scroll container (as today's: `flex_1().min_h_0().overflow_y_scrollbar()`), its content
     `v_flex().w_full().px(px(PANEL_PAD)).pb(px(PANEL_PAD)).gap(px(12.))` holding Q6 and Q7.
   `content_w` (the breakdown's width) is `inspector_w - PANEL_PAD * 2`.
4. **The key** (Q3), last, so it lies over the plate's top:
   `absolute().left(px(-KEY_OUT)).right(px(-KEY_OVER)).top(px(KEY_YC - KEY_HL / 2)).h(px(KEY_HL))`.

`EfSectionTitle` (the caption with the record switch), the hero row, the segmented gauge
(`"perf-gauge"`) and the row of three `EfStat` are removed: the key, the dial and the data rows
take their places. `GAUGE_CELLS`, `GAUGE_H`, `STAT_GAP` go with them; `GAUGE_DANGER` stays.

## Q3. The key

- Shape, in the key element's own px (`kw` = its width, `yc = KEY_HL / 2`):
  `q = [(KEY_HL * KEY_SLOPE, yc - KEY_HL / 2), (kw, yc - KEY_HR / 2), (kw, yc + KEY_HR / 2), (0, yc + KEY_HL / 2)]`
  (top-left, top-right, bottom-right, bottom-left: the left end is taller, it is nearer, and slanted).
- A canvas (`absolute().inset_0()`) paints, in this order, with `c = Ceramic::of(ef)`:
  `shape::paint_ceramic_backing(window, &q, KEY_R, KEY_BACK, &c)`; the lip, the quad
  `(q[3].0 + KEY_R, q[3].1)`, `q[2]`, `(q[2].0, q[2].1 + KEY_LIP)`,
  `(q[3].0 + KEY_R + KEY_LIP * KEY_SLOPE, q[3].1 + KEY_LIP)` filled `ef.yellow`;
  `shape::paint_ceramic_face(window, &q, KEY_R, &c)`. (Points are moved by the canvas's origin.)
- Content: `h_flex().absolute().inset_0().items_center().gap(px(10.)).pl(px(KEY_OUT + PANEL_PAD)).pr(px(KEY_OVER + PANEL_PAD))`
  holding `motion::swap("perf-key", subsystem index, SwapDir::Up, …)` (full width) of: the
  subsystem's icon (`kind.icon()`, 14 px, `c.icon`); the caption (`readout.caption`) in
  `EfText::Section`, `c.ink`, truncated; a spacer; the unit's code in `EfText::Label`,
  `c.ink_secondary`, not wrapping:

  | Unit | Code |
  |---|---|
  | CPU | `CPU-01 · COMPUTE` |
  | GPU | `GPU-02 · RENDER` |
  | RAM | `MEM-05 · MEMORY` |
  | DISK | `DISK-03 · STORAGE` |
  | NET | `NET-06 · RELAY` |
  | PWR | `PWR-07 · POWER` |

  (the tags printed on the units of the scene). `SubsystemKind::unit_code(self) -> &'static str`.
- The key handles no pointer event and has no id.

**The leader** (`views/nexus_perf_stage.rs`). `StageFeed` gains
`pub key_port: Point<Pixels>` = `(page.w - inspector_w - KEY_OUT - 6, KEY_YC)` (page-local: where
the key's left end points). In the stage's canvas 3, after the holo (21-perf-stage.md P3.5 step
14), with `a` = the focused unit's anchor (`project_uv(rect, modules.anchor)` moved down by its
`shift`):
`shape::paint_ortho_progress(window, &[key_port, point(a.x, key_port.y), a], 1.0, cage_rise[focused], ef.ink.opacity(0.5))`,
and, once `cage_rise[focused]` is 1, a 5 x 5 square filled `ef.yellow` centred on `a`. So the
leader is drawn from the key to the unit while the cage grows.

## Q4. The dial

A `div().relative()` of `2 x DIAL_WELL` square. `fraction` is today's glided gauge value
(`motion::glide(("perf-gauge-glide", kind index), readout.gauge * 100, window, cx) / 100`),
`danger = readout.gauge >= GAUGE_DANGER`.

1. A canvas (`absolute().inset_0()`), centre `o` = its bounds' centre, painting in this order:
   - the well: a quad of the whole bounds with corner radius `DIAL_WELL`, filled
     `ef.well.opacity(0.94)`, border 1 px `ef.ring_line`;
   - 61 ticks, `i` in 0..=60, at `DIAL_START + DIAL_SWEEP * i / 60` degrees: from radius
     `DIAL_R - len` to `DIAL_R`, with `len` 9, width 1.4, `ef.ink.opacity(0.588)` when `i % 5 == 0`,
     else `len` 4, width 1.0, `ef.ink.opacity(0.25)`; each is
     `shape::poly_path(&shape::line_quad(inner, outer, width)?)`;
   - the track: `shape::arc_path(o, DIAL_TRACK_R, DIAL_START, DIAL_START + DIAL_SWEEP, DIAL_TRACK_W)` in `ef.surface_muted`;
   - the value, when `fraction > 0`: the same arc ending at `DIAL_START + DIAL_SWEEP * fraction`,
     in `ef.danger` when `danger`, else `ef.yellow_bar`;
   - the inner ring: `shape::arc_path(o, DIAL_INNER_R, 0, 360, 1.0)` in `ef.line_soft`;
   - the pointer: the triangle `(o.x - 6, o.y + DIAL_R + 6)`, `(o.x + 6, o.y + DIAL_R + 6)`,
     `(o.x, o.y + DIAL_R - 3)` filled `ef.ink`.
2. Texts, a `v_flex().absolute().inset_0().items_center().justify_center().gap(px(2.))`:
   - the caption, `ef.ink_secondary`, in `EfText::LabelCjk` (English UI: `EfText::Label`):
     CPU `总负载` / `TOTAL LOAD`, GPU `核心负载` / `CORE LOAD`, RAM `已用内存` / `IN USE`,
     DISK `活动时间` / `ACTIVE TIME`, NET `实时吞吐` / `THROUGHPUT`, PWR `整机功耗` / `TOTAL POWER`
     (`Readout` gains `dial: &'static str`);
   - the hero, an `h_flex().items_baseline()`: the glided hero text (today's `hero_text`, same id
     and scale) split at its decimal point: the part before it in `EfText::Numeral` at
     `text_size(px(56.))` (44 when that part has four characters or more, so it stays inside
     the arc), `ef.ink`; the point and what follows in `EfText::NumeralUnit`, `ef.ink`;
     then, 3 px on, the unit (when not empty) in `EfText::Counter`, `ef.ink_secondary`. A hero
     that is not a number (`DASH`) is shown whole in the first style.
   When `danger`, this block is wrapped in today's flicker (`"perf-gauge-danger"`, 3, 0).
3. The two ends of the scale, `EfText::Label`, `ef.ink_secondary`, each centred in a box 48 wide
   and 14 high: `"0"` with its centre at `(o.x - 54, o.y + 69)`, and `readout.gauge_max` at
   `(o.x + 54, o.y + 69)`. `Readout` gains `gauge_max: SharedString`: CPU, GPU, DISK `"100"`;
   RAM the total in GB with no decimals; NET `scale_top` with one decimal; PWR `"550"`.

Tests: `fn split_number(text: &str) -> (&str, &str)` (before the point; the point and after; no
point: all of it and `""`): `"62.0"`, `"256"`, `"—"`, `"1.25"`.

## Q5. Beside the dial: identity and data rows

`v_flex().gap(px(8.))`:

1. The model line (`readout.model`) in `EfText::Body`, `ef.ink`, on at most two lines
   (`.line_clamp(2)`).
2. `EfChip::new("perf-ctx", readout.badge, ChipKind::Code)`. The CPU's badge gains the SMT state
   that the breakdown showed: `"{cores}C / {threads}T · SMT{suffix}"` when `topo.smt`, else today's.
3. The three stats as rows, `v_flex().gap(px(ROW_GAP))`; row `i` is
   `h_flex().h(px(ROW_H)).px(px(10.)).gap(px(8.)).items_center().bg(ef.surface_alt)` holding:
   a bar 2 x 12 in the subsystem's hue (`ef.danger` when the stat is `danger`); the label in
   `EfText::LabelCjk`, `ef.ink_secondary`, truncated (`min_w_0`); a spacer; the value in
   `EfText::Section`, `ef.ink` (`ef.danger` when `danger`), glided; and, when today's `show_unit`
   holds, the unit in `EfText::StatUnit`, `ef.ink_secondary`.
   The value glides as the hero does, through one helper used by both:
   `fn glided(id: ElementId, text: &SharedString, window: &mut Window, cx: &mut App) -> SharedString`
   (a finite number glides in its last shown decimal and keeps its decimals; anything else is
   returned as it is), with the id today's `EfStat` glide has
   (`ElementId::NamedChild(("perf-stat", i), unit)`). A `danger` row is wrapped in today's flicker
   (`("perf-stat-danger", i)`, 3, 0).

## Q6. The scope

1. Head, `h_flex().w_full().items_center().gap(px(8.))`: `tf(lang, "示波 · 最近 60 点", "SCOPE · LAST 60")`
   in `EfText::LabelCjk` (English UI: `EfText::Label`), `ef.ink_secondary`; a spacer; then the
   record switch exactly as it stands in the title today (the `后台记录` / `REC` label and
   `EfToggle::new("perf-bg-record", …)` with its handler).
2. `EfChartFrame::new("perf-scope", series)` as today (labels, height, range), plus
   `.overlay(peak tag)` when there is a peak.
   - The peak: of the **first** series, the newest sample that equals its maximum, when the series
     has at least 2 samples and that maximum is above `range.0`. `fn peak_of(points: &[f32]) -> Option<(usize, f32)>`.
     `x = index / (len - 1)`, `y = ((value - range.0) / (range.1 - range.0)).clamp(0, 1)`.
   - The overlay: `div().absolute().left(relative(x)).top(relative(1.0 - y)).size_0()` holding the
     tag, `absolute()`, placed by its corner: `.right(px(10.))` when `x >= 0.5` else `.left(px(10.))`;
     `.bottom(px(8.))` when `y <= 0.7` else `.top(px(8.))` (a peak near the top gets its tag below it).
   - The tag: `h_flex().relative().h(px(20.)).px(px(8.)).items_center()` with a canvas
     (`absolute().inset_0()`) painting, for its bounds as the four corners `r`:
     `paint_ceramic_backing(window, &r, 3.0, (3.0, 3.0), &c)` then `paint_ceramic_face(window, &r, 3.0, &c)`;
     and the text in `EfText::Chip`, `c.ink`, not wrapping:
     `"{PEAK} {value}{unit}"` with `PEAK` = `tf(lang, "峰值", "PEAK")`, the value with no decimals
     for `%` and `W` and one decimal otherwise, and the unit of the series
     (`Readout` gains `peak_unit: &'static str`): CPU, GPU, RAM `"%"`; DISK, NET `" MB/s"`; PWR `" W"`.
   Tests: `peak_of` on an empty slice, one sample, a flat series, a rising one, and two equal
   maxima (the newer wins).

## Q7. The breakdown

GPU, RAM, DISK, NET and PWR: unchanged. CPU (`Breakdown::Cores`):

- The row of three `EfTagPair` is removed (the badge carries it, Q5); `cores`, `threads` and
  `smt` leave `Breakdown::Cores`.
- A cluster's head replaces `EfSectionTitle`: `h_flex().w_full().items_center().gap(px(8.))` of a
  bar 3 x 16 in `ef.hue(group.hue)`; the title in `EfText::Section`, `ef.ink`; the tag in
  `EfText::Label`, `ef.ink_secondary`; a rule `div().flex_1().h(px(1.)).bg(ef.line_soft)`.
  The title no longer carries the kind: `CCD{n}`, `P-CORE {n}`, `E-CORE {n}`; the kind goes first
  in the tag: `3D V-CACHE · L3 96MB · 24%`, `FREQ · L3 32MB · 100%`, and for `pcore` / `ecore` /
  anything else the tag stays as today.
- Cells: 4 columns, `CORE_GAP` between columns and rows, cell width
  `cell_width(content_w, CORE_COLUMNS, CORE_GAP)`, height `CORE_CELL_H`. `GridCell` gains
  `hot: bool` (`cur >= HOT_AT`, cores only; engines `false`). A core cell is
  `div().relative().flex_none().w(px(cell_w)).h(px(CORE_CELL_H))` with:
  1. `t = motion::toward(("perf-core-hot", cpu index), cell.hot, dur::SELECT, window, cx)`.
  2. When `t < 1`: a hairline `div().absolute().top_0().left_0().right_0().h(px(1.)).bg(ef.line_soft).opacity(1.0 - t)`.
  3. When `t > 0`: the chip, a canvas in `div().absolute().inset_0().opacity(t)`, painting for
     the cell's bounds grown by 5 at left and right, 6 at the top and 2 at the bottom, as four
     corners `r`: `paint_ceramic_backing(window, &r, 4.0, (5.0, 5.0), &c)` then
     `paint_ceramic_face(window, &r, 4.0, &c)`.
  4. The content, `v_flex().absolute().inset_0().pt(px(6.)).gap(px(4.))`, moved up by `2 * t` px:
     a row of the name in `EfText::Chip` and the value in `EfText::Counter`, right-aligned; under
     it `EfSparkline::new(cell.id, cell.history, hue).range(0.0, 100.0).size(cell_w, 20.0)`.
     Colours while `t <= 0.5`: name `ef.ink_secondary`, value `ef.ink`, sparkline in the
     cluster's hue; while `t > 0.5`: name `c.ink_secondary`, value `c.ink`, sparkline
     `.color(c.ink)`.
  The engine grid keeps `grid_cell` as it is.

## Q8. Tests, acceptance

- Every existing test that the removed code does not own keeps passing; the new pure functions
  (`split_number`, `peak_of`, `glided` where it can be tested without a window:
  its number formatting through today's `with_decimals_of`) have the tests named above.
- The inspector is part of `NexusPerfView`, a cached view (21-perf-stage.md P4): nothing here may
  schedule frames at rest. `motion::toward`, `glide`, `swap` and `flicker` ask for frames only
  while they move, as today.
- As built (2026-11-20, by the spec's owner; these three hold over the lines above):
  1. Q5: a data row's glide is keyed per subsystem as well,
     `ElementId::NamedChild(("perf-stat", kind index * 3 + i), unit)`. `glided` runs in the view's
     render, outside the swap's id namespace, so with the row's bare index the leaving and the
     entering body would drive one glide toward two targets.
  2. Q6: a peak is marked only when it is above `range.0` **and above 0** (`peak_spot`). A flat
     series at rest gets a padded range below 0 and would otherwise carry a tag reading 0.
     The head and the chart stand 8 apart; the tag's text comes from `peak_text`.
  3. Q7: the lift of a core is keyed by its cell's id,
     `ElementId::NamedChild(("perf-core", cpu index), "hot")`, so `GridCell` needs no second index.
     The context chip of Q5 sits in a row that clips it at the column's minimum width.
- Acceptance, both themes: the key reaches out of the inspector with its yellow lip and its
  leader runs to the selected unit and follows a new selection; the dial stands half outside the
  inspector's left edge, its arc, numeral and scale follow the subsystem; the three rows show
  the stats, a dangerous one in red and flickering; the peak tag sits on the newest maximum of
  the first series and moves with it; a core at or above 75 % lifts off as a ceramic chip and
  settles back under it; the scene is visible through the plate. `cargo check` and the tests
  pass with zero warnings; no `#[allow]`, no dead code.
