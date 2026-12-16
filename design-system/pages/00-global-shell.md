# Page compositions

How every screen is built from `ef` components. Law: [MASTER.md](MASTER.md). Anatomy:
[COMPONENTS.md](COMPONENTS.md). API: [API.md](API.md).

Each section refers to the fact sheet of the current code in `.tmp/inventory/<view>.md`
("inventory"), by region (`R3`) and element row number (`R3#7`). **Every inventory row is accounted
for**: it is either mapped by the global Kind table below, or overridden in the page section, or
listed under "Removed" with the reason. Behaviour, data sources, handlers, text and thresholds stay
exactly as inventoried unless a section says otherwise. Only the look, layout and motion change.

---

## G. Global rules

### G1 Kind → component

| Inventory Kind | Renders as | Rules |
|---|---|---|
| `title` (chamber level) | `EfChamberHeader` title | one per chamber, see G2 |
| `title` (section) | `EfSectionTitle` | zh/en title as the title, the existing English caption as `.tag`, running index `01…` as `.index` |
| `label` | `ef_text(EfText::Label or LabelCjk, …, ink_secondary)` | `LabelCjk` when the string contains CJK |
| `value` | `ef_text(EfText::Body, …, ink)`; inside an `EfStat` when it has a label partner | tabular; unavailable = `—` |
| `big-numeral` | `EfNumeral` | unit split out into `.unit` |
| `stat` | `EfStat` | never boxed; groups of stats sit in a row with 32 gap |
| `button` (the one main action of the screen) | `EfButton` `Primary` | exactly one per screen, named in the page section |
| `button` (other, on canvas or on a plate) | `EfButton` `Secondary` | `Small` inside plates and toolbars, `Regular` elsewhere |
| `button` (destructive) | `EfButton` `Danger` | |
| `button` (text-only link) | `EfButton` `Text` | |
| `icon-button` | `EfIconButton` `Dark` | `On` when it represents an active toggle state |
| `toggle` | `EfToggle` | keep existing on/off labels |
| `segmented` | `EfSegmented` | `.yellow()` only when the page section says so |
| `tabs` | `EfTabs` | kind given in the page section |
| `slider` | `EfSlider` | min/max/step/readout as inventoried; `.on_plate(true)` inside plates |
| `dropdown` | `EfDropdown` | |
| `input` | `EfInput` | |
| `checkbox` | `EfCheckbox` | |
| `chip` | `EfChip` | kind given per page; default `Status` |
| `badge` | `EfBadge` / `EfChip` `Code` | counts → `Count`; category words → `Code` |
| `progress` | `EfProgress` `Bar` | thresholds as inventoried → `.warn_at` / `.danger_at` |
| `cells` | `EfProgress` `Segmented(n)` or `EfCells` | as the page section says |
| `table-header` | `EfTableHead` | columns, widths and sort exactly as inventoried |
| `table-row` | `EfTableRow` | virtualization API unchanged |
| `list-row` | `EfDataBand` (telemetry, entities) or `EfPlate` (settings) | as the page section says |
| `chart` | `EfChartFrame` | series/ranges/decimation as inventoried; hues per MASTER 1.2 |
| `sparkline` | `EfSparkline` | |
| `model-sprite` | unchanged sprite draw | position per page section |
| `callout` | `EfCallout` | |
| `hazard-banner` | `EfHazardBanner` | |
| `confirm-bar` | `EfConfirmBar` | |
| `menu` | `EfMenu` | |
| `tooltip` | `EfTooltip` | |
| `keycap` | `EfKeycap` | |
| `divider` | `EfDivider` | |
| `canvas` | keep the painter; recolor per G4 | |
| `decoration` | **removed** unless the page section keeps it | shockwaves, sheens, glows, corner brackets, underplates, watermarks, gradient veils all go |

### G2 Chamber scaffold

Every chamber except the hub is:

```
EfStage(kind).ghost(GHOST)                       fills the stage
└ v_flex, padding 16 24 16 24
  ├ EfChamberHeader(id, TITLE)                    81 px, crumbs/code/subtitle/counter per page
  └ body                                           flex 1, min height 0
```
The header's `.epoch` is the chamber's activation counter, so the entrance replays each time the
chamber is entered. Body regions enter with `motion::enter_staggered` in reading order (index 0,
1, 2…) from `(0.0, 14.0)`, base delay 120 ms.

### G3 Motion per interaction (applies everywhere)

| Interaction | Motion |
|---|---|
| Enter a chamber | shell `swap` (S3) + header entrance + staggered body |
| Switch sub-page / unit / tab | `motion::swap` on the content area: next/E/right = `Forward`, previous/Q/left = `Back`; tab fill per `EfTabs` |
| Select a row / card / cell | `EfTableRow` / `EfDataBand` selection (bar + brackets); detail panel content `swap` with `SwapDir::Up` keyed by the selection id |
| Toggle, segmented, slider, dropdown, checkbox | the component's own transition |
| Value update on telemetry tick | `motion::glide` on numerals, bars and gauges |
| Threshold crossed (ok → notice/danger) | one 3-blink `flicker` on that label |
| Start / finish a background action | button `.busy(true)` while running; on completion an `EfToast` |
| Open / close overlay | per `EfDialog`, `EfMenu`, `EfConfirmBar` |
| Insert / remove list item | `enter` from `(0.0, 8.0)` / parent `swap` |
| Expand / collapse | `motion::expand` + content `enter` |
| Scan / autotune / pipeline running | bounded sweeps (`EfProgress` `Indeterminate`, `EfFlowLink` progress) only while running |

### G4 Recoloring painters kept from the old code

Any retained `canvas` painter replaces its colors by role: structure lines → `ring_line`; grid →
`chart_grid` (inside bands) or `grid_minor`/`grid_major`; selection and active outline →
`yellow_line`; progress fill → `yellow_bar`; warning → `notice`; critical → `danger`; healthy →
`ok`; series → `Ef::hue(...)`. No gradients except a two-stop vertical fade of one hue from alpha
0.196 to 0 under a chart line. No glow, no shadow blur behind lines.

### G5 Text

All user-visible strings stay `tf(lang, zh, en)` with the inventoried text. English structural
labels (codes, crumbs, units) are the same in both languages. Missing sensor values render `—`.

---

## S. Shell (`shell/root_shell.rs`, `app_model.rs`)

Inventory: `root_shell.md`, `infra.md`.

