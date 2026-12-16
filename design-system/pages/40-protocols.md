# Protocols

Family "plate rows and pipelines": settings are ceramic row plates docked to the left edge;
the one-click optimizer is a real pipeline.
Global rules: `00-global-shell.md` section G. Inventories: `containers.md` R8–R9, `proto_osd.md`,
`proto_optimize.md`, `proto_settings.md`.

Reminder (API.md conventions): on an `EfPlate` only dark, self-colored controls are placed
(`EfButton` `Secondary`/`Danger`, `EfToggle`, `EfSegmented`, `EfDropdown`, `EfStepper`, `EfSwatch`,
`EfChip` `Code`, `EfReadout`). Text buttons, filter chips, tabs and inputs sit on canvas or panels.

## P. Container (`views/protocols_overlay.rs`)

```
EfStage(Field).ghost("PROTOCOL")                                     (replaces R8#1–3)
└ v_flex padding 16 24 16 24
  ├ EfChamberHeader("proto-header", R8#18 section title)
  │    .crumbs(["COREPILOT", "PROTOCOLS", "OSD" | "OPTIMIZE" | "SETTINGS"])
  │    .code("PRT-04").subtitle(R8#19 text).counter(R8#16 text).epoch(activation)
  ├ EfTabs("proto-tabs", Wedge, 3 items { icon R8#13, label R8#14 }, selected).keycaps("Q", "E")   (R8#8, #11, #15)
  └ section body: flex 1, min height 0, margin-top 12
       motion::swap("proto-section", section index, Forward when the index grows else Back, render child)
```
Tab selection and the keycaps call the existing section handlers. **Removed**: R8#4–7, #9, #10, #12, #17, #20, #21 and the helper `proto_keycap`.

---

## P1. Game OSD and taskbar (`views/proto_osd.rs`)

No primary action (every control applies immediately).
Body: the existing scroll container, full width (the 1160 max-width centering is removed), `v_flex` gap 20, padding-bottom 24.

