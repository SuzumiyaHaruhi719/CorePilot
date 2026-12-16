# Storage Topography

Family "map and survey": a contour stage, the terrain model or the treemap as the off-center
protagonist, volumes and details docked to the edges.
Global rules: `00-global-shell.md` section G. Inventories: `storage_topo_a.md` (rows written
`a:R1#5`) and `storage_topo_b.md` (rows written `b:R3#14`). Source: `views/storage_topo.rs`.

Primary action: landing state **a:R2#27** (start scan). The workspace state has no primary action.

## T. Scaffold

```
EfStage(Contour).ghost("STORAGE")                                   (replaces a:R1#1, b:R1#2, b:R1#15)
└ v_flex padding 16 24 16 24        (padding 8 on every side while maximized)
  ├ header slot: a clipped box of height motion::expand("stor-header-h", !maximized, 81.0)
  │   EfChamberHeader("storage-header", a:R1#5 title)
  │     .crumbs(["COREPILOT", "STORAGE", "VOLUMES"])                  landing
  │     .crumbs(["COREPILOT", "STORAGE", active tab root such as "C:"]) workspace
  │     .code("STO-03").subtitle("STORAGE TOPOGRAPHY")  (a:R1#4)
  │     .counter(a:R1#6 text "{:02} VOLS").epoch(activation)
  │     .action(a:R3#1 as EfButton::new("stor-add-disk", …, Secondary).size(Small).icon(Plus))   workspace only
  └ body: motion::swap("stor-state", 0 landing / 1 workspace, Forward to workspace else Back, …)
```
**Removed**: a:R1#3 is kept (see T1); a:R1#4–7 move into the header; b:R1#1 keeps only its focus and key handlers.

---

## T1. Landing (a:R1, a:R2)

Body: `h_flex` gap 16.