### S1 Bezel (R1), 40 px, no background, no border, in every chamber

Left cluster (items centered, 10 gap, padding-left 14):
| Rows | Hub | Other chambers |
|---|---|---|
| R1#1–2 | 6×6 `yellow` square, 8 gap, `COREPILOT` in `EfText::Counter`, `ink` | not shown |
| R1#3–9 | not shown | `EfIconButton::new("bezel-back", ChevronLeft, Back)`; 8 gap; `tf("返回中枢","HUB")` in `EfText::Button`, `ink`; 8 gap; `EfKeycap::new("ESC")`. The three form one click target calling the existing back handler. The hover label color change and the click pulse are removed (the icon button's own hover applies when the cluster is hovered). |
| R1#10–11 | not shown | **Removed**: the chamber name moves to the chamber header crumbs. |
R1#12 center spacer: unchanged (drag area, double-click zoom).
Right cluster (items centered, 6 gap, padding-right 6):
| Rows | Spec |
|---|---|
| R1#13–15 | `EfButton::new("bezel-cmd", tf("命令","CMD"), Secondary).size(Small)` then `EfKeycap::new("CTRL+K")`. While the palette is open the button shows its pressed fill. Handler unchanged. |
| R1#16 | `EfIconButton::new("bezel-theme", Sun (dark mode) / Moon (light mode), Dark)`. Handler unchanged. |
| R1#17 | 32×28 native `Min` area: `Minus` icon 13 px `ink_body`; hover fill `surface_alt`. |
| R1#18 | 32×28 native `Max` area: `Layers` icon 13 px `ink_body`; hover fill `surface_alt`. |
| R1#19 | 34×28 native `Close` area: a 20 px circle fill `ink` with a 10 px `Close` icon in `canvas`; hover: circle fill `danger`, icon white. |
Removed: all three `ef_click_pulse` sheens and `paint_bezel_click_sheen`; the sub-page gradient background and bottom border.

### S2 Footer (R3#4–12), 24 px, fill `canvas`, 1 px top border `line_soft`, padding-x 14