**Row 1** (`h_flex`, gap 16, items start, wraps)
- Left block, width 512, `v_flex` gap 10 (R2, R1#7–14):
  1. `EfSectionTitle::new(R2#2 text).tag("16:9")`; under it R2#3 in `EfText::Caption`, `ink_secondary`.
  2. Viewport (R2#4), 512×288, fill `band`, no border. Scene canvas (R2#5) repainted: fill `band`; `shape::paint_dot_floor(lower 46 % of the box, 8, 48.0, chart_grid)`; a 1 px `chart_grid` line on the top edge of that floor; `shape::paint_corner_marks(box inset 8 px, 10.0, 1.0, 0.0, chart_grid)`. The OSD plate (R2#6–9) is the real overlay preview: its colors, font scale, opacity, shape and the free-drag behaviour come from the OSD settings exactly as today (the only place where non-token colors are allowed). R2#7 in `EfText::Caption`, `on_dark_secondary`.
  3. Hotkey row (`h_flex` gap 8, items centered, wraps): R1#7 in `EfText::LabelCjk`, `ink_secondary`; `EfInput` width 132 (R1#9); R1#10–12 as `EfChip::new(id, text, Filter).selected(osd_hotkey == text)`. Under it R1#8 in `EfText::Caption`, `ink_secondary`.
  4. Status (R1#13–14): `EfHazardBanner::new("osd-status", R1#14 text)` with tone `Ok` for `ShownGame` and `ShownDesktop`, `Notice` for `HiddenNotGame` and `HiddenBlacklist`, default tone for `HiddenMasterOff`. **Removed**: R1#13 (the banner is the status).
- Right block, flex 1, min width 360, `v_flex` gap 6 (R1#1–6): `EfSectionTitle::new(R1#1).tag("LIVE").index("01")`, then four `EfPlate::new(id, title).sub(description).cluster(EfToggle).index(i)` for R1#3, #4, #5, #6.
**Removed**: R1#2 (now the tag), R2#1.

**Row 2** (`h_flex`, gap 16, items start, wraps)
- Style block (R3), flex 1, min width 420, `v_flex` gap 6:
  1. `EfSectionTitle::new(R3#1).tag("LAYOUT").index("02")`.
  2. `EfPlate::new("osd-style", R3#3).cluster(EfSegmented::new("osd-style-seg", 2 options R3#4, selected))`.
  3. `EfPlate::new("osd-pos", R3#5).cluster(EfDropdown::new("osd-pos-dd", the 7 options of R3#6, selected).width(160.0))`.
  4. Free position (R3#8–9, only in the free mode; opens with `motion::expand`): two knob blocks (10-hardware "knob block") side by side, gap 6.
  5. `EfPlate::new("osd-palette", R3#10).cluster(row of six 10 px squares in the active palette's own colors, 3 gap).cluster(EfDropdown::new("osd-pal-dd", the 7 names R3#12–18, selected).width(140.0))` (R3#11–18).
  6. Two knob blocks side by side: font scale (R3#19), background opacity (R3#20).
  7. `EfPlate` + `EfToggle` for R3#21 and for R3#22 (title and description as inventoried).
  **Removed**: R3#2, R3#7.
- Metric block (R4), flex 1, min width 420, `v_flex` gap 10:
  1. `EfSectionTitle::new(R4#1).tag(R4#2 text).index("03").action(R4#4 as EfButton Secondary Small).action(R4#5 as EfButton Text Small)`.
  2. `EfTabs::new("osd-cat", Capsule, the 7 labels of R4#3, selected)`.
  3. Per visible category (R4#7–8), entering with `enter_staggered(…, i, (0.0, 8.0), 0)`: `h_flex`, gap 8, items start: the category title in `EfText::LabelCjk`, `ink_secondary`, fixed width 92; then its metrics as `EfChip::new(id, label, Filter).selected(enabled)`, wrapping with 6 gap. **Removed**: R4#6.

**Section 04, taskbar strip (R5)**, `v_flex` gap 6:
1. `EfSectionTitle::new(R5#1).tag("TASKBAR").index("04")`.
2. `EfPlate::new("tb-master", R5#3).sub(R5#4).cluster(EfButton::new("tb-fold-toggle", label, Secondary).size(Small)).cluster(EfToggle::new("tb-master-toggle", on))`; the fold label is the R5#5 text without its trailing arrow glyph (`收起配置` / `展开配置`, English as inventoried without the glyph).
3. Body (only while expanded; opens with `motion::expand`), `v_flex` gap 6:
   - `EfPlate::new("tb-dock", R5#8).cluster(EfSegmented::new("tb-dock-seg", R5#9 options, selected)).cluster(EfSegmented::new("tb-single-line", [R5#7 off label, R5#7 on label], on as index))`.
   - `EfPlate::new("tb-offset-row", R5#10).size(Compact).cluster(EfStepper::new("tb-offset", value text))`.
   - `EfPlate::new("tb-custom", R5#11).cluster(EfToggle)` (R5#12). While on (`motion::expand`): a 2-column grid (gap 6) of `EfPlate` `Compact`: R5#13 with an `EfToggle`; R5#14, #15, #16, #17 each with an `EfStepper` (existing decrement / increment handlers and value text).
   - `EfSectionTitle::new(R5#18 text).action(R5#19 as EfButton Text Small)`.
   - Order strip (R5#20–23): `h_flex`, wraps, gap 6. Each entry is a 26 px tall block filled `band`, padding-x 8, gap 6, items centered: its 2-digit position in `EfText::Counter`, `on_dark_secondary`; the metric label in `EfText::Tab`, `on_dark`; then three 18×18 targets holding 10 px icons `ChevronLeft` (R5#21), `ChevronRight` (R5#22) and `Close` (R5#23) in `on_dark_secondary`, hover `on_dark` (`danger` for `Close`), opacity 0.502 and no handler at the ends. Each block is wrapped in `motion::enter` from `(12.0, 0.0)` with an id made of the metric key and its position, so a moved block slides into place.
   - Quick add (R5#24): `h_flex`, wraps, gap 6, of `EfChip::new(id, label, Filter)`.
   - `EfPlate::new("tb-colors", R5#25).cluster(EfToggle)` (R5#26). While on (`motion::expand`), `v_flex` gap 10:
     - Slots (R5#27): `h_flex`, wraps, gap 12; each slot is a column, items centered, gap 4: `EfSwatch::new(id, slot color).selected(is the edited slot)`, then its label in `EfText::Label`, `ink_secondary`.
     - Edit row (`h_flex` gap 8, items centered): `EfInput` width 110 (R5#28); R5#29 as `EfButton` `Text` `Small`; `EfDivider::new().vertical().length(20.0)`; the ten presets (R5#30) as `EfSwatch`, gap 6.
     - Thresholds: a 2-column grid (gap 6) of `EfPlate` `Compact` with `EfStepper` for R5#31–34.
**Removed**: R5#2.

**Section 05, targets (R6–R8)**, `v_flex` gap 8:
1. `EfSectionTitle::new(R6#1).tag("TARGETS").index("05")`.
2. Add row (`h_flex`, wraps, gap 6): `EfInput` width 230 (R6#3); R6#4, #5, #6, #7 as `EfButton` `Secondary` `Small`.
3. R6#8: `EfEmpty::new(text)`.
4. List (R6#9, R7), same virtual list, item height 50: `EfPlate::new(id, R7#3 name).size(Compact).tone(Ok for the show list, Danger for the hide list)` with clusters, in this order: R7#4 as `EfChip` `Code` (only when customised); `EfSegmented::new(id, ["强制显示" / "SHOW", "强制隐藏" / "HIDE"], kind)` whose change runs the R7#5 handler when the value differs; `tf("注入", "INJECT")` in `EfText::LabelCjk`, `row_ink_secondary`, followed by `EfToggle` (R7#6); `EfSegmented` with the three options of R7#7; R7#8 as `EfButton` `Secondary` `Small`; R7#9 as `EfIconButton::new(id, Trash, Dark)`. **Removed**: R7#1, R7#2.
5. Override editor (R8), same visibility, opens with `motion::expand`: `EfPanel::new().title(R8#1 text).code("OVERRIDE")`; body `h_flex`, wraps, gap 12, items centered: `EfSegmented::new(id, [R8#3, R8#4], effective orientation)`; `EfSegmented::new(id, ["TL", "TC", "TR", "BL", "BC", "BR"], effective position)` (R8#5); `tf("缩放", "SCALE")` in `EfText::LabelCjk`, `ink_secondary` then `EfStepper::new(id, "{eff_scale}%")` with the R8#7 / R8#8 handlers; `tf("透明", "OPACITY")` then `EfStepper::new(id, "{eff_op}%")` with the R8#10 / R8#11 handlers; spacer; R8#2 as `EfButton` `Text` `Small`. **Removed**: R6#11 wrapper border.

**Section 06, safety and library (R9–R10)**, `v_flex` gap 8:
1. `EfSectionTitle::new(R9#1).tag("SAFE").index("06")`.
2. `EfHazardBanner::new("osd-anticheat", R9#3 text).desc(R9#4 text).tone(Ok)`.
3. Status row (`h_flex` gap 12, items start): left column (flex 1, `v_flex` gap 4): R9#5 as `EfChip` `Status` (tone `Ok` in-game render, `Notice` safe window, default for standby); R9#6 in `EfText::Counter`, `ink_body`; R9#7 in `EfText::Caption`, `ink_secondary`; or, without a status, R9#8 in `EfText::Caption`, `ink_secondary`. Right: R9#9 and R9#10 as `EfButton` `Secondary` `Small` (R9#9 `.busy` while probing, keeping its busy label).
4. R9#11: `EfHazardBanner::new("osd-ov-result", text)`, tone `Ok` on success and `Danger` on failure.
5. `EfSectionTitle::new(R9#12 text).action(R9#13 as EfButton Secondary Small, .busy while scanning)`.
6. R9#14: `EfProgress::new("osd-lib-scan", 0.0, Indeterminate)` over the text in `EfText::Caption`, `ink_secondary`. R9#15: `EfEmpty::new(text)`.
7. List (R9#16, R10), same virtual list, item height 36: `EfTableRow::new(id)`: R10#1 as `EfChip` `Code` in a 72 px cell; R10#2 in `EfText::Body`, `ink`, truncated, flex 1; R10#3 in `EfText::Caption`, `ink_secondary`, truncated, max width 260; R10#4 as `EfButton` `Text` `Small`.
**Removed**: R9#2.

**Process dialog (R11)**: `EfDialog::new("osd-proc-modal", R11#2 text).code("PROC").width(560.0).on_close(R11#5 handler)`; body `v_flex` gap 8: `EfInput` (R11#4), then the existing scroll list (max height 420) of `EfTableRow`: the exe name (R11#6) in `EfText::Body`, `ink`, flex 1; R11#7 and R11#8 as `EfButton` `Secondary` `Small`. **Removed**: R11#1, #3, #5 (the dialog's medallion closes it).

### P1 Revision A (after the HUD redesign; replaces the plate rules of Row 1 item 2)

1. **The plate is the game's HUD.** The preview draws the frame `corepilot_osd_ipc::hud::build` makes from the edited settings and the live samples, command by command, in Rajdhani; it is not a separate drawing. Consequences: R2#7 (`NO METRICS SELECTED`) is gone (the HUD prints its own idle label); values do **not** glide in the preview (the game's HUD does not either); the only non-token colours of the page are the HUD's own.
2. **Fit.** The HUD must always be whole inside the viewport. Free area = viewport less 8 px on every side (496 × 272, the corner-mark inset). Build once at the user's scale; if the frame is wider or taller than the free area, `k = min(496 / width, 272 / height) × 0.98`, multiply the block's scale by `k` and build again; the same scaled block is the one given to `hud::place`. Otherwise `k = 1`. While `k < 1` the section title's tag reads `16:9 · {round(k × 100)}%` instead of `16:9`, so a reduced preview says so. `k` is sticky: between two settings changes it only ever goes down (`k = min(k, needed)`, kept in the view); a settings change (`hud_stale`) resets it to 1 before the build. So a value that gains a digit can shrink the preview once, and nothing rescales per sample tick.
3. **Knob blocks** keep a range caption as their `.sub()`: `{min}–{max}%` of that knob (free position 0–95 %, font scale 80–200 %, background opacity 0–90 %).
4. **Completion feedback** (R4-CAPABILITIES.md section 7): RESCAN and DIR end with the toast of that rule (`{label} · 完成` / `· 失败`); PICK .EXE has none (the new row entering the list is its answer, a cancelled dialog is silent). PICK .EXE is `.disabled(true)` while the native file dialog is open; it has no busy sweep (the dialog can stay open for any length of time).
5. The override editor's two segmented controls show the **effective** value; a game cannot pin a value equal to the global one (RESET TO GLOBAL is how it inherits). Recorded, no change.

---

## P2. Optimize and deep tuning (`views/proto_optimize.rs`)

Primary action: **R4#4 one-click optimize** (quick tab). The other tabs have no primary action.
Body: `v_flex` gap 12, full width (the 1100 max-width centering is removed).
Sub-tabs (R1#2–5): `EfTabs::new("opt-sub-tabs", Block, 4 items, selected)`; the tab body is `motion::swap("opt-tab", tab index, Forward when the index grows else Back, …)` inside the existing scroll container. **Removed**: R1#1, R1#6 (Q and E belong to the chamber tabs), R1#7–8 wrappers.

### Quick tab (R2–R4), `v_flex` gap 16
1. **Pipeline** (R4): `EfFlowLane::new("01").title(R4#1 text)`; inside, `v_flex` gap 12, padding 12:
   - Row (items centered, gap 12): R4#3 in `EfText::Caption`, `ink_secondary`, flex 1; R4#2 as `EfChip` `Code`; `EfButton::new("opt-hero-all", R4#4 label, Primary).size(Large).icon(Bolt).busy(busy_all)`.
   - Stations (R4#7–10): `h_flex`, items centered, no gap. For each of the seven steps: `EfFlowNode::new(id, "01"…"07", R4#9 label).state(Idle / Running / Done / Failed by the step state).detail(R4#10 text).width(124.0)`. Between two stations a connector with flex 1 and min width 12: a relative box 2 px tall filled `ring_line`; over it a `yellow_bar` box whose width is `relative(motion::toward(("opt-seg", i), step i is done, dur::PAGE))`; and, when the connector is at least 28 px wide, a 5×8 `shape::play_path` in `yellow_arrow` centered on it. Nothing moves unless a step changes state.
   - R4#11: `EfHazardBanner::new("opt-hero-outcome", text)`, tone `Ok` when every step succeeded, `Notice` when some were skipped, `Danger` on failure.
   - **Removed**: R4#5 (the connectors), R4#6, R4#8 (the node code), R4#12.
2. **Memory and power** (`h_flex`, gap 16, items stretch):
   - `EfPanel::new().title(R2#1).code("RAM")`, flex 1.6: row, items end: `EfNumeral::new(R2#2 value).unit("%")`; spacer; R2#4 as `EfButton` `Secondary` `Small`. R2#3 in `EfText::Caption`, `ink_secondary`. `EfProgress::new("opt-mem-cells", fraction, Segmented(32)).height(10.0).warn_at(0.75).danger_at(0.88)` (R2#5). Row of three `EfStat` with equal flex for R2#6–8 (tone by today's value color: default, `Notice`, `Danger`).
   - `EfPanel::new().title(R2#9).code("POWER")`, flex 1: R2#10 in `EfText::LabelCjk`, `ink_secondary`; R2#11 in `EfText::ModuleTitle`, `ink`; R2#12 in `EfText::Caption`, `ink_secondary`; `EfSegmented::new("opt-pwr-seg", 3 options R2#13, selected)`.
3. **Actions** (R2#14–20): a 2-column grid, gap 6, one plate per card: `EfPlate::new(id, R2#17 title).size(Tall).sub(R2#18 text).leading(the card icon, 16 px, plate_icon).cluster(result).cluster(EfButton::new("opt-card-{key}", label, Secondary).size(Small).busy(busy)).index(i)`. Result (R2#19, only when present): a 6 px square (`ok` on success, `danger` on failure), 6 gap, the message in `EfText::Caption`, `plate_ink_secondary`, max width 240, truncated; wrapped in `motion::flicker(…, 2, 0, cx)` with an id that includes the result sequence. **Removed**: R2#14, #15.
4. R2#21 in `EfText::Caption`, `ink_muted`.

### Scheduled tab (R5–R8), `h_flex` gap 16, items start
- Left (flex 1.6, min width 0, `v_flex` gap 6):
  - R5#1: `EfHazardBanner::new("cron-info", text)`.
  - Per job (R6): `EfPlate::new(id, R6#2 title).size(Tall).sub(R6#3 text).leading(R6#1 icon, 16 px, plate_icon).cluster(R6#4 as EfButton Secondary Small).cluster(EfToggle::new("cron-en-{id}", enabled)).index(i)`. While enabled, a drawer under the plate (opens with `motion::expand`): fill `surface_alt`, padding 12, `v_flex` gap 10:
    - (standby job only) row: R6#6 in `EfText::LabelCjk`, `ink_secondary`; `EfSegmented` (R6#7).
    - (condition mode) the two pickers (R7): the R7#1 text in `EfText::Caption`, `ink_body`; then a row, wraps, gap 6: R7#2 as `EfButton` `Secondary` `Small`; the presets (R7#3) as `EfChip::new(id, text, Filter).selected(current value == preset)`; R7#4 as `EfButton` `Secondary` `Small`.
    - (interval mode) R6#10: `EfTabs::new(id, Capsule, the interval labels, selected)` with each `EfTab.disabled` exactly where the interval button is disabled today; R6#11 in `EfText::Caption`, `ink_muted`.
    - Row (items centered, gap 8): `EfToggle` (R6#12); R6#13 in `EfText::Caption`, `ink_body`; spacer; R6#14 as `EfReadout`.
    - R6#15 in `EfText::Counter`, `ink_secondary` on success, `danger` on failure.
- Right (flex 1, min width 0, `v_flex` gap 12):
  - `EfPanel::new().title(R5#3).code("NTQSI")`: three blocks (R8), each: row with R8#1 in `EfText::Caption`, `ink_secondary` and R8#2 in `EfText::Counter`, `ink`, right-aligned; then `EfProgress::new(id, fraction, Segmented(22)).height(8.0)`. R5#7 in `EfText::Caption`, `ink_secondary`.
  - `EfPanel::new().title(R5#8).code(record count)`: R5#9 as `EfEmpty::new(text)`; R5#10 rows as `EfDataBand::new(id, task title).status(Ok when rec.ok else Danger).secondary(rec.detail).trailing(the record time in EfText::Counter, on_dark_secondary).index(i)`.

### Leaks tab (R9–R11), `v_flex` gap 12
1. `EfPanel::new().title(R9#1).code(R9#2 text)`: row, items start, gap 12: R9#3 in `EfText::Caption`, `ink_secondary`, flex 1; R9#4 as `EfButton` `Secondary` `Small`. R9#5: `EfHazardBanner`, tone `Ok` on success, `Danger` on error.
2. R9#6 (no report yet): `EfProgress::new("leak-loading", 0.0, Indeterminate)` and the text in `EfText::Caption`, `ink_secondary`.
3. `EfPanel::new().title(R9#7).code("SUSPECT")`: R9#8–9 as `EfEmpty::new(R9#8 text).desc(R9#9 text)`; rows R10.
4. `EfPanel::new().title(R9#11).code("WATCH")`: rows R10.
   Row (R10): `EfDataBand::new(id, R10#1 name).status(Danger for a suspect, Notice for a grower).secondary(R10#2 text).spark(EfSparkline::new(id, history, EfHue::Vram)).value(R10#4 text).trailing(h_flex gap 6: R10#3 and R10#5 in EfText::Counter, on_dark_secondary; R10#7 as EfButton Secondary Small; R10#8 as EfButton Danger Small).index(i)`.
5. `EfPanel::new().title(R9#13).code("KERNEL")`: a row of three `EfStat::new(title, value)` with equal flex (R11), each with its sub line (R11#3) under it in `EfText::Caption`, `ink_secondary`; value tone by today's color (default, `Notice`, `Danger`). R9#17: `EfHazardBanner` tone `Danger`.

### Deep tab (R12–R14), `v_flex` gap 12
1. Safety bar (R12#2–5): `EfPanel::new()`, body row, items centered, gap 8: left column (flex 1): R12#2 in `EfText::Section`, `ink`; R12#3 in `EfText::Caption`, `ink_secondary`. Right: R12#4 as `EfButton` `Secondary` `Small` and R12#5 as `EfButton` `Danger` `Small`, each `.busy` while running with its busy label.
2. R12#6: `EfHazardBanner`, tone by the message kind as today (`Ok`, `Notice`, `Danger`).
3. Zones 0 and 1 (R13): `EfSectionTitle::new(R13#3 title).tag(R13#4 text).index("01" / "02")`, then the rows.
4. Zone 2: `EfHazardBanner::new("tweak-danger-zone", R12#9 title).desc(R12#9 detail).tone(Danger)`, then the rows.
5. Row (R14): `EfPlate::new(id, R14#2 title).sub(R14#5 text).tone(Ok when applied)` with clusters: R14#3 as `EfChip` `Code` (when a reboot is needed); R14#4 as `EfChip` `Code` (when a snapshot exists); `EfToggle::new("tweak-sw-{id}", applied).disabled(busy)`. While busy the toggle's plate also shows `EfProgress::new(id, 0.0, Indeterminate).height(2.0)` along its bottom edge (replaces R14#6). `.index(i)` within its zone.
**Removed**: R12#1, R13#1, R13#2, R14#1.

Overlays (three confirm bars): `EfConfirmBar` with `.danger(true)`, titles, details and labels as inventoried.

---

## P3. Settings (`views/proto_settings.rs`)

No primary action. Body: the existing scroll container; content is a column docked to the left, max width 920, `v_flex` gap 20 (the right side stays empty for the stage ghost).

Every section is `EfSectionTitle::new(banner title).index("01"…"04")` followed by rows with 6 gap. **Removed** in every section: the banner stripe and the banner icon (R1#1–2, R2#1–2, R4#1–2, R5#1–2).
Default row: `EfPlate::new(id, row title).sub(row description).cluster(control).index(i)`.

**Section 1 (R1)**
| Rows | Control |
|---|---|
| R1#5–7 | `EfSegmented` (2) |
| R1#8–10 | `EfSegmented` (3) |
| R1#11–13 | `EfDropdown::new("set-tstyle", the 7 names, selected).width(140.0)` |
| R1#14–16, R1#17–19 | **Removed** (glow strength and glass translucency: the design system has neither; the stored values are left untouched and are no longer read by the UI) |
| R1#20–22 | `EfSegmented` (3) |
| R1#23–25, #26–28 | `EfToggle` |
| R1#29–33 | knob block: readout R1#33 text, slider R1#31 with `.ticks(11)`; **removed**: R1#32 |
| R1#34–36 | `EfToggle` |
| R1#37–39 | `EfSegmented` (2) |
| R1#40–42 | `EfSegmented` (all options of R1#42) |
| R1#43–45 | `EfToggle` |
| R1#46–49 | `EfToggle`, `.disabled(true)` while the change is pending; **removed**: R1#48 |
| R1#50–52, #53–55, #56–58 | `EfToggle` |

**Section 2 (R2, R3)**: R2#5–7, #8–10, #11–13 as default rows with `EfToggle`. Then `EfPlate::new("set-rec-targets", R2#15 text).sub(R2#16 text).cluster(EfButton::new("set-rec-tgt-toggle", label, Secondary).size(Small))`, the label being the R2#17 text without its arrow glyph. Drawer (opens with `motion::expand`), `v_flex` gap 8, padding-top 8: add row (`h_flex`, wraps, gap 6): `EfInput` width 230 (R2#18); R2#19, #20, #21 as `EfButton` `Secondary` `Small`. List (R2#22, R3), same virtual list, item height 40: `EfTableRow::new(id).height(40.0)`: R3#1 in `EfText::Body`, `ink`, flex 1; `EfSegmented::new(id, ["强制记录" / the inventoried English, "从不记录" / the inventoried English], kind)` whose change runs the R3#2 handler when the value differs; R3#3 as `EfIconButton::new(id, Trash, Dark)`. **Removed**: R2#14.

**Section 3 (R4)**:
- `EfPlate::new("net-diag", R4#5).sub(R4#6).cluster(EfButton::new("net-run-diag", label, Secondary).busy(running))`.
- Results (R4#8–12), entering with `enter_staggered`: one `EfDataBand::new(id, R4#11 label).status(Ok / Danger).secondary(R4#12 text).trailing(EfChip Code with R4#10 text).index(i)` per check.
- `EfPlate::new("net-repair", R4#14).sub(R4#15).cluster(EfButton::new("net-repair-btn", label, Secondary).busy(running))`. Under it, `h_flex`, wraps, gap 6: R4#17–21 as `EfChip::new(id, label, Filter).selected(checked)`.
- Repair results (R4#22–25): `EfKeyValue::new(R4#24, R4#25)` per row.
- **Removed**: R4#13.

**Section 4 (R5)**:
- `EfPlate::new("set-version", R5#5).sub(R5#6).cluster(EfReadout::new("v{version}")).cluster(EfChip Code with R5#8 text)`.
- R5#9–11: default row with `EfToggle`.
- `EfPlate::new("set-update-ops", R5#12).sub(R5#13)` with clusters R5#14 (`.busy` while checking), R5#15, R5#16, all `EfButton` `Secondary` `Small`.
- R5#17: `EfHazardBanner`, tone `Ok` when up to date, `Notice` when an update is available, `Danger` on error, default tone while checking.
- `EfPlate::new("set-export", R5#18).sub(R5#19).cluster(EfButton::new("set-export-debug", label, Secondary).size(Small).busy(exporting))`.
- R5#21: `EfHazardBanner`, tone `Ok` on success, `Danger` on failure.

Overlays O1, O2: `EfConfirmBar` with `.danger(true)`.

---

## U. Updater (`views/updater_modal.rs`)

Primary action: **R9#29 "立即更新"**.
`EfDialog::new("updater-modal", R9#3 title).code("COREPILOT").width(640.0).on_close(existing close handler)`; focus handling and Escape as today.
Body, `v_flex` gap 12:
1. Version row (items centered, gap 8): `EfTagPair::new("CURRENT", R9#6 text)`; a 14 px `ChevronRight` icon in `ink_secondary` (R9#7); R9#8 as `EfTagPair::new("LATEST", "v{latest}").emphasis(true)` when a version is known, else `EfChip::new("upd-state", status text, Status)`; R9#9 as `EfChip` `Code`; spacer; R9#10 in `EfText::Caption`, `ink_secondary`.
2. Trust row (items centered, gap 6): a 14 px `Shield` icon in `ok` (R9#11); R9#12 in `EfText::Label`, `ink_secondary`; spacer; R9#13 in `EfText::Caption`, `ink_body`.
3. R9#14: one `EfHazardBanner` per blocker, tone `Danger` for a block, `Notice` for a warning. R9#15: `EfHazardBanner` tone `Danger`.
4. Progress (R9#17–19, same visibility): row: R9#17 in `EfText::LabelCjk`, `ink_secondary`; spacer; R9#18 in `EfText::Counter`, `ink`. Then `EfProgress::new("upd-progress", fraction, Segmented(40)).height(10.0)` while a fraction is known, else `EfProgress::new("upd-progress-wait", 0.0, Indeterminate)`.
5. `EfSectionTitle::new(R9#20 text)`; `EfWell` with a max height of 220 and the existing scroll: each note line (R9#23) in `EfText::Body`, `ink_body`; R9#22 in `EfText::Caption`, `ink_secondary`.
Footer: R9#25 and R9#26 as `EfButton` `Text`; R9#27 as `EfButton` `Secondary`; R9#28 as `EfButton` `Light`; R9#29 as `EfButton::new("upd-install", label, Primary).busy(is_installing)`, each under its existing enable condition.
**Removed**: R9#1, #2 (the dialog brings scrim and frame), #4, #5, #16, #21 (now the `EfWell`), #24.