**Left stage** (flex 1, min width 0, relative)
- Terrain canvas (a:R1#2): the painter `paint_storage_terrain_3d` stays with all springs, hit regions, focus, hover and double-click behaviour. Sprites unchanged. Colors by role:
  | Painter part | Color |
  |---|---|
  | corner crosshairs, cardinal ticks | `ring_line` |
  | survey plane grid / axis lines | `grid_minor` / `grid_major` |
  | survey zone polygon under the focused tower | fill `yellow_tint`, hatch `ring_line`, no outline |
  | plinth rings | `ring_line`; the focused tower's ring `yellow_line` |
  | leaders | 2 px square dots every 6 px in `ring_line`; anchor = 5 px square, `yellow` when focused, else `ink_secondary` |
  | callout tag | fill `band`, a 2 px left bar (`yellow` focused, `tick` otherwise), no outline; line 1 `EfText::Tab` in `on_dark`; line 2 `EfText::Label` in `on_dark_secondary`; a usage value at or above 90 % in `danger` |
- `EfMicroTag::new("NTFS $MFT")` at top 0, left 0 (a:R1#3).
- Loading (a:R1#8, a:O5), centered in the stage: `EfProgress::new("stor-probe", 0.0, Indeterminate)` 160 px wide, 8 gap, the inventoried text in `EfText::Caption`, `ink_secondary`. No panel.
- Volume dock (absolute bottom 0, left 0, right 0; `v_flex` gap 8; keeps the existing mouse-down stop):
  - Head row (`h_flex`, items centered, gap 12): a:R1#9 in `EfText::LabelCjk`, `ink_secondary`; spacer; a:R1#10 in `EfText::Caption`, `ink_body`; a:R1#11 as `EfButton` `Text` `Small` (only while a multi-selection exists).
  - Chips (a:R1#12–18): `h_flex`, wraps, gap 6; each volume is a box 216 px wide holding
    `EfDataBand::new(id, "{letter} {label}").bar(danger when usage ≥ 90 %, else ef.hue(EfHue::Disk)).value(a:R1#17 text).meter(usage fraction).trailing(EfCheckbox::new(id, checked)).selected(is focused).on_click(existing focus handler).index(i)`.
    The checkbox keeps the a:R1#14 handler. **Removed**: a:R1#13, a:R1#18 (the meter replaces it).

**Right column** (width 420, `v_flex` gap 10, vertically centered)
- a:R1#19: `EfHazardBanner::new("stor-vol-err", text).tone(Danger)`.
- Inspector (a:R2): `EfPanel::new().title(a:R2#8 text).code(a:R2#3 text)`; body = `motion::swap("stor-inspector", focused volume index, SwapDir::Up, …)`, `v_flex` gap 12:
  1. Row, items end: `EfNumeral::new(a:R2#12).unit(a:R2#13).label(a:R2#11).underline(true)`; spacer; `EfStat::new(a:R2#14, a:R2#15).unit("%")` with tone `Danger` when the free share is under 10 %.
  2. `EfProgress::new("stor-capacity", used fraction, Segmented(40)).height(10.0).danger_at(0.9)` (a:R2#17). Under it a row: `0%` (a:R2#18) left; a:R2#19 centered as `EfChip` `Status` (tone `Danger` for the low-space text, `Notice` for the non-NTFS text, `Neutral` otherwise); `100%` (a:R2#20) right; both ends in `EfText::Label`, `ink_secondary`.
  3. Row of three `EfStat` with equal flex (a:R2#21–23).
  4. `EfDivider`.
  5. Row, items centered: a:R2#25 in `EfText::Body`, `ink`; spacer; a:R2#4 as `EfChip::new("stor-open", "OPEN", Status).tone(Ok)` under its existing condition. Under the row: a:R2#26 in `EfText::Caption`, `ink_secondary`.
  6. Footer row: a:R2#28 as `EfIconButton::new("stor-refresh-vols", Refresh, Dark)`; spacer; a:R2#27 as `EfButton::new("stor-start-scan", cta label, Primary).size(Large)`, `.disabled` and `.busy(starting_scan)` under the existing conditions.
- **Removed**: a:R2#1, #2, #5, #7, #9 (duplicates #15), #10, #16 (now the unit), #24. a:R2#6 exists only in the dialog (T4).

---

## T2. Workspace (a:R3, a:R4, b:R1–R3)

Body: `v_flex` gap 8.

1. **Tab strip** (a:R3; a clipped box of height `motion::expand("stor-tabs-h", !maximized, 40.0)`): `h_flex`, gap 8, items end:
   `EfTabs::new("stor-tabs", Wedge, one EfTab per scan tab { label: a:R3#4 text, icon: HardDrive, badge: a:R3#5 text }, active index)` (flex 1); then `EfIconButton::new("stor-rescan", Refresh, Dark).tooltip(tf("重新扫描", "RESCAN"))` and `EfIconButton::new("stor-close-tab", Close, Dark).tooltip(tf("关闭标签", "CLOSE TAB"))`, which call the a:R3#6 and a:R3#7 handlers for the active tab. (Rescan and close act on the active tab only; a background tab is selected first.)
2. **Toolbar** (a:R4): `h_flex`, wraps, gap 8, items centered:
   - a:R4#1 as `EfIconButton::new("stor-up", ChevronLeft, Dark).tooltip(a:R4#1 text)`, disabled at the root.
   - Path (a:R4#3–4): each crumb as `EfButton` `Text` `Small` with its existing handler, separated by a 5×8 `shape::play_path` in `ink_muted`; the last crumb is not clickable and is `EfText::ButtonSm` in `ink`.
   - a:R4#5 as `EfChip::new("stor-scan-state", tag, Status)` with tone `Notice` scanning, `Ok` done, `Neutral` aborted, `Danger` error; a:R4#6 in `EfText::Counter`, `ink_body`; a:R4#7 as `EfChip` `Code`.
   - spacer
   - a:R4#8 `EfSegmented` (2); a:R4#9 `EfSegmented` (3).
   - a:R4#11 in `EfText::LabelCjk`, `ink_secondary`; a:R4#12 `EfIconButton` `Dark` `Minus`; `EfSlider::new("stor-lod", …).width(120.0)` (a:R4#13); a:R4#14 `EfIconButton` `Dark` `Plus`; a:R4#15 as `EfReadout`.
   - a:R4#16 as `EfChip::new("stor-pause", current label, Filter).selected(paused)`.
   - a:R4#17 as `EfIconButton::new("stor-rail", ChevronRight when the rail is open else ChevronLeft, Dark).tooltip(current label)`.
   - a:R4#18 as `EfIconButton::new("stor-max", ExternalLink, On when maximized else Dark).tooltip(current label)`.
   - **Removed**: a:R4#2, a:R4#10.
3. **Banners**: b:R1#5 → `EfHazardBanner` tone `Danger`; b:R1#6 → tone `Notice`; b:R1#7 → tone `Danger`; each with `.desc(detail)`.
   Status message (b:R1#8–9, b:O4): `EfHazardBanner::new("stor-toast", text).on_dismiss(b:R1#9 handler)` (default tone).
4. **Main row** (`h_flex` gap 12, flex 1, min height 0)
   - Treemap slot (flex 1, min width 0): renders the treemap surface directly (`motion::swap` is no longer used for the drill). Opening or leaving a folder plays a camera zoom from or into the clicked tile inside the canvas, 380 ms, `DECELERATE`: the old layer fades between 100–320 ms (In) or 60–300 ms (Out), and new labels power-on flick at 300 ms. Scan updates and other non-drill layout landings morph existing tiles over 300 ms (`DECELERATE`) and power-on flick new tiles one top-level group at a time, largest group first (60 ms + 36 ms per group, capped at 14); the top-level "smaller items" and pending tiles come last. Switching scan tabs powers the landed tiles on the same way.
   - Detail rail: a clipped box whose width is `332 × motion::toward("stor-rail-w", show_rail, dur::PAGE)`, holding the T2c panel at a fixed 332 px.

### T2a. Treemap surface (b:R2)
A box filled `band` in both modes, no border, cursor as today. Layout, hit testing, LOD, caching and all pointer behaviour unchanged. The default color mode is GROUP (`按分区`): each top-level child gets one hue from `data`, `nature`, `fire`, `ice`, `magenta`, `powersave`, `signal_green`:

| Tile | Fill |
|---|---|
| access denied | `danger_deep` |
| directory, mode "by group" (default) | top-level child's group hue at alpha 0.298 at the top (`depth == 0`), 0.149 nested (`depth > 0`), over `band` |
| file, mode "by group" (default) | top-level child's group hue at alpha 0.392 at even depth, 0.298 at odd depth, over `band` |
| file, mode "by type" | packages (`pak vpk bin dat iso img vhd vhdx`) `powersave`; executables (`exe dll sys msi pdb`) `data`; archives (`zip 7z rar tar gz zst`) `notice`; video (`mp4 mkv avi mov webm wmv`) `ice`; images (`png jpg jpeg webp psd dds tga`) `nature`; audio (`wav mp3 flac ogg`) `magenta`; everything else `control`. Hue fills are painted at alpha 0.392 over `band`. |
| file, mode "mineral" | by `depth % 3`: `powersave` at alpha 0.392, `notice` at alpha 0.298, `fire` at alpha 0.298, over `band` |
| aggregate and "smaller items" tiles (b:R2#4, #10) | `band_selected` plus `shape::paint_hatch(bounds, chart_grid)` |
| pending tile (b:R2#9) | `band` plus `shape::paint_hatch(bounds, chart_grid)` |

- Survey frame: grey corner brackets (`ring_line`) around the layout area, 5 % (`tick`) / 25 % (`ring_line`) rulers along the top and left edges, and one tri-strip at the bottom-right.
- Tiles are separated by the 1 px of `band` showing between them; no outline, no top light edge, no gradient (b:R2#5, #6 removed). A directory's header strip uses the directory fill.
- Labels (b:R2#7, #8, #11): name `EfText::Caption` in `on_dark`; size line `EfText::Label` in `on_dark_secondary`; same fitting rules as today.
- Selected tile (b:R2#12): 1 px `yellow_line` outline plus `shape::paint_corner_marks` in `yellow_line`, whose outset lands 12 → 4 px in 200 ms (`DECELERATE`). Hovered tile (b:R2#13): color-only transition over 167 ms (`STANDARD`) painting an `on_dark` veil (up to alpha 0.08) and 1 px `on_dark` outline.
- Empty text (b:R2#2): centered, `EfText::Caption` in `on_dark_secondary`.
- Scan progress (b:R2#16): a 2 px `yellow_bar` strip on the top edge whose width is the scan fraction; it glides with `motion::glide`. **Removed**: b:R2#14, b:R2#15 and the shimmer.
- Tooltip (b:O2): `EfTooltip::new(b:O2#1 name).detail("{size} {percent} {file count}" exactly as formatted today).hint(b:O2#5 text)` at the existing position.
- Live-scan pill (b:O3), bottom-left of the surface, 12 px inset: `EfTagPair::new("$MFT LIVE", b:O3#2 counts text)` then, 6 gap, `EfTagPair::new(tf("已索引", "INDEXED"), b:O3#3 text)`. **Removed**: b:O3#1.

### T2b. First-scan view (a:R5), shown instead of the surface while `tree.is_none() && is_scanning()`
No fill (the stage shows through). A column 420 px wide, centered, `v_flex` gap 12, items start, entering with `motion::enter`:
`EfMicroTag::new("NTFS $MFT")` (a:R5#3); a:R5#6 in `EfText::ModuleTitle`, `ink`; a:R5#7 in `EfText::Caption`, `ink_secondary`; `EfNumeral::new(alloc number).unit(alloc unit).label(a:R5#9 caption)`; a row with a:R5#11 in `EfText::StatValue`, `ink` and a:R5#12 in `EfText::Counter`, `ink_secondary` (12 gap, baseline); `EfProgress::new("stor-scan-cells", fraction, Segmented(40)).height(10.0)` (a:R5#14) with a:R5#4 as `EfReadout` at its right end; a:R5#15 as `EfButton` `Danger`.
**Removed**: a:R5#1, #2, #5, #8, #10, #13 and the helpers `paint_scanline_sweep`, `paint_tactical_scanner_reticle`, `paint_pulsing_status_ring`, `paint_shimmer_scan_bar`.

### T2c. Detail rail (b:R3)
`EfPanel::new().title(b:R3#1).code(b:R3#2 text)`, width 332, full height; body `v_flex` gap 10, min height 0.
1. Summary = `motion::swap("stor-detail", node id, SwapDir::Up, …)`:
   - Row (gap 8, items centered): b:R3#5 in `EfText::Section`, `ink`, truncated, flex 1; b:R3#6 as `EfChip` `Code`.
   - b:R3#7 in `EfText::Caption`, `ink_secondary`, at most two lines.
   - Flags row (gap 4), only the flags that apply: b:R3#8 as `EfChip` `Status` tone `Danger`; b:R3#9, #10, #11 as `EfChip` `Code`.
   - b:R3#12 and b:R3#13 as `EfKeyValue`.
   - Row (gap 6, wraps): b:R3#14, #15, #16 as `EfButton` `Secondary` `Small`, each under its existing condition.
   - b:R3#17: `EfEmpty::new(text)`.
2. `EfDivider`.
3. Row (items centered): b:R3#18 `EfSegmented`; spacer; b:R3#19 in `EfText::Counter`, `ink_secondary`.
4. Side list (b:R3#21–27), same virtual list and scrollbar, item height 42: `EfDataBand::new(id, b:R3#23).bar(color of the row's tile).value(b:R3#24).meter(b:R3#26 fraction).trailing(EfIconButton::new(id, Folder, Dark).tooltip(b:R3#25 label)).on_click(existing row handler)`. b:R3#20: `EfEmpty::new(text)`. **Removed**: b:R3#22.
5. Skipped (b:R3#29–33): `EfChip::new("stor-skipped", b:R3#29 text, Filter).selected(open)`; the drawer opens with `motion::expand`: b:R3#31 in `EfText::Caption`, `ink_secondary`; each b:R3#32 path in `EfText::Caption`, `ink_body`, truncated; b:R3#33 in `EfText::Caption`, `ink_muted`. **Removed**: b:R3#28, #30.
**Removed**: b:R3#3, #4.

---

## T3. Context menu (b:R4)

The backdrop (b:R4#1) and the position math stay. The panel is `EfMenu::new("stor-ctx", items).width(204.0)` with items b:R4#3, b:R4#4, `EfMenuItem::separator()`, b:R4#6, b:R4#7, `EfMenuItem::separator()`, b:R4#9; icons and enable conditions as today.

## T4. Add-disk dialog (b:R1#13–16, a:O1)

`EfDialog::new("stor-add-modal", a:R3#1 text).code("VOLUMES").width(980.0).on_close(a:R2#6 handler)`; body = the T1 composition with the left stage at a fixed height of 440 and without the chamber header. **Removed**: b:R1#13–15 (the dialog brings its scrim and frame), a:R2#6 (the dialog's close medallion).