Left group, 8 gap: 6×6 `yellow` square (R3#5); version in `EfText::Counter`, `ink` (R3#6); CPU + optimization text in `EfText::Label`, `ink_secondary` (R3#7); REC pill = `EfChip::new("footer-rec", "REC n", Status).tone(Danger)` clickable (R3#8–10); update chip = `EfBadge` `New`-style block with the inventoried text (`yellow` fill, `on_yellow`, `EfText::Chip`), clickable (R3#11).
Right: shortcut hint in `EfText::Label`, `ink_muted`, hover `ink`, clickable (R3#12).

### S3 Stage and chamber swap (R2, R3#2–3)

- The stage is `motion::swap("stage", chamber_key, dir, render, window, cx)` where `chamber_key` is the chamber's rank 0..4 and `render(key)` returns the entity element of that chamber if it is mounted.
- Direction: entering the hub → `SwapDir::None`; hub → chamber → `SwapDir::Vector(v)` with `v` = the launch vector the hub recorded (S5), or `SwapDir::None` if absent; chamber → chamber → `Forward` when the new rank is higher, else `Back`.
- R3#3 (yellow shutter hairline): **removed**.
- Overdrive only: for `dur::PAGE` after each swap, a canvas over the stage paints two horizontal 1 px lines at 33 % and 66 % of the height and two vertical at 33 % and 66 % of the width in `ring_line`, with opacity 0 → 0.392 (at 18 %) → 0.196 (at 70 %) → 0 driven by `motion::clock("stage-reg", chamber_seq, dur::PAGE, …)`.
- Theme toggle (MASTER 6.2, as built since Revision 4): the stage key is the rank alone. The chamber dips to opacity 0 over `dur::LEAVE` (`motion::presence("stage-theme-dip", ..)`), the tokens swap at the bottom of the dip, and it returns over `dur::ENTER`. A theme change asked for from Settings goes through the same path (`CorePilotGlobal::request_theme`, R4-CAPABILITIES.md 4.1 F).

### S4 Command palette (R4)

Mounted through `motion::swap("cmd-palette", open as u64, SwapDir::Up, …)` so it also leaves. `cmd_input` is created on first open and then kept for the life of the window (its text is cleared on each open); the lazy drop on close is removed.
- `EfScrim::new("cmd-scrim")` closing on click (R4#1).
- Card (R4#2): width 560, top 74, always the dark palette (`Ef::dark()`), built as an `EfMenu` frame: fill `surface`, 1 px `control_ring`, `yellow` strip 2 px × 50 % top-left (replaces R4#3), no shadow blur other than `0 6px 10px -2px shadow`.
- Header (R4#4–6): padding 8×14: the inventoried title (`CMD // …`) in `EfText::Label`, `on_dark_secondary`; right: `EfKeycap` with `CTRL+K · ESC`. 1 px bottom `line_soft`. (A separate `// CMD` crumb before the title was dropped: it doubled the title's own prefix.)
- Search (R4#7): `EfInput` with the inventoried placeholder, leading `Crosshair` icon, padding 10×12.
- List (R4#8–14): max height 340, scrolls. Row height 30, padding-x 14: 14 px icon (`on_dark_secondary`; selected `on_dark`), 9 gap, name `EfText::Tab` `on_dark` (selected: white), spacer, category `EfChip` `Code`, 6 gap, shortcut `EfKeycap` when present. Selected row: fill `surface_alt`, 3 px `yellow_line` left bar. Hover selects (unchanged). Empty state: the inventoried text in `EfText::Caption`, `on_dark_secondary`, padding-y 24, centered.
- Legend (R4#15–16): padding 6×14, 1 px top `line_soft`, both texts `EfText::Label`, `on_dark_secondary`.
- Entrance: card `motion::wipe(…, Top, dur::MENU_WIPE, 0)`; rows `enter_staggered(…, i, (0.0, 4.0), 0)`.
- Keyboard handling, filtering, the 24 commands and their effects: unchanged.

### S4 Revision B · a docked column, and the selection set large (2026-11-20)

The user on the palette as built: "空间感和张力好差" (no sense of space, no tension). Against their
rulebook (`endfield-ui` skill) it failed on: a centred box over the world (rules 1 and 3), every row
the same size (rule 7: the largest type was 1.5 × the smallest), selection as a left yellow bar
(listed as an AI-default pattern; the game turns the selected item into a yellow block with ink
text, rule 5), one flat plane (layout.md "三个平面"). Design mock: `.tmp/shots/palette/mock_v3.png`.

This revision **replaces** the card, header, list, legend and entrance lines of S4 above. What
stays: the palette is mounted through the swap `"cmd-palette"`, pinned to `Ef::dark()` (`dk`), its
scrim `cmd-scrim` closes on click, its focus trap, its input entity, the 24 commands, the filter,
every key (`↑` `↓` `Enter` `Esc`, `Ctrl+K`), hover selects, click runs, and the rule that the copy
leaving after a close is inert. Files: `shell/root_shell.rs` only.

**Stage.** The palette layer's real area (the shell's stage: below the bezel, above the footer),
width `W`, height `H`, logical px, origin top-left. Constants (new, in `root_shell.rs`):

| Name | Value | Meaning |
|---|---|---|
| `COL_W` | 432.0 | width of the column's plate |
| `COL_GUTTER` | 16.0 | how far the selected band reaches left of the plate |
| `COL_PAD` | 20.0 | plate's inner padding left and right |
| `COL_CUT` | 44.0 | 45° cut of the plate's bottom-left corner |
| `PALETTE_ROW_H` | 30.0 | row height (kept) |
| `ROW_GAP` | 2.0 | between rows of one section |
| `SECTION_HEAD_H` | 24.0 | section head height |
| `SECTION_GAP` | 12.0 | above every section head but the first |
| `FOOT_H` | 30.0 | the plate's status strip |
| `DETAIL_RIGHT` | 64.0 | gap between the detail block's right edge and the plate's left edge |
| `DETAIL_TOP` | 170.0 | top of the detail block |
| `DETAIL_MAX_W` | 460.0 | widest the detail block gets |
| `DETAIL_MIN_STAGE_W` | 940.0 | below this stage width the detail block, the slash and the leader are not mounted |

The one slope of the screen is the design system's wedge: `SLOPE = shape::WEDGE / WEDGE_ROW_H`
(12 / 42). `fn band_slant(row_h: f32) -> f32 { row_h * SLOPE }` (8.571 for 30).

**Swap and layer.** `motion::swap("cmd-palette", open as u64, SwapDir::Forward, ..)`: the layer
arrives from the right and leaves to it. The layer overscans the stage sideways instead of
vertically: `.absolute().top_0().bottom_0().left(px(-motion::TRAVEL)).right(px(-motion::TRAVEL))`;
inside the scrim (`.free()`), one box `.absolute().top_0().bottom_0().left(px(motion::TRAVEL)).right(px(motion::TRAVEL))`
is the stage; everything below is a child of it, in this paint order.

1. **Dim** `cmd-dim`: `.absolute().inset_0()`, fill `dk.shadow` (with the scrim's own 0.624 the world
   sits at about 0.74 dark). No pointer handling.
2. **Back plane** `cmd-back` (`.absolute().inset_0()`, clipped to the stage, no pointer handling),
   moved by `(-px * 10.0, -py * 6.0)` where `(px, py) = motion::parallax("cmd-parallax", window, cx)`:
   - the **slash** (only when `W >= DETAIL_MIN_STAGE_W`): two parallelograms leaning left as they go
     down, by `lean = H * SLOPE` over the full height. With `s0 = W - COL_W - 250.0`:
     A = `(s0, 0) (s0 + 96, 0) (s0 + 96 - lean, H) (s0 - lean, H)` in `dk.on_dark.opacity(0.039)`;
     B = the same shape 6 wide starting at `s0 + 110` in `dk.on_dark.opacity(0.102)`;
   - the **ghost word**: `ef_text(EfText::Ghost, "COMMAND", dk.on_dark.opacity(0.039), cx)`,
     `.absolute().left(px(-34.0)).bottom(px(-6.0))`, one line (`whitespace_nowrap`), cut by the stage.
3. **Detail block** `cmd-detail` (only when `W >= DETAIL_MIN_STAGE_W`): what is selected, set large
   and not boxed. `.absolute().top(px(DETAIL_TOP)).right(px(COL_W + DETAIL_RIGHT))`,
   `max_w(DETAIL_MAX_W)`, a column with every line right-aligned (`items_end`, text right), moved
   by `(-px * 4.0, -py * 3.0)`. From top to bottom:
   - crumb: `ef_text(EfText::Crumb, format!("// CMD / {cat_en}"), dk.on_dark_secondary, cx)`
     (`cat_en` of the entry: a real category code);
   - numeral row (`h_flex`, items at the bottom, gap 10, margin-top 14): a label in
     `EfText::Label`, `dk.on_dark_secondary`, then the numeral in `EfText::Numeral`, `dk.on_dark`.
     With a shortcut `Ctrl+N`: label `CTRL +`, numeral `N` (the text after the `+`). Without:
     label `INDEX / {matches.len():02}`, numeral the 1-based place of the entry in `matches`, two
     digits. `fn hero_numeral(shortcut: Option<&str>, place: usize, total: usize) -> (String, String)`
     returns (label, numeral);
   - title: the command's name (`tf(lang, zh, en)`) in `EfText::ChamberTitle`, `dk.on_dark`,
     margin-top 10, at most two lines (`line_clamp(2)`), right-aligned;
   - sub (Chinese UI only): the entry's `en` in `EfText::Label`, `dk.on_dark_secondary`,
     margin-top 8, one line, truncated;
   - rule (margin-top 14): 330 wide, 1 high, `dk.on_dark.opacity(0.349)`, with a 6 × 6 disc in
     `dk.on_dark` centred on its left end. Its bounds are written, in prepaint, into a cell the
     leader reads (below);
   - action row (`h_flex`, items centred, margin-top 14, justified to the end):
     `EfKeycap::new("ENTER")`, 8, `ef_text(EfText::Caption, tf(lang, "执行", "RUN"), dk.on_dark_secondary, cx)`,
     18, `EfTagPair::new(tf(lang, "类别", "CAT"), tf(lang, cat_zh, cat_en))`;
   - behind all of it (painted first): the entry's own icon,
     `endfield_icon(icon, 150.0, dk.on_dark.opacity(0.102))`, `.absolute().top(px(6.0)).right(px(0.0))`.
   The block is the content of `motion::swap("cmd-detail-swap", kind as u64, SwapDir::None, ..)`
   (the old value fades as the new one rises 14 px), and on open the whole block is wrapped in
   `motion::flicker(.., "cmd-detail-on", 2, 160, cx)`.
   **No match**: label `INDEX / 00`, numeral `00`, title `tf(lang, "未找到匹配命令", "No matching commands")`,
   no sub, no action row, no icon; swap key `u64::MAX`.
4. **Column** `cmd-col`: `.absolute().top_0().bottom_0().right_0().w(px(COL_W + COL_GUTTER))`.
   - back plate (thickness; painted first): the plate's shape moved by `(-12, +12)`, fill
     `dk.on_yellow.opacity(0.392)`, entering with `motion::enter(.., "cmd-backplate-in", (20.0, 0.0), 60, cx)`;
   - plate: over the column less its left `COL_GUTTER`: `shape::paint_chamfer(bounds, COL_CUT, Cut { bl: true, ..Cut::NONE }, dk.surface)`,
     a 1 px `dk.line_soft` line down its left edge from the top to `COL_CUT` above the bottom, and
     the foot: the quad `(x0 + COL_CUT - FOOT_H, y1 - FOOT_H) (x1, y1 - FOOT_H) (x1, y1) (x0 + COL_CUT, y1)`
     in `dk.band` (`x0`, `x1`, `y1` = the plate's left, right, bottom). The plate's element
     `.occlude()`s (it is what keeps a click on the column from closing the palette);
   - content, a column over the whole `cmd-col` (so a row can reach into the gutter). With
     `inset = COL_GUTTER + COL_PAD`:
     - header: height 20, margin-top 14, margin-left `inset`, margin-right `COL_PAD`, items centred,
       space between: left `ef_text(EfText::Crumb, "// CMD", dk.on_dark_secondary, cx)` then, 6 apart,
       `ef_text(EfText::LabelCjk, "快速命令面板", ..)` (English UI: one crumb `// CMD / COMMAND PALETTE`);
       right `EfKeycap::new("ESC")`;
     - search: margin-top 6, same side margins: `EfInput::new("cmd-input", input)` with the
       inventoried placeholder, `.leading(EndfieldIcon::Crosshair)`, `.dark(true)`, `.cleanable(true)`;
     - list `cmd-palette-list`: margin-top 14, `flex_1`, `min_h_0`, `overflow_y_scroll`,
       `.track_scroll(&self.cmd_scroll)` (new field `cmd_scroll: ScrollHandle`), padding-bottom 12.
       Its children are, for each section that has a match, one head then its rows;
     - foot content: height `FOOT_H`, margin-left `COL_GUTTER + COL_CUT + 8.0`, margin-right 62,
       items centred: `ef_text(EfText::Counter, format!("{:02}", COMMAND_PALETTE_ITEMS.len()), dk.on_dark, cx)`,
       8, `ef_text(EfText::Label, "COMMANDS", dk.on_dark_secondary, cx)`, a spacer, the inventoried
       legend R4#15 in `EfText::LabelCjk` (English: `EfText::Label`), `dk.on_dark_secondary`. Over
       the foot's last 48 px: `shape::paint_hatch(.., dk.on_dark.opacity(0.196))`, the screen's one
       texture.
5. **Leader** `cmd-leader` (only when `W >= DETAIL_MIN_STAGE_W` and something matches): a canvas
   over the stage, painted last, with no pointer handling. At paint time it takes the selected
   row's bounds from `self.cmd_scroll.bounds_for_item(child)` and the list's from
   `self.cmd_scroll.bounds()`; it draws nothing when there is no such child or the row's middle is
   outside the list. Otherwise, with `r` = the rule's bounds, `x_tip` = the row's left,
   `y_row` = the row's middle, `x_j = r.right + 22`: the polyline
   `(x_tip, y_row) → (x_j, y_row) → (x_j, r.middle) → (r.right, r.middle)` through
   `shape::paint_ortho_progress(.., 1.0, fraction, dk.on_dark.opacity(0.5))` with
   `fraction = motion::clock("cmd-leader", kind as u64, dur::SELECT, ..) / (dur::SELECT in seconds)`
   (the line runs from the row to the block each time the selection changes), and a 6 × 6 disc in
   `dk.yellow` centred on `(x_j, r.middle)` once `fraction` is 1.
6. `ParallaxTracker::new("cmd-parallax")` (it mounts nothing outside Overdrive).

**Sections.** `enum PaletteSection { Navigate, Actions, Toggles }`,
`fn section_of(kind: CommandKind) -> PaletteSection`: the 13 `Nav*` kinds are `Navigate`;
`ActionOneClickOptimize`, `ActionTrimRam`, `ActionPurgeStandby`, `ActionCleanTemp`, `ActionFlushDns`
and the three `ActionPower*` are `Actions`; the three `ActionToggle*` are `Toggles`. Titles:
`导航` / `NAVIGATE`, `动作` / `ACTIONS`, `开关` / `TOGGLES`.
`fn section_runs(matches: &[usize]) -> Vec<(PaletteSection, usize, usize)>` (section, first place
in `matches`, count), in order, sections without a match left out. `fn list_child(matches: &[usize], place: usize) -> usize`
is the index, among the list's children, of the row at `place` (heads count).

- Head: height `SECTION_HEAD_H`, margin-top `SECTION_GAP` (0 for the first), margin-left
  `COL_GUTTER + COL_PAD`, margin-right `COL_PAD`, items centred, gap 8:
  `ef_text(EfText::Label, "//", s, cx)`, the Chinese title in `EfText::LabelCjk` (Chinese UI only),
  the English title in `EfText::Label`, a 1 px `dk.line_soft` line taking the free width, the count
  `{n:02}` in `EfText::Counter`; `s = dk.on_dark_secondary` for all four texts.
- Row (`PaletteRow`): height `PALETTE_ROW_H`, margin-bottom `ROW_GAP`, the full width of `cmd-col`.
  `fill_t = motion::toward(("cmd-sel", key), selected, dur::HOVER_COLOR, ..)`,
  `bar_t = motion::toward(("cmd-sel-bar", key), selected, dur::SELECT_BAR, ..)` as today.
  - strip (always): from `COL_GUTTER + COL_PAD - 6` to `COL_PAD - 6` from the right, full height,
    `dk.surface_alt.opacity(0.5)`;
  - band (when `fill_t > 0`): the quad `(x0, h) (x0 + band_slant(h), 0) (w, 0) (w, h)` with
    `x0 = COL_GUTTER * (1.0 - bar_t)`, in `dk.yellow` at opacity `fill_t`: selected, the row is a
    yellow blade whose slanted tip reaches `COL_GUTTER` out of the plate;
  - content (items centred, padding-left `COL_GUTTER + COL_PAD + 4`, padding-right `COL_PAD + 4`,
    gap 10): the 14 px icon (`mix(dk.on_dark_secondary, dk.on_yellow, fill_t)`), the name in
    `EfText::Tab` (`mix(dk.on_dark, dk.on_yellow, fill_t)`, truncated), a spacer,
    `EfKeycap::new(shortcut)` when there is one, then the category (`tf(lang, cat_zh, cat_en)`) in
    `EfText::LabelCjk` (English UI: `EfText::Label`), right-aligned in a box 64 wide,
    `mix(dk.on_dark_secondary, dk.on_yellow.opacity(0.698), fill_t)`. No `EfChip`.
  - entrance: `motion::enter_staggered(row, ("cmd-row-in", key), ix, (10.0, 0.0), 0, cx)`.

**Scrolling.** Whenever the selection moves by a key (`↑`, `↓`) or because the query changed, the
shell calls `self.cmd_scroll.scroll_to_item(list_child(&self.cmd_matches, self.cmd_selected_ix))`.
A selection made by hovering does not scroll.

**Removed**: the card (border, shadow, 2 px yellow strip), `PALETTE_TOP`, the 340 px list height, the
card's `motion::wipe`, the 3 px selection bar, the per-row category chip, the legend's `CTRL+1..6`
(R4#16: each row shows its own key).

**Tests** (pure functions): `section_of` gives 13 / 8 / 3 over `COMMAND_PALETTE_ITEMS`;
`section_runs` for all 24 matches is `[(Navigate, 0, 13), (Actions, 13, 8), (Toggles, 21, 3)]` and
for the matches `[1, 14, 22]` is one run of length 1 per section; `list_child` for those two cases
(place 0 → 1; place 13 → 15; place 21 → 24; and 0 → 1, 1 → 3, 2 → 5); `band_slant(30.0)` is
8.571 ± 0.001 and `band_slant(42.0)` is `shape::WEDGE`; `hero_numeral(Some("Ctrl+2"), 2, 24)` is
`("CTRL +", "2")` and `hero_numeral(None, 8, 24)` is `("INDEX / 24", "08")`.

**Cost.** Nothing here runs while the palette is closed. Open and at rest it requests no frame;
parallax (Overdrive only) and the leader's clock request frames only while they move.

### S4 Revision C · the selection is a ceramic hologram (2026-11-20)

The user on the Revision B mock: "选中最好叠加一个全息层 整体更有空间感 透视感和张力", then on a
first wireframe leaf: "你这全息在哪了" (nothing holographic on the selected row itself) and
"全息得有白瓷半透明悬浮质感啊", with a reference picture of floating ceramic tiles (the same
language as this app's hub tiles): a **translucent** light face with a bright rim, **rounded**
corners, and a **backing plate** one size larger, offset behind it, with its own faint rim. So the
hologram is white ceramic, translucent, floating, and it starts on the selected row:

- the **key**: a ceramic plate that floats over the selected row, larger at its left end (nearer),
  reaching out of the column, with a yellow lip under it (the app's "selected" underline);
- the **leaf**: a ceramic sheet hinged beside the column and swung 40° back into the world, drawn
  with the **hub's own camera** (the rulebook's motion.md: perspective is one scene), denser at the
  hinge, thinning with distance while its rim stays bright; it carries the detail text in ink;
- the **fan**: the beam between the two.

No blur, no shadow, no glow: thickness is the backing plate, floating is its offset. Mocks:
`.tmp/shots/palette/mock_v6.png` (row 2 selected), `mock_v6_key.png` (the key, enlarged).
File: `shell/root_shell.rs` only. It builds on Revision B as built and **replaces** the parts of it
named in C6.

Colours (all from `dk = Ef::dark()`): `plate` (`#E7E7E7`), `plate_ink` (`#323232`),
`plate_ink_secondary` (`#666666`), `plate_icon` (`#313131`), `yellow`; "white" below is
`dk.capsule_hover` (`#FFFFFF`), bound once as `let white = dk.capsule_hover;`.

**C1. Camera.** The hub's (game data: 40° vertical field of view, principal point at the stage
centre). For a stage `W × H`: `d = (H / 2) / tan(20°)`. A world point `(x, y, z)` in stage px,
`z` growing away from the viewer, is first tilted about the stage centre by the pointer, then
projected:

```rust
struct HoloCam { w: f32, h: f32, yaw: f32, pitch: f32 }   // radians
impl HoloCam {
    fn project(&self, p: [f32; 3]) -> (f32, f32) {
        let d = self.h * 0.5 / (20.0_f32.to_radians()).tan();
        let (x, y, z) = (p[0] - self.w * 0.5, p[1] - self.h * 0.5, p[2]);
        let x1 = x * self.yaw.cos() + z * self.yaw.sin();
        let z1 = -x * self.yaw.sin() + z * self.yaw.cos();
        let y2 = y * self.pitch.cos() - z1 * self.pitch.sin();
        let z2 = y * self.pitch.sin() + z1 * self.pitch.cos();
        let k = d / (d + z2).max(1.0);
        (self.w * 0.5 + x1 * k, self.h * 0.5 + y2 * k)
    }
}
```

`yaw = px * 3°`, `pitch = py * 2°` with `(px, py) = motion::parallax("cmd-parallax", window, cx)`
(both 0 outside Overdrive). The result is in stage px; a canvas adds its own bounds' origin.

**C2. Constants and helpers** (new, in `root_shell.rs`; `SLOPE` is Revision B's):

| Name | Value | Meaning |
|---|---|---|
| `COL_GUTTER` | **36.0** (was 16.0) | the list reaches this far left of the plate, so its clip holds the key |
| `LIST_PAD` | 12.0 | the list's padding, top and bottom (its clip must hold the key's overhang) |
| `KEY_OUT` | 30.0 | how far the key's left end reaches out of the plate |
| `KEY_OVER` | 12.0 | how far the key runs past the list's right edge (its right corners are cut off by the clip) |
| `KEY_HR` | 34.0 | the key's height at its right end |
| `KEY_HL` | 44.0 | the key's height at its left end |
| `KEY_LIFT` | 4.0 | how far the key floats above its row's middle |
| `KEY_R` | 5.0 | the key's corner radius |
| `KEY_BACK` | (6.0, 5.0) | offset of the key's backing plate, right and down |
| `KEY_LIP` | 3.0 | height of the yellow lip under the key |
| `HOLO_HINGE` | 86.0 | the leaf's hinge is this far left of the plate's left edge |
| `HOLO_H` | 410.0 | the leaf's height |
| `HOLO_W` | 860.0 | its true width (before perspective) |
| `HOLO_YAW` | 40° | how far it is swung back when open |
| `HOLO_R` | 14.0 | the leaf's corner radius (in its own plane) |
| `HOLO_BACK` | 22.0 | the leaf's backing lies this far behind the face |
| `HOLO_GROW` | 8.0 | the backing is this much larger on every side |
| `HOLO_DROP` | 6.0 | and this much lower |
| `DETAIL_MAX_W` | **420.0** (was 460.0) | widest the detail block gets |

`DETAIL_RIGHT` and `DETAIL_TOP` are removed.

- `fn round_poly(points: &[(f32, f32)], r: f32) -> Vec<(f32, f32)>`: every corner of a convex
  polygon replaced by a quadratic curve. For the corner `p1` between `p0` and `p2`:
  `a = p1 + (p0 - p1) * t0`, `b = p1 + (p2 - p1) * t2` with `t = min(r, len / 2) / len` of each
  side; then the seven points `(1 - s)² a + 2 s (1 - s) p1 + s² b` for `s = 0, 1/6, …, 1`. The
  result has 7 points per corner, in the polygon's order.
- `fn poly_path(points: &[(f32, f32)]) -> Option<Path<Pixels>>`: the filled polygon
  (`PathBuilder::fill()`); `None` under three points or with a non-finite one.
- `fn poly_stroke(points: &[(f32, f32)], width: f32) -> Option<Path<Pixels>>`: its closed outline
  (`PathBuilder::stroke(px(width))`, closed); `None` on the same inputs.
- `fn line_quad(a: (f32, f32), b: (f32, f32), width: f32) -> Option<[(f32, f32); 4]>`: the four
  corners of a thin quad, half the width to each side of the segment; `None` for a segment shorter
  than 0.01 or non-finite input.

**C3. The key.** One plate for the whole list: it glides from row to row.

- Where the row is. `fn row_top(matches: &[usize], place: usize) -> f32`: the distance from the top
  of the list's content (below its padding) to the top of the row at `place`, from Revision B's
  sizes: walking `section_runs(matches)` in order, every run adds `SECTION_GAP` (not the first) and
  `SECTION_HEAD_H`, then `PALETTE_ROW_H + ROW_GAP` for every row of it that comes before `place`.
  (All 24 matching: place 0 → 24.0, 12 → 408.0, 13 → 476.0, 21 → 768.0.)
- Amounts, computed in `PaletteStage`'s render (C6): `key_y = motion::slide("cmd-key-y", row_top(..), dur::SELECT_BAR, window, cx)`;
  `a` = the key's pop on opening (C5); `(px, py)` = the parallax of C1.
- Shape. `fn key_quad(x0: f32, w: f32, yc: f32, a: f32) -> [(f32, f32); 4]` for a box that starts
  at `x0`, is `w` wide and has its middle at `yc`:
  `hl = PALETTE_ROW_H + (KEY_HL - PALETTE_ROW_H) * a`, `hr = PALETTE_ROW_H + (KEY_HR - PALETTE_ROW_H) * a`,
  `xl = x0 + COL_GUTTER - KEY_OUT * a`, `xr = x0 + w + KEY_OVER`; corners in this order: top-left
  `(xl + hl * SLOPE, yc - hl / 2)`, top-right `(xr, yc - hr / 2)`, bottom-right `(xr, yc + hr / 2)`,
  bottom-left `(xl, yc + hl / 2)`. The left end is taller (it is nearer) and slanted by the screen's
  one slope.
- Element `cmd-key`: the **last child of the list** `cmd-palette-list`, mounted while something
  matches: `.absolute().left_0().right_0().top(px(LIST_PAD + key_y - KEY_LIFT * a)).h(px(PALETTE_ROW_H)).opacity(a)`.
  It has no id, no handler and does not occlude: hover and click reach the row under it. It scrolls
  with the list and is cut by the list's clip like any row. Children:
  1. a canvas (`.absolute().inset_0()`) painting, with `q = key_quad(b.left, b.width, b.center.y, a)`
     for its bounds `b`, in this order and with nothing else between the paths:
     - backing: `q` grown by 2 at its left, top and bottom (top-left `(-2, -2)`, top-right
       `(0, -2)`, bottom-right `(0, +2)`, bottom-left `(-2, +2)`), moved by
       `(KEY_BACK.0 + px * 3.0, KEY_BACK.1 + py * 2.0)`, rounded with `KEY_R + 2.0`: filled
       `white.opacity(0.392)`, then its outline 1.0 wide in `white.opacity(0.392)`;
     - lip: the quad `(q[3].0 + KEY_R, q[3].1)`, `q[2]`, `(q[2].0, q[2].1 + KEY_LIP)`,
       `(q[3].0 + KEY_R + KEY_LIP * SLOPE, q[3].1 + KEY_LIP)`, `dk.yellow`;
     - face: `round_poly(q, KEY_R)` filled
       `linear_gradient(180., linear_color_stop(dk.plate.opacity(0.961), 0.), linear_color_stop(dk.plate.opacity(0.784), 1.))`
       (brighter at the top), then its outline 1.3 wide in `white.opacity(0.784)`.
  2. content, laid out exactly like a row's content (Revision B: items centred, padding-left
     `COL_GUTTER + COL_PAD + 4`, padding-right `COL_PAD + 4`, gap 10, full size): the 14 px icon in
     `dk.plate_icon`, the name in `EfText::Section`, `dk.plate_ink`, truncated; a spacer;
     `EfKeycap::new(shortcut)` when there is one; the category (`tf(lang, cat_zh, cat_en)`) in
     `EfText::LabelCjk` (English UI: `EfText::Label`), `dk.plate_ink_secondary`, right-aligned in a
     box 64 wide when the entry has a shortcut (its keycap then stays in the column of the rows'
     keycaps) and as wide as its own text when it has none (the longest names, which have no
     shortcut, need that room at this size; only the name may shrink).
     It shows the selected command at once (the plate glides, the text does not cross-fade).
- The row under it. Revision B's band is gone: a row is its strip and its content, in fixed colours
  (icon `dk.on_dark_secondary`, name `dk.on_dark`, category `dk.on_dark_secondary`); the
  **selected** row mounts its strip only (its content is on the key). `fill_t`, `bar_t`, the band
  quad and every `mix` toward `dk.on_yellow` are removed.

**C4. The leaf and the fan.** Mounted when `W >= DETAIL_MIN_STAGE_W`. Hinge at
`x_h = W - COL_W - HOLO_HINGE`; `y0 = (H * 0.5 - 285.0).max(24.0)`, `y1 = y0 + HOLO_H` (the leaf
sits a little above eye level, so its top edge falls steeply and its bottom edge rises gently).
With the swing `θ`:

```rust
fn leaf_point(x_h: f32, theta: f32, u: f32, y: f32, dz: f32) -> [f32; 3] {
    [x_h - u * theta.cos() + dz * theta.sin(), y, u * theta.sin() + dz * theta.cos()]
}
```

(`u` = distance from the hinge along the leaf, `dz` = distance behind the leaf along its normal.)
A **sheet** is a rounded rectangle in the leaf's own plane, projected point by point:
`sheet(u0, u1, ya, yb, r, dz)` = `round_poly(&[(u1, ya), (u0, ya), (u0, yb), (u1, yb)], r)` (in
`(u, y)`), each point through `cam.project(leaf_point(x_h, θ, u, y, dz))`. `L(u, y)` below is one
such point with `dz = 0`.

One canvas `cmd-holo` over the stage (`.absolute().inset_0()`, no pointer handling), wrapped in
`div().absolute().inset_0().opacity(p)` (`p` = the swing's progress, C5), painted **after the back
plane and before the detail block**. Paths first, one after another with nothing between them (one
batch for the renderer), then the quads:

1. **Backing**: `sheet(-G, HOLO_W + G, y0 - G + HOLO_DROP, y1 + G + HOLO_DROP, HOLO_R + 4.0, HOLO_BACK)`
   with `G = HOLO_GROW`: filled
   `linear_gradient(90., linear_color_stop(white.opacity(0.102), 0.), linear_color_stop(white.opacity(0.392), 0.6))`,
   then its outline 1.0 wide in `white.opacity(0.392)`.
2. **Face**: `sheet(0, HOLO_W, y0, y1, HOLO_R, 0)`: filled
   `linear_gradient(90., linear_color_stop(dk.plate.opacity(0.349), 0.), linear_color_stop(dk.plate.opacity(0.784), 0.5))`
   (the gradient runs over the path's own bounding box from its left, the far end, to its right,
   the hinge; from half-way on it has the density the text needs), then its outline 1.3 wide in
   `white.opacity(0.784)` (the rim does not thin: far away the sheet is mostly its rim).
3. **Inner rim**: the outline of `sheet(6, HOLO_W - 6, y0 + 6, y1 - 6, HOLO_R - 5.0, 0)`, 1.0 wide,
   `white.opacity(0.251)` (the double line of a ceramic tile).
4. **Fan** (only while the key is in view, below): with `k = key_quad(..)` of the key as it is on
   screen this frame: the polygon `L(0, y0 + HOLO_R)`, `k[0]`, `k[3]`, `L(0, y1 - HOLO_R)` filled
   `linear_gradient(90., linear_color_stop(white.opacity(0.039), 0.), linear_color_stop(white.opacity(0.196), 1.))`,
   and its two long sides `k[0] → L(0, y0 + HOLO_R)` and `k[3] → L(0, y1 - HOLO_R)` as thin quads
   (`line_quad`), 1.0 wide, `white.opacity(0.392)`.
5. **Ladder** (quads; only while something matches): one tick per match. With `n = matches.len()`,
   `fn ladder_u(i: f32, n: usize) -> f32 { 40.0 + (HOLO_W - 80.0) * (i + 0.5) / n.max(1) as f32 }`:
   for `i` in `0..n` a tick from `L(u, y1 - 22)` to `L(u, y1 - 14)`, 1 px wide,
   `dk.plate_ink.opacity(0.4)`; then the long tick at
   `u = ladder_u(ladder, n)` from `L(u, y1 - 38)` to `L(u, y1 - 14)`, 2.4 wide,
   `dk.plate_ink.opacity(0.961)`, where
   `ladder = motion::slide("cmd-ladder", place as f32, dur::SELECT, window, cx)` (read in the
   render, C6). A tick is the quad spanning its two projected ends (they share their `x` when the
   pointer does not tilt the stage; use the upper end's `x`).

**The key on screen** (for the fan; read in the canvas's paint, when this frame's layout is known):
`list = self.cmd_scroll.bounds()`, `off = self.cmd_scroll.offset().y`; the key's box has its left at
`list.left`, its width `list.width` and its middle at
`list.top + LIST_PAD + key_y + off - KEY_LIFT * a + PALETTE_ROW_H / 2`; `key_quad` of that box
(window px, as everything a canvas paints). The key is **in view** when that middle lies inside
`list.top ..= list.bottom` and something matches.

**The detail block on the leaf** (Revision B's `cmd-detail`, changed):
- place: `.absolute().top(px(y0 + 42.0)).right(px(COL_W + HOLO_HINGE + 38.0))`, `max_w(DETAIL_MAX_W)`;
  still right-aligned, still moved by `(-px * 4.0, -py * 3.0)`, still the content of
  `motion::swap("cmd-detail-swap", kind as u64, SwapDir::None, ..)`;
- ink: crumb, numeral label, sub and the `执行` caption in `dk.plate_ink_secondary`; numeral and
  title in `dk.plate_ink`; the rule `dk.plate_ink.opacity(0.4)` with its disc in `dk.plate_ink`;
- the numeral's label loses the total: `fn hero_numeral(shortcut: Option<&str>, place: usize) -> (String, String)`
  gives `("CTRL +", "N")` or `("INDEX", "{place:02}")` (no match: `("INDEX", "00")`);
- the icon watermark is removed; `motion::flicker(.., "cmd-detail-on", ..)` is replaced by C5's
  `detail_on` as the block's opacity.
- The ladder's reading (new; only while something matches): `.absolute().top(px(y1 - 60.0))`, the
  same `right`, an `h_flex` with gap 6, items centred, opacity `detail_on`:
  `ef_text(EfText::Counter, format!("{:02}", place + 1), dk.plate_ink, cx)` then
  `ef_text(EfText::Label, format!("/ {:02}", n), dk.plate_ink_secondary, cx)`.

Text on the leaf is upright (the framework cannot shear text). It sits near eye level, where a
plane turned about a vertical axis keeps its horizontals nearly level, so it reads as lying on the
sheet while the sheet's edges carry the perspective.

**C5. Motion.** `t = motion::clock("cmd-holo-open", 0, 420, window, cx)` (seconds since the palette
mounted), `E = CubicBezier::STANDARD`:
- key pop `a = motion::seg(t, 0.06, 0.26, E)`: the plate rises out of its row (C3 takes `a`);
- leaf swing `p = motion::seg(t, 0.12, 0.42, E)`, `θ = 90° + (HOLO_YAW - 90°) * p`: from edge-on to
  open, fading in by the same `p`;
- detail `detail_on = motion::flick(t, 0.30, 2)`: the ink powers on with two blinks once the sheet
  is under it;
- **retarget**: the key glides (`dur::SELECT_BAR`), the fan follows it, the long tick slides
  (`dur::SELECT`), the detail swaps as in Revision B. The leaf itself stays still (a white sheet
  must not blink);
- **pointer** (Overdrive): C1's tilt for the leaf, the key's backing shift of C3;
- closing: the layer's swap, as in Revision B;
- with motion off (`clock` returns its total, `slide` its target) everything is open and steady.

**C6. What changes in Revision B.**
- `COL_GUTTER` is 36.0; the list gets `margin-top 2` and `padding-top LIST_PAD` (was margin-top 14;
  the first head stays where it was) and `padding-bottom LIST_PAD`.
- Rows: C3's last item (no band, the selected row without content).
- Item 5, the **leader**, is removed with the rule's bounds cell and the yellow joint disc.
- The detail block: C4. Paint order of the stage: dim, back plane, **holo**, detail block and the
  ladder's reading, column (the key is inside its list), parallax tracker.
- Everything else of Revision B stays, as built. Accepted readings of the build: the stage is the
  `RenderOnce` `PaletteStage`, and every keyed amount of this chapter (`motion::clock`,
  `motion::slide`, `motion::parallax`) is read there, in the scope its `ParallaxTracker` lives in,
  and handed down; with no match the crumb is `// CMD`; the leaving layer moves the way
  `SwapDir::Forward` moves it; `open_command_palette` resets `cmd_scroll` to the top.
- With no match: no key, no fan, no ladder and no reading; the leaf stays, with the detail block's
  no-match form in ink.

**Tests** (pure): `HoloCam::project` maps a point with `z = 0` to itself when yaw and pitch are 0,
and halves a point's offset from the centre at `z = d`; `leaf_point(500, 90°, u, y, dz)` is
`[500 + dz, y, u]` and `leaf_point(500, 0, u, y, dz)` is `[500 - u, y, dz]` (± 0.001); for
`W = 1346, H = 789`, `θ = 40°`, no tilt, the far edge is shorter than the hinge edge and lies left
of the hinge; `row_top` for all 24 matches (0 → 24, 12 → 408, 13 → 476, 21 → 768) and for the
matches `[1, 14, 22]` (0 → 24, 1 → 92, 2 → 160); `key_quad(100, 468, 50, 1.0)` is
`[(118.571, 28), (580, 33), (580, 67), (106, 72)]` and `key_quad(100, 468, 50, 0.0)` is
`[(144.571, 35), (580, 35), (580, 65), (136, 65)]` (± 0.001); `round_poly` of the square
`(0,0) (10,0) (10,10) (0,10)` with `r = 2` has 28 points, all inside the square, its first corner
running from `(0, 2)` to `(2, 0)`, and with `r = 0` every point is a corner of the square;
`ladder_u(0.0, 24)` is 56.25 and `ladder_u(23.0, 24)` is 803.75; `line_quad((0, 0), (10, 0), 2)` is
`[(0, -1), (10, -1), (10, 1), (0, 1)]` in some rotation of that order, and a zero-length segment
gives `None`; `poly_path` and `poly_stroke` of two points are `None`; `hero_numeral(Some("Ctrl+2"), 2)`
is `("CTRL +", "2")` and `hero_numeral(None, 8)` is `("INDEX", "08")` (this replaces Revision B's
test of it).

**Cost.** Two path batches (9 paths in `cmd-holo`, 5 in the key's canvas, each a few dozen
vertices) and about 25 quads, painted only when the shell renders: on a selection change (140 to
200 ms), during the 420 ms opening, and while the pointer moves in Overdrive. Open and at rest: no
frame.

**C7. Corrections after the first capture** (`.tmp/shots/palette/revc_open.png`, 2026-11-20). The
build matches the mock; three things change:

- With the first row of a section selected, the key's overhang covers the lower half of the
  section head's text. A head gains `margin-bottom HEAD_GAP` (`HEAD_GAP = 8.0`, new constant), and
  `row_top` adds `HEAD_GAP` after every `SECTION_HEAD_H`. Its test becomes: all 24 matching,
  0 → 32, 12 → 416, 13 → 492, 21 → 792; the matches `[1, 14, 22]`, 0 → 32, 1 → 108, 2 → 184.
- The ladder's reading moves with the detail block: `top(px(y1 - 60.0 - py * 3.0))` and
  `right(px(COL_W + HOLO_HINGE + 38.0 + px * 4.0))`.
- One source for the footer's height: `render_footer` uses `SHELL_FOOTER_H` where it has the
  literal `24.0`.

Accepted as built: the stage height in render is the viewport's height less the bezel and
`SHELL_FOOTER_H`; the slides `cmd-key-y` and `cmd-ladder` are read only while something matches
(after a spell with no match the key appears on its row without a glide); `poly_stroke` has
exactly `poly_path`'s `None` cases; `cmd-holo` paints 8 paths.

### S5 `app_model.rs`

- `CorePilotGlobal` gains `pub launch_vector: Option<(f32, f32)>` (initialised `None` in `main.rs`), with `pub fn set_launch_vector(cx: &mut App, v: (f32, f32))` and `pub fn take_launch_vector(cx: &mut App) -> Option<(f32, f32)>`. The hub sets it immediately before navigating; `RootShell::navigate_to` takes it when leaving the hub.
- Labels, enums, `parse_legacy_tab`, theme sync: unchanged.

### S6 Toasts

Shell-level notifications (inventory `root_shell.md` section 5, N-numbered toasts) render as `EfToast` stacked from top 16, right 16 with 8 gap, newest on top, each removed after `dur::TOAST_HOLD` through a keyed `swap`.
