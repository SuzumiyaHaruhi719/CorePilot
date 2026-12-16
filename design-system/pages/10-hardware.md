# Hardware Bay

Family "character and equipment": an off-center hero model in a studio, attributes docked around
it, the equipment (controls) on ceramic plates in a wing on the right.
Global rules: `00-global-shell.md` section G. Inventories: `containers.md`, `hw_cpu.md`, `hw_gpu.md`,
`hw_fans.md`, `hw_smu.md`.

## Shared composition: knob block

Used wherever a setting has a slider. `v_flex`, no gap:
1. `EfPlate::new(id, label).sub(range caption).cluster(EfReadout::new(value text)).cluster(optional EfToggle)`
2. a 34 px strip, fill `surface_alt`, padding-x 12, items centered, holding `EfSlider::new(...).ticks(11)`; the slider is `.disabled(true)` whenever the block's toggle is off.
Blocks stack with 6 gap.

---

## H. Container (`views/hardware_bay.rs`)

Inventory: `containers.md` R1–R4.

```
EfStage(Studio).ghost(unit code "01".."04")                         (replaces R1#1, R3#1)
└ v_flex padding 16 24 16 24
  ├ EfChamberHeader("bay-header", unit label R2#2)
  │    .crumbs(["COREPILOT", "HARDWARE", "CORES" | "GPU" | "THERMAL" | "SMU"])
  │    .code("BAY-01").subtitle(unit.en_tag() R2#3).counter("01/04" R2#16).epoch(activation)
  └ h_flex gap 12, flex 1, min height 0
    ├ unit column: width 64, items centered, gap 10, justify center
    │    EfKeycap("Q") (R2#4) · EfAvatarSwitcher("bay-units", 4 items, selected) (R2#6, #9–12) · EfKeycap("E") (R2#15)
    ├ unit content: flex 1, min width 0
    │    motion::swap("bay-unit", unit index, dir, render child)   dir = Forward when the new index is higher, else Back
    └ EfSideRail("bay-rail", Right, the two sub-view items R4#2–7, selected), width 64
```
- Avatar items: `icon` = the medallion icon of R2#9, `code` = R2#11 text, `label` = R2#12 text, `locked` = the lock condition of R2#10. Selecting calls the existing unit-select handler. Q/E handlers unchanged.
- Side rail items: icon and label of R4#3–4 and R4#6–7 for the active unit; selecting calls the existing sub-view handler.
- **Removed** (decoration): R2#1, R2#5, R2#7, R2#8, R2#13, R2#14, R3#2, R3#3, R4#1, the 74 px gradient strip, the helpers `carousel_keycap`, `click_shockwave_overlay`, `paint_click_shockwave`, and the `camera_pan` state with every reader of it.

---

## H1. CPU cores (`views/hw_cpu.rs`)

Primary action of this screen: **R5#14 "立即应用"**.
Body: `h_flex` gap 16.

