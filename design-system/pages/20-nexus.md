# Control Nexus

Family "data briefing and monitor": dark data bands and tables on the stage, tabular numbers,
one hue per meaning. Global rules: `00-global-shell.md` section G. Inventories: `containers.md`
R5–R7, `nexus_perf.md`, `nexus_procs.md`, `nexus_reports.md`, `nexus_services.md`.

## N. Container (`views/control_nexus.rs`)

```
EfStage(Field).ghost("NEXUS")                                        (replaces R5#1–2)
└ v_flex padding 16 24 16 24
  ├ EfChamberHeader("nexus-header", section label R6#4)
  │    .crumbs(["COREPILOT", "NEXUS", "PERF" | "PROCS" | "DETAIL" | "REPORT" | "SVC"])
  │    .code("NXS-02").subtitle(R6#3 text).counter("01/05" … "05/05").epoch(activation)
  │    .action(R6#5 as EfChip::new("nexus-rec", text, Status).tone(Danger), only while recording)
  └ h_flex gap 12, flex 1, min height 0
    ├ section content: flex 1, min width 0
    │    motion::swap("nexus-section", section index, Forward when the index grows else Back, render child)
    └ EfSideRail("nexus-rail", Right, 5 items (icon R7#2, label R7#3), selected), width 64
```
Section switching, Q/E cycling and report selection: unchanged. **Removed**: R6#1, R6#2 (the crumbs carry them), R7#4, R7#5.

---

## N1. Performance (`views/nexus_perf.rs`)

No primary action on this screen. Body: `h_flex` gap 16.
Subsystem hues: CPU `EfHue::Cpu`, GPU `EfHue::Gpu`, RAM `EfHue::Vram`, DISK `EfHue::Disk`, NET `EfHue::Net`, PWR `EfHue::Power`. A secondary chart series is `EfHue::Temp` when it is a temperature, otherwise `EfHue::Vram`.