**Left column** (flex 1, min width 0, `v_flex` gap 12)
1. Hero (R2): flex 1, min height 290, relative. Model sprite and painter (R2#1–2) stay, centered at 46 % of the width; painter colors per G4.
   - Top-left (absolute top 0, left 0; `h_flex` gap 32, items end): `EfNumeral::new(R2#4 value).label("CPU LOAD").unit("%").underline(true)`; `EfStat::new("CLOCK", R2#7 value).unit("MHz")`. 8 px below: `EfChip::new("cpu-topo", R2#10 text, Status).tone(Ok)`.
   - Top-right (absolute top 0, right 0; `h_flex` gap 32): `EfStat::new("DIE TEMP", R2#12)`, `EfStat::new("PKG PWR", R2#15)`, tones by the inventoried thresholds. 8 px below, right-aligned: `EfTagPair::new(selected group name, "{mask_count}/{logical_count}")` (R2#18).
   - Bottom-left (absolute bottom 0, left 0): `EfTagPair::new("CPU", R2#20 model name)`.
   - R2#21: `EfTooltip` at the existing position.
   - **Removed**: R2#5, #8, #9, #13, #16, #17, #19.
2. Mask picker (R3): `EfPanel::new().title(R3#1).code(R3#2)`.
   - Preset row (`h_flex`, wraps, gap 6): R3#3–5 as `EfButton` `Secondary` `Small`; R3#6 as `EfButton` `Text` `Small`.
   - Per cluster (`v_flex` gap 6): a 6 px square in `EfHue::VCache` (V-Cache cluster) or `EfHue::Cpu` (others) then R3#8 text in `EfText::LabelCjk`, `ink_secondary` (replaces R3#7); then `EfCells::new(id, per-thread loads, same hue).columns(threads in the cluster).cell(44.0, 28.0).labels("00"…).selected(mask bits).on_click(existing toggle)` (R3#9–10).

**Right wing**: width 420 in sub-view 0, 728 in sub-view 1 (as today), full height. Content: `motion::swap("cpu-wing", sub_view, Forward when 0→1 else Back, …)`.

Sub-view 0 (R4, R5, R6): `v_flex` gap 12, same scroll container as today.
1. `EfPanel::new().title(R4#1).code(R4#2 text)`:
   - `EfPlate::new("cpu-enforcer", R4#3 text).cluster(EfToggle::new("cpu-enforcer-toggle", on))` (replaces the yellow pill; handler unchanged).
   - `EfPlate::new("cpu-autoboot", R4#4 text).size(Compact).cluster(EfToggle::new("cpu-autoboot-toggle", checked))` (the checkbox becomes a toggle; handler unchanged).
   - Row: R4#5 in `EfText::Caption`, `ink_secondary`; spacer; R4#6 as `EfButton` `Secondary` `Small`, `.busy(true)` while restoring.
   - R4#7: `EfHazardBanner` at the top of the panel body, tone `Ok` on success and `Danger` on failure, shown and cleared exactly as today.
2. R4#8–11: `EfHazardBanner::new("cpu-ccd-notice", R4#9).desc(R4#10).tone(Notice).action(R4#11 as EfButton Text)`.
3. `EfPanel::new().title(R4#12).code(R4#13)`:
   - Toolbar (`h_flex` gap 6): R4#14, #15, #16 as `EfButton` `Secondary` `Small`. Import area (R4#17–18) opens with `motion::expand`: `EfInput`, then `EfButton` `Secondary` `Small`.
   - Group rows (R4#19–25): `EfDataBand::new(id, R4#21).bar(group color).secondary(R4#23).value(R4#24).trailing(h_flex gap 4 of: R4#22 as EfChip Code when builtin, R4#25 as EfChip Code).selected(is selected).on_click(select).index(i)`. Group color by stored hue index: 0 `yellow_bar`, 1 `tick`, 2 `notice`, 3 `ok`, 4 `data`. **Removed**: R4#20.
4. Inspector (R5), same visibility: `EfPanel::new()` without a title band:
   - `EfSectionTitle::new(R5#1).action(R5#2 as EfButton Secondary Small).action(R5#3 as EfButton Danger Small)`. R5#4: `EfInput`, opens with `motion::expand`.
   - `EfPlate::new("cpu-swatch", R5#5).size(Compact)` with the five `EfSwatch` (R5#6) as clusters, colors by the index mapping above.
   - `EfPlate::new("cpu-priority", R5#7).size(Compact).cluster(EfDropdown::new("cpu-priority-dd", the 7 options of R5#8, selected).width(160.0))`. (Seven options do not fit a segmented control in 420 px.)
   - `EfSectionTitle::new(R5#10).tag("{R5#11} {R5#12} {R5#13}").action(EfButton::new("cpu-apply", R5#14, Primary).size(Small).busy(applying))`.
   - R5#15–17: `EfHazardBanner::new("cpu-undo", "{R5#15 text}").action(R5#16 as EfButton Text).on_dismiss(R5#17 handler)`.
   - R5#18: `EfEmpty::new(R5#18 text)`.
   - Filter row (`h_flex` gap 8): `EfInput` (R5#19, flex 1); `EfSegmented` (R5#20).
   - Rule list (R5#21, R5#24, R6): same virtual list, item slot height 42. Row: `EfDataBand::new(id, "{stem}{ext}").status(Ok when running, else Neutral).secondary(R6#6 or R6#7 text).trailing(EfIconButton::new(id, Close, Dark))` with the R6#8 handler. **Removed**: R6#2, R6#3.
   - R5#22–23: R5#22 in `EfText::Caption`, `ink_secondary`; R5#23 as `EfButton` `Text`.

Sub-view 1 (R7): `EfPanel::new().title(R7#1).code(R7#2)`; body `v_flex` gap 8:
- Target row: R7#3 in `EfText::LabelCjk`; `EfTabs::new("cpu-target", Capsule, group names (R7#4), selected target)`.
- Search row (`h_flex` gap 8): `EfInput` (R7#5, flex 1); R7#6 label in `EfText::LabelCjk` then `EfToggle`; R7#7 as `EfButton` `Secondary` `Small` (`.busy` while restoring).
- R7#8: `EfHazardBanner`, as in sub-view 0.
- Table: `EfTableHead` with columns R7#9–16 exactly as inventoried (first column 28 px holding the select-all `EfCheckbox`). Rows: `EfTableRow::new(id).height(44.0)` in the existing virtual list (item height 44): `EfCheckbox` (R7#18); name cell: R7#19 in `EfText::Body` `ink`, R7#20 as `EfChip` `Code`, R7#21 as `EfChip` `Status`, and under them R7#22 in `EfText::RowSub`, `ink_secondary`; R7#24–25 values; R7#26 `EfChip` `Code`; R7#27–30 right-aligned values; R7#31 `EfChip` `Code`; R7#32 `EfButton` `Secondary` `Small`. **Removed**: R7#23.
- Batch bar (R7#34–41), same visibility, entering with `motion::enter` from `(0.0, 14.0)`: `h_flex`, height 48, fill `band`, padding-x 12, gap 8: R7#36 in `EfText::StatValue`, `on_dark`; spacer; R7#37, R7#38, R7#39 as `EfButton` `Secondary` `Small`. Picker (R7#40–41): second row inside the bar: R7#40 in `EfText::LabelCjk`, `on_dark_secondary`, then `EfDropdown::new("cpu-batch-group", group names, selected).width(200.0)` whose `on_change` runs the existing R7#41 pick handler. **Removed**: R7#35.

Overlays: R8 → `EfMenu` at the pointer: `.label("{name} · PID {pid}")` (R8#3–4); items R8#5–8; `EfMenuItem::separator()`; `EfMenuItem::heading(R8#10 text)`; items R8#11–12; `EfMenuItem::separator()`; R8#14 with `.danger(true)`. R1#4–7 and R1#8–11 → `EfConfirmBar` with `.danger(true)`.

---

## H2. GPU engine (`views/hw_gpu.rs`)

Primary action: **R4#38 "应用超频配置"**.
Body: `v_flex` gap 10.
- R1#1–5 (all title variants 1…1f, detail 2/2b): `EfHazardBanner::new("gpu-guard", title).desc(detail).tone(Danger)` with actions R1#3 `EfButton` `Secondary` `Small`, R1#4 `EfButton` `Danger` `Small`, R1#5 `EfButton` `Text` `Small`.
- R1#6–8: `EfHazardBanner::new("gpu-start-err", R1#6).desc(R1#7).tone(Danger).action(R1#8 as EfButton Text Small)`.
- Main split: `h_flex` gap 16, flex 1.

**Left column** (flex 1, min width 0, `v_flex` gap 12)
1. Hero (R2): flex 1, min height 270, relative; model canvas (R2#1) stays, painter colors per G4.
   - Top-left (absolute top 0, left 0; `h_flex` gap 32, items end): `EfNumeral::new(R2#3 number).label("GPU DIE").unit("°C").underline(true)` (the numeral shows the number only; `—` when absent); `EfStat::new("BOARD PWR", R2#6 text without the unit).unit("W")`.
   - Top-right (absolute top 0, right 0; `h_flex` gap 32): `EfStat::new("FAN RPM", R2#9)`, `EfStat::new("VRAM", R2#12 without unit).unit("GB")`.
   - Bottom-left: `EfTagPair::new("GPU", R2#15 name)`.
   - Zone hint (R2#16–18d): `EfChip::new("gpu-zone", text, Status)` at the existing position, entering with a 2-blink `flicker` when the zone changes.
   - **Removed**: R2#4, #7, #10, #13, #14, #17.
2. Telemetry (R3):
   - R3#1: `EfProgress::new("gpu-vram", fraction, Segmented(36)).height(10.0)` across the full width, thresholds as inventoried.
   - R3#2–5 and R3#6–9: two `h_flex` rows, 32 gap, each of four `EfStat` with equal flex (label = inventoried zh/en label, value and unit split as formatted today, `.glide(id)`); R3#5 and R3#4 tones by the inventoried thresholds.

**Right wing**: width 390, full height. `motion::swap("gpu-wing", sub_view, Forward when 0→1 else Back, …)`.

Sub-view 0 (R4): `EfPanel::new().title(R4#1).code(R4#2)`; body = the existing scroll column, `v_flex` gap 6, then a pinned footer.
- R4#3–4: `EfHazardBanner::new("gpu-no-nvml", R4#3).desc(R4#4).tone(Notice)`.
- Four knob blocks: power (label R4#5, sub R4#7, readout R4#8, toggle R4#6, slider R4#9), core (R4#11, #13, #14, #12, #15), memory (R4#17, #19, #20, #18, #21), temperature (R4#23, #25, #26, #24, #27). Toggle labels as inventoried ("启用" / "跳过").
- Fan knob block: label R4#30, sub R4#32, readout R4#33, toggle R4#31 (labels "手动" / "自动"), slider R4#34.
- R4#35: `EfHazardBanner` (tone by message kind as today).
- Footer (`h_flex`, padding-top 12, 1 px top border `line_soft`): R4#37 as `EfButton` `Danger`; spacer; R4#38 as `EfButton::new("gpu-apply", …, Primary)` with `.busy` while applying.
- **Removed**: R4#10, #16, #22, #28, #29 plates.

Sub-view 1 (R5): `EfPanel::new().title(R5#1).code(R5#2)`; body `v_flex` gap 8:
- `EfPlate::new("gpu-startup", R5#4).sub(R5#5).cluster(EfToggle)` (R5#6).
- Toolbar (`h_flex` gap 6): R5#7, R5#8 as `EfButton` `Secondary` `Small`. Save-as row (R5#9–10) opens with `motion::expand`: `EfInput` (flex 1), `EfButton` `Secondary` `Small`.
- R5#11: `EfHazardBanner`.
- R5#12: `EfEmpty::new(R5#12 text)`.
- Profile rows (R5#13–18): `EfPlate::new(id, R5#14).size(Tall).sub(R5#16).micro(R5#13 tag text).tone(Ok when active).cluster(R5#15 as EfButton Secondary Small).cluster(R5#17 as EfButton Secondary Small).cluster(R5#18 as EfButton Secondary Small).index(i)`.

Overlays 5.1, 5.2: `EfConfirmBar` with `.danger(true)`.

**As built, 2026-11-22 (GPU voltage control)**
- **Hero & Telemetry**: the driver version `EfChip::new("gpu-drv", …, Code)` docks beside the Hero bottom-left `EfTagPair("GPU", …)`. Row 2 Slot 4 of `render_telemetry` shows `EfStat("CORE VOLT", …)` in `mV` with a caption summarizing the active voltage state (`CAP … mV` / `BOOST +…%` / `STOCK` / `NO NVAPI`).
- **OC Wing**: inserts `核心电压上限 (降压) / VOLTAGE CAP (UV)` (with an inline 104 px dark `ef.band` interactive V/F curve preview comparing the stock curve, draft flattened curve, orange `notice` voltage cap line + `yellow` knee square, and live green `ok` operating-point crosshair) and `核心电压增益 (加压) / VOLTAGE BOOST` (`0% .. +100%`) directly below `CORE OFFSET`.

---

## H3. Thermal and fans (`views/hw_fans.rs`)

Primary action: **R1#5 "智能调优 AutoTune"**. Inside the wizard dialog the primary is R5#15, then R7#13.
Body: `v_flex` gap 10, full width (the 1280 max-width centering is removed).
**Removed**: R0#1 (ghost "03"; the stage ghost replaces it) and **R1#4** (the sub-view segmented duplicates the bay's side rail; keep its state and handler, driven by the rail).

**Banners**: R1#1 → `EfHazardBanner` tone `Danger`; R1#2–3 → `EfHazardBanner::new(…, R1#2).desc(R1#3).tone(Notice)`.

**Action row** (`h_flex`, wraps, gap 8, items centered):
R1#5 `EfButton::new("fan-open-autotune", …, Primary).icon(Bolt)`; R1#6 `EfButton` `Secondary` (`.busy` while calibrating); R1#7 `EfButton` `Secondary` (`.busy` while probing); R1#8 `EfButton` `Text`; `EfDivider` vertical 20 px (R1#9); presets R1#10–13 as one `EfTabs::new("fan-preset", Capsule, 4 items with the inventoried labels including the "· 已自定义" suffix, selected preset)`; R1#14, R1#15 as `EfButton` `Secondary` `Small` under their existing conditions; spacer; R1#16 as `EfChip::new("fan-toggle-all", label, Filter).selected(showing all)`; R1#17 in `EfText::LabelCjk`, `ink_secondary`; R1#18 `EfToggle`.

**Calibration progress** (R1#19–21, shown while calibrating; `enter` from `(0.0, 8.0)`): `h_flex` gap 12: R1#19 in `EfText::Caption`, `ink_body`; `EfProgress::new("fan-calib", fraction, Bar)` flex 1; R1#20 as `EfReadout`.

**Profiles row** (`h_flex`, wraps, gap 8): R1#22 in `EfText::LabelCjk`; per profile (R1#23–24): `EfChip::new(id, name, Filter).selected(is active)` with the load handler, immediately followed (2 gap) by a 16×16 target holding a 10 px `Close` icon in `ink_muted` (hover `danger`) with the delete handler; R1#25, R1#26 as `EfButton` `Secondary` `Small`; save-as (R1#27–28) opens with `motion::expand`: `EfInput` width 200, `EfButton` `Secondary` `Small`.

**Tune row** (R1#29–40, under their existing conditions; `h_flex`, wraps, gap 8): R1#30 in `EfText::Caption`, `ink_body`; retarget `EfSlider::new(…).width(160.0)` (R1#31); R1#32 `EfButton` `Secondary` `Small`; R1#29 / R1#33 / R1#34 / R1#35 as `EfChip` `Filter` with `.selected(open or on)`. Drawers open with `motion::expand` under the row:
- Calibration data (R1#36–37): `h_flex`, wraps, gap 6, of `EfTagPair::new(name, value)`.
- Passive log (R1#38–40): R1#38 in `EfText::Caption`, `ink_secondary`; rows as `EfKeyValue::new(R1#39, R1#40)`.

**Main row** (`h_flex` gap 12, flex 1, min height 0)
1. Channels (R2): width 300, `EfPanel::new().title(R2#1).code(R2#2)`; same scroll container.
   - Empty state (R2#3–6): `EfEmpty::new(R2#4).desc(R2#5).action(R2#6 as EfButton Secondary, .busy while probing)`.
   - Channel rows (R2#7–13): `EfDataBand::new(id, R2#10).bar(data).secondary(R2#11).value(R2#12).meter(duty fraction).trailing(R2#8 as EfChip Code).selected(is selected).on_click(select).index(i)`. **Removed**: R2#9, R2#14.
2. Curve editor (R3): flex 1, `EfPanel::new().title(R3#1).code(R3#2)`; body `v_flex` gap 10:
   - Hero row (`h_flex` gap 32, items end): `EfNumeral::new(R3#4).label("ACTIVE FAN SPEED").unit("RPM")`; `EfStat::new("PWM DUTY", R3#8)`; spacer; R3#9 in `EfText::Caption`, `ink_secondary`. **Removed**: R3#6.
   - Mode row (`h_flex` gap 8): `EfSegmented` (R3#10); `EfSegmented` (R3#12, when shown); R3#13 `EfButton` `Secondary` `Small`; spacer; rename `EfInput` width 180 (R3#14, opens with `motion::expand`); R3#15 `EfButton` `Text` `Small`. **Removed**: R3#11.
   - Manual duty (R3#16–19, manual mode only): a knob block with label R3#16, readout R3#19, slider R3#17. **Removed**: R3#18.
   - Curve canvas (R3#20–23): the existing interactive painter, flex 1, min height 220, inside a box filled `band` in both modes. Colors: grid `chart_grid`; axis labels `EfText::Label`, `on_dark_secondary`; primary curve 2 px `yellow_line` with an area in `yellow_bar` at alpha 0.196; GPU-assist curve 2 px `data`; nodes 8 px squares fill `plate` with a 1 px `band` ring, hovered or dragged node fill `yellow`; minimum-duty zone `shape::paint_hatch` in `notice` at alpha 0.392 over a `notice` fill at alpha 0.102; live operating point `shape::paint_crosshair` 11 px in `ok`. All pointer behaviour unchanged.
   - R3#21: `EfTooltip`.
   - Source row (`h_flex`, wraps, gap 6): R3#24 in `EfText::LabelCjk`; R3#25 as `EfChip` `Filter` with `.selected(is source)`.
   - Response row (`h_flex` gap 8, three equal columns): knob blocks for R3#26, R3#27, R3#28.
   - R3#29: `EfHazardBanner`.

**As built, 2026-11-21 (fan fix; these override the lines above where they differ)**
- **State notice**: one `EfHazardBanner::new("fan-notice", …)` at the top of the body, above the two banners of R1 (`presence` + `.collapse(true)`, as they do). It shows the worst of `FanNotice`, in this order: `HelperDown` (Danger; action "重新探测"), `Stuck(names)` (Danger; action "重新下发"), `GpuWrite(err)` (Danger; action "重新下发"), `GpuHeld(pct)` (Notice; action "交还驱动自动"), `NoBoardHeaders` (Notice), `Pending(n)` (Notice; action "立即应用"). Banner actions are `EfButton` `Secondary` `Small`: the page's one yellow primary stays R1#5.
- **Action row**: after R1#16, `EfButton::new("fan-apply-now", "立即应用" / "Apply Now", Secondary).size(Small)`; R1#17 reads "启动时自动下发" / "APPLY AT START" and carries a tooltip saying what the switch does.
- **Channels**: width 380 (the name keeps about 95 px). Panel title "风扇通道" / "FAN CHANNELS": the list also holds the GPU's fans (`/gpu-nvidia/0/control/N`, driven through NVML), which the board-wide presets, reset and calibration leave out. The row chip is `mode_badge`: the mode the engine has in force ("自动" / "手动" / "曲线"; "GPU页" for a GPU fan at the GPU page's own manual speed), or what is in the way of the saved one, with `EfDataBand::status(tone)`: "未下发" (saved, nothing sent this session), "未响应" (the chip reads back another duty; Danger), "被固定" (a GPU fan the driver holds at a duty this session did not send), "无读数" (curve without a temperature reading), "回退" (failsafe). Three characters at most.
- **Empty state**: three cases, each with its own title and line: helper not running, helper up with no reading yet, board with no controllable header.
- **Hero row**: `EfStat::new("TARGET", duty the engine last commanded or "—")` after "PWM DUTY" (the readback).

**AutoTune wizard** (R4–R7): `EfDialog::new("fan-wizard", R4#2).code(R4#3 step tag).width(740.0)`; body is `motion::swap("fan-wizard-step", step index, Forward, …)`. **Removed**: R4#1 scrim styling (the dialog brings `EfScrim`), R4#4.
- Params (R5), `v_flex` gap 12: R5#1–2 `EfHazardBanner` tone `Notice`; a 2×2 grid (gap 8) of knob blocks for R5#3, #4, #5, #6; `EfSectionTitle::new(R5#7)`; group rows (R5#8–10) in the existing scroll area: `EfPlate::new(id, R5#8).size(Compact).sub(R5#9).cluster(EfSegmented with the three options of R5#10)`; `EfPlate::new("wiz-allow-busy", R5#11).sub(R5#12).cluster(EfToggle)` (R5#13). Footer: R5#14 `EfButton` `Light`; R5#15 `EfButton` `Primary`.
- Running (R6), `v_flex` gap 12: row: R6#1 in `EfText::Section`, `ink`; spacer; R6#2 as `EfReadout`. R6#3 in `EfText::Caption`, `ink_secondary`. `EfProgress::new("wiz-progress", fraction, Bar)` (R6#4). Row of four `EfStat` with equal flex (R6#5–8, `.glide`). `EfSectionTitle::new(R6#9)`. A box 110 px tall filled `band` holding `EfSparkline::new("wiz-trace", points, EfHue::Temp).size(full width, 110.0)` (R6#10). Footer: R6#11 `EfButton` `Danger` (`.busy` while aborting).
- Result (R7), `v_flex` gap 12: R7#1 fallback unchanged. Row of four `EfStat` (R7#2–5). Knob block: label R7#6, readout R7#8, slider R7#7; under it, right-aligned, R7#9 `EfButton` `Secondary` `Small`. R7#10: one `EfHazardBanner` tone `Notice` per warning. Footer: R7#11 `EfButton` `Light`; R7#12 `EfButton` `Secondary`; R7#13 `EfButton` `Primary`.

Overlays O2, O3, O4: `EfConfirmBar` (O2 and O4 with `.danger(true)`).

---

## H4. AMD SMU (`views/hw_smu.rs`)

Primary action: locked gate **R1#8**; unlocked CO view **R2#27**.
Root: `motion::swap("smu-sub", key, …)` where key = 0 locked gate, 1 CO view, 2 telemetry; direction `Forward` to a higher key, else `Back` (replaces the 24 px slide of R0).

**Locked gate (R1)**: a column 640 px wide, centered horizontally, 48 px from the top: `EfPanel::new().title(R1#1).code("LOCKED")`: `EfHazardBanner::new("smu-risk", R1#3).desc(R1#4).tone(Danger)`; R1#5 in `EfText::Body`, `ink_body`; footer row: R1#6 `EfButton` `Secondary`; R1#7 `EfButton` `Text`; spacer; R1#8 `EfButton::new("smu-unlock-btn", …, Primary).icon(Unlock)`.

**CO / PBO view (R2)**: `v_flex` gap 10.
- R2#1–2: `EfHazardBanner` tone `Notice`. R2#3–4: `EfHazardBanner` tone `Danger`.
- `h_flex` gap 16, flex 1:
  - Left column (flex 1, `v_flex` gap 12):
    1. Hero: flex 1, min height 260, relative; canvas and sprite (R2#10–11) stay, colors per G4. Top-left: `EfNumeral::new(R2#6).label("CURVE OPTIMIZER").unit("CO").underline(true)`. Top-right (`v_flex` gap 6, items end): R2#8 and R2#9 as `EfChip` `Status` (tone `Ok` when ready/loaded, else `Notice`). Focus core (R2#12–13): `EfCallout::new(R2#12 text, R2#13 text).hue(EfHue::Cpu)` at the existing anchor. Bottom-left: R2#14 as `EfChip` `Code`.
    2. `EfPanel::new().title(R2#15).code(R2#16)`: `EfCells::new("smu-cores", |co| / 50 per core, EfHue::Cpu).columns(8).cell(64.0, 36.0).labels("C00"…).values(per-core CO text).selected(focused core).on_click(existing select)` (R2#17).
  - Right wing: width 400, `EfPanel::new().title(R2#18).code(R2#19)`; body `v_flex` gap 12, scrolls:
    1. `EfSectionTitle::new(R2#20)`; knob block: label "CO", readout R2#21, slider R2#22; under the slider a row with R2#23 left, R2#24 centered, R2#25 right in `EfText::Label`, `ink_secondary`; then `h_flex`: R2#26 `EfButton` `Danger` `Small`; spacer; R2#27 `EfButton::new("smu-apply-coall", …, Primary)`.
    2. `EfSectionTitle::new(R2#28 text)`; knob block: label "CO", readout R2#29, slider R2#30; legend row R2#31 left, R2#32 right; R2#33 `EfButton` `Secondary`, right-aligned.
    3. `EfSectionTitle::new(R2#34)`; a 2×2 grid (gap 8): each cell is the field label (R2#35–38 label text) in `EfText::Label`, `ink_secondary`, 4 gap, `EfInput` with the inventoried placeholder; R2#39 `EfButton` `Secondary`, right-aligned.
    4. R2#40: `EfHazardBanner`.

**Telemetry view (R3)**: `EfPanel::new().title(R3#1).code(R3#2)`, fills; same scroll container. R3#3: `EfEmpty::new(R3#3 text)`. Per group: `EfSectionTitle::new(group zh title).tag(group English tag).index(count)` (replaces R3#4–5), then rows of three `EfStat` with equal flex, 32 gap (R3#6, `.glide`). **Removed**: R3#7 fillers (use an empty flex cell).

Overlays O1, O2: `EfConfirmBar` with `.danger(true)`.