**Left stage (R2)**, flex 1, relative.
- Kept as painted today, recolored per G4: diorama canvas and plinth (R2#1–2), module sprites and hit areas (R2#8, R2#10), central hub ring (R2#4, `ring_line`), hover ring (R2#7, `ring_line`), reticle (R2#6: `shape::paint_corner_marks` in `yellow_line`, arriving from 12 px outside over `dur::SELECT`).
- Bus traces (R2#3): every module's trace in `ring_line`; the selected module's trace additionally filled in `yellow_bar`. R2#5 (comet and ripple) becomes that fill animating from the hub to the module over `dur::PAGE` when the selection changes; no ripple, nothing loops.
- Callouts (R2#9, R2#11–15): `EfCallout::new(R2#13 code, R2#14 value).sub(R2#15 text).hue(subsystem hue).anchor(module anchor).at(tag position)`; positions as today. **Removed**: R2#12.
- Bottom-left bar (absolute bottom 0, left 0; `h_flex` gap 8): `EfTabs::new("perf-subsystem", Block, one item per enabled card with its icon and R2#22 label, selected)`; R2#24 as `EfButton::new("perf-cards", …, Secondary).size(Small).icon(Sliders)`. **Removed**: R2#19, R2#21, R2#23.
- Card picker (R2#16–18): `EfMenu::new("perf-card-menu", six items with `.checked(visible)`).label(R2#17 text)` anchored above the cards button; picking an item runs the existing toggle and leaves the menu open; it closes on an outside click or Escape as today.

**Right inspector (R3)**: width 40 % (min 360, max 480), full height, `EfPanel::new()` without a title band; the body is `motion::swap("perf-inspector", subsystem index, SwapDir::Up, …)` in the existing scroll container, `v_flex` gap 12:
1. `EfSectionTitle::new(R3#6 caption).action(h_flex gap 8: "后台记录"/"REC" in EfText::LabelCjk, then EfToggle::new("perf-bg-record", on))` (R3#7; handler unchanged).
2. R3#8 in `EfText::Body`, `ink_body`.
3. Row, items end: `EfNumeral::new(R3#9).unit(R3#10)`; spacer; R3#11 as `EfChip` `Code`.
4. R3#12: `EfProgress::new("perf-gauge", fraction, Segmented(40)).height(10.0)` with the inventoried thresholds.
5. R3#13–16: `EfChartFrame::new("perf-scope", series).y_labels([R3#14 text, "0"]).height(as today)`; series labels are R3#15 and R3#16; hues per the table above; sample counts, ranges and decimation unchanged.
6. R3#17–19: one row of three `EfStat` with equal flex, `.glide(id)`.
7. Breakdown (R4):
   - CPU: a row (gap 6) of `EfTagPair` for physical cores, logical threads and SMT state (R4 cpu#1). Per cluster: `EfSectionTitle::new(R4#3).tag(R4#4)`, then a 4-column grid (gap 4) of cells; each cell is a box filled `band`, padding 6: top row R4#8 in `EfText::Chip`, `on_dark_secondary` and R4#9 in `EfText::Counter`, `on_dark`, right-aligned; under it `EfSparkline::new(id, history, cluster hue).size(cell width, 20.0)` (R4#10). Cluster hue: `VCache` for the V-Cache cluster, else `Cpu`. **Removed**: R4 cpu#5 (per-thread bars duplicate the values shown in the grid).
   - GPU: a 2-column grid (gap 4) of the same cell: R4 gpu#3 name in `EfText::LabelCjk`, `on_dark_secondary`; R4 gpu#4 value in `EfText::Counter`; `EfSparkline` in `EfHue::Gpu`. Then R4 gpu#6 and #7 as `EfKeyValue` rows.
   - RAM: `EfKeyValue::new(R4 ram#1 label, R4 ram#2 text)`, then `EfProgress::new("perf-ram", fraction, Bar)`.
   - DISK / NET / PWR: `h_flex` gap 8: left label and value (R4#1) in `EfText::Caption`, `ink_body`; `EfProgress::new(id, left share, Bar)` flex 1; right label and value (R4#2), right-aligned.
**Removed**: R3#1, #2, #3, #5.

---

## N2. Processes and details (`views/nexus_procs.rs`)

No primary action. Destructive actions are `Danger`. Body: `v_flex` gap 8.

**Toolbar** (`h_flex` gap 8, items centered; R1#3–8): `EfInput::new(…).leading(Crosshair).width(320.0)` (R1#3–4); quick filter (R1#5) as `EfTabs::new("procs-filter", Capsule, 4 items, selected)`; R1#6 as `EfChip` `Status` with the tone of the feedback kind, entering with a 2-blink `flicker`; spacer; R1#7 as `EfButton::new("procs-cols", …, Secondary).size(Small).icon(Sliders)`; R1#8 as `EfChip` `Code`.

**Column chooser** (R1#9–21), opens with `motion::expand`: `h_flex`, wraps, gap 6: R1#9 in `EfText::LabelCjk`, `ink_secondary`; each column toggle as `EfChip::new(id, label, Filter).selected(visible)`.

**Table**: `EfTableHead` with the columns of R2#1–14 (labels, widths, alignment, sort) exactly as inventoried, except the actions column which becomes 136 px. Same `v_virtual_list`, slot height 36.
- Row (R3): `EfTableRow::new(id).selected(is selected)`; left click selects, right click opens the context menu, double click as today.
- Name cell: group rows start with a 6×10 `shape::play_path` (collapsed) or 10×6 `shape::caret_path` (expanded) in `ink_secondary`; child rows are indented 16 px; then the 16 px process icon (R4#2–4, no frame); the name in `EfText::Body`, `ink`; the instance count as `EfChip` `Code`; the affinity badge as `EfChip` `Code`. **Removed**: R4#1.
- Cells (R5): values in `EfText::Body`, tabular, right-aligned, `ink_body`; `—` when absent. CPU (R5#3) and GPU (R5#6) cells add a 2 px bar under the value across `fraction` of the cell width, in `EfHue::Cpu` / `EfHue::Gpu`, gliding with `motion::glide`; their value text takes `notice` / `danger` at the inventoried `load_color` thresholds, otherwise `ink_body`.
- Actions (R6#1–4): four `EfIconButton` `Dark`, 4 gap, with the existing icons and handlers.
- Empty state (R1#23): `EfEmpty::new(text)`.

**Inspector** (R7), docked under the table when a process is selected; enters with `motion::enter` from `(0.0, 14.0)`; its body is `motion::swap("procs-inspector", pid, SwapDir::Up, …)`. `EfPanel::new().title(R7#3 exe name).code(R7#5 text)`; body `v_flex` gap 10:
1. Row (gap 8, items centered): process icon 16 px (R7#2); R7#4 in `EfText::Body`, `ink_body`; R7#6 as `EfChip` `Status` tone `Notice`; R7#7 in `EfText::Caption`, `ink_secondary`, truncated, flex 1; R7#8 as `EfButton` `Text` `Small`.
2. Row (gap 24): a box 244×56 filled `band`, padding 6: R7#9 in `EfText::Label`, `on_dark_secondary` and R7#10 in `EfText::Counter`, `on_dark` on one line, `EfSparkline::new("procs-trace", history, EfHue::Cpu).size(232.0, 28.0)` below (R7#11); then a 4×2 grid (column gap 24, row gap 8) of `EfStat` for R7#12–19.
3. Row (gap 8, wraps, items centered): R7#20 in `EfText::LabelCjk`; R7#21, R7#22 as `EfButton` `Secondary` `Small`; `EfCells::new("procs-affinity", zeros, EfHue::Cpu).columns(logical cpu count).cell(26.0, 22.0).labels(cpu ids).selected(mask bits).on_click(existing bit toggle)` (R7#26); R7#23 as `EfButton` `Secondary` `Small`.
4. Row (gap 6, wraps): R7#24 in `EfText::LabelCjk`; R7#25 as `EfChip` `Filter` with `.selected(member)`.
5. Row (gap 6, wraps): R7#29 in `EfText::LabelCjk`; R7#30–34 as `EfButton` `Secondary` `Small`; spacer; R7#35–39 as `EfButton` `Secondary` `Small`; R7#27 as `EfButton` `Secondary` `Small`; R7#28 as `EfButton` `Danger` `Small`.
**Removed**: R7#1.

Overlays: R8 → `EfMenu` at the pointer with `.label(R8#2 text)`, items R8#3–8, `EfMenuItem::separator()`, R8#10, R8#11 with `.danger(true)`. O2 → `EfConfirmBar` with `.danger(true)`.
**Removed**: R1#1 (stage ghost), R1#2, and the helpers `paint_luminous_sweep_quads`, `mini_click_shockwave`, `rotating_chevron_canvas`, `floating_row_plate`, `affinity_pill`, `metric_bar_cell`, `status_notch_color`.

---

## N3. Game reports (`views/nexus_reports.rs`)

No primary action. Body: `h_flex` gap 12.

**Left rail**: width 300, `EfPanel::new().title(R1#3).code(R1#4)`; body `v_flex` gap 8:
- Toolbar (`h_flex` gap 6): R1#5 as `EfButton` `Secondary` `Small` (`.busy` while refreshing); R1#6 as `EfButton` `Danger` `Small`.
- R1#7: `EfSegmented` (2 options).
- Sessions (R1#11, R2), same virtual list with item height 56: `EfTableRow::new(id).height(56.0).selected(is selected)`; two lines: line 1 = exe icon 16 px (R2#4), R2#5 title in `EfText::Body`, `ink`, truncated, flex 1, R2#7 in `EfText::Counter`, `ink`; line 2 = R2#6 in `EfText::RowSub`, `ink_secondary`, flex 1, R2#8 in `EfText::Counter`, `ink_secondary`. At the far right, vertically centered: `EfIconButton::new(id, Trash, Dark)` with the R2#11 handler. R2#9 and R2#10 move to the workspace header (below). **Removed**: R2#2, R2#3.
- Groups (R1#14, R4), item height 56: same row; line 1 = icon, R4#5 title, R4#8 in `EfText::Counter`; line 2 = R4#7 in `EfText::RowSub`, R4#6 in `EfText::Counter`, `ink_secondary`; trailing `EfIconButton` `Dark` `Trash` with the R4#9 handler. **Removed**: R4#2, R4#3.
- Empty states: R1#9–10 → `EfEmpty::new(R1#9 title).desc(R1#10 text)`; R1#13 → `EfEmpty::new(text)`.
**Removed**: R1#1, R1#2, R1#8.

**Right column**: flex 1, `v_flex` gap 10.
1. Live HUD (R5): `h_flex`, height 56, fill `band`, padding-x 14, gap 20, items centered: a 6 px dot (`ok` while a game is in the foreground, else `tick`) (R5#1); R5#2 in `EfText::Tab`, `on_dark`; R5#3 in `EfText::NumeralUnit`, `on_dark` with R5#4 in `EfText::Label`, `on_dark_secondary`; R5#5–7 each as key in `EfText::Label`, `on_dark_secondary` over value in `EfText::Counter`, `on_dark`; `EfSparkline::new("reports-live", fps history, EfHue::Gpu).size(180.0, 32.0)` (R5#8); spacer; R5#9 label in `EfText::LabelCjk`, `on_dark_secondary` then `EfToggle`.
2. Workspace (R6), same scroll container, `v_flex` gap 12, only when a session is selected; its content is `motion::swap("reports-workspace", session key, SwapDir::Up, …)`:
   - `EfPanel::new().title(R6#1 title).code(R6#1 code)`: R6#3 in `EfText::Body`, `ink`; R6#4 in `EfText::Caption`, `ink_body`; R6#5 in `EfText::Caption`, `ink_secondary`; row (gap 12, items centered): R2#9 label in `EfText::LabelCjk` then `EfToggle`; R2#10 label then `EfToggle` (handlers of the selected session); spacer; R6#6 as `EfButton` `Danger` `Small`. Header icon R6#2 sits before R6#3 at 28 px.
   - Energy and CO₂ (R6#7–10): `h_flex` gap 48: `EfNumeral::new(R6#8 value).unit(R6#8 unit).label(R6#7 title)` with its caption in `EfText::Caption`, `ink_secondary` below; the same for R6#9–10. No panels.
   - Stats (R7): three rows (R7#1–6, #7–12, #13–17) of `EfStat` with equal flex, gap 24; unit only when the value is not `—`.
   - Loading / missing (R6#12–13): `EfEmpty::new(R6#13 text)`; while loading also `EfProgress::new("reports-loading", 0.0, Indeterminate)` across the top.
   - Featured chart (R8): `EfPanel::new().title(R8#1 title).code(R8#1 code)`: `EfTabs::new("reports-metric", Capsule, 13 metric labels, selected)` wrapping (R8#2); `h_flex` gap 12: chart box flex 1 × 236, fill `band`, holding the R9 painter; side column width 140, `v_flex` gap 10: `EfStat` for R8#7–9, `EfDivider`, `EfStat` for R8#11–12. R8#4 and R8#5 in `EfText::Label`, `on_dark_secondary` at the box's top-left and bottom-left.
   - R9 painter (kept, recolored): floor `band`; grid `chart_grid`; average dashed line `on_dark_secondary`; primary series 1.5 px in the metric's hue with an area at alpha 0.196; secondary series 1.5 px `EfHue::Vram`; crosshair 1 px `yellow_line`; anchor dot 5 px square `yellow`. Metric hue: FPS and frametime `EfHue::Gpu`; CPU metrics `EfHue::Cpu`; GPU load/clock `EfHue::Gpu`; temperatures `EfHue::Temp`; power `EfHue::Power`; VRAM/RAM `EfHue::Vram`; disk `EfHue::Disk`; network `EfHue::Net`.
   - Histogram (R10): `EfPanel::new().title(R10#1 title).code(R10#1 code)`: a box 96 px tall filled `band`; 24 bars with 2 gap, fill `data`, heights as today; R10#3 labels in `EfText::Label`, `ink_secondary` under the box.
   - Sync readout (R11): `h_flex`, wraps, min height 34, fill `band`, padding 6×12, gap 8: R11#2 in `EfText::Caption`, `on_dark_secondary` when idle; otherwise R11#3–12 each as `EfTagPair::new(key, value)`.
   - Synced grid (R12): six rows of two cells, gap 10; each cell is a box filled `band`, padding 8: title in `EfText::LabelCjk`, `on_dark`; legend in `EfText::Label`, `on_dark_secondary`, right-aligned on the same line; the 100 px mini chart (R9 painter) below.
3. Standby (R1#18), when nothing is selected: `EfEmpty::new(R1#18 title).desc(R1#18 body)`.

Overlay: confirm bar → `EfConfirmBar` with `.danger(true)`.

---

## N4. Startup and services (`views/nexus_services.rs`)

No primary action. Body: `v_flex` gap 8.

**Toolbar** (`h_flex` gap 8, items centered): R1#2 as `EfTabs::new("svc-tab", Wedge, 2 items with the inventoried "name · count" labels, selected)`; R1#3 as `EfTabs::new("svc-filter", Capsule, 3 items, selected)` (services tab only); spacer; `EfInput` width 280 (R1#4); R1#5 as `EfButton` `Secondary` `Small` (`.busy` while loading).
**Feedback** (R1#6–7): `EfHazardBanner::new("svc-feedback", message).tone(by result).on_dismiss(R1#7 handler)`.
**Table**: `EfTableHead` with R2#1–4 (startup) or R2#5–10 (services), widths and sort as inventoried. Same virtual lists, item height 44 (was 54).
- Startup row (R3): `EfTableRow::new(id).height(44.0)`: name cell = R3#5 in `EfText::Body`, `ink` over R3#6 in `EfText::RowSub`, `ink_secondary`, truncated; R3#8 as `EfChip` `Code`; R3#9 as `EfButton` `Secondary` `Small`; R3#10 as `EfToggle` with its labels, `.disabled(true)` while the change is pending.
- Service row (R4): `EfTableRow::new(id).height(44.0)`: name cell = R4#5 over R4#6 (same styles); R4#7 right-aligned; R4#8 in `EfText::Caption`, `ink_secondary`, truncated; R4#9 as `EfChip` `Status` (tone `Ok` running, `Neutral` stopped, `Notice` for pending states); R4#10 in `EfText::Caption`, `ink_body`; R4#11, #12, #13 as `EfButton` `Secondary` `Small` under their existing enable conditions.
- When an operation on a row completes, its status chip (or toggle) plays one 3-blink `flicker` (replaces R3#11 and R4#14).
- Empty / loading (R1#9): `EfEmpty::new(text)`.
Overlay O1: `EfConfirmBar` with `.danger(true)`.
**Removed**: R1#1, R3#1–4, R3#7, R4#1–4, and the helper `floating_service_plate`.
