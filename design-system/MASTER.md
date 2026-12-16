# CorePilot Design System (MASTER) · Endfield Terminal

Single source of truth for the pure Rust + GPUI Kit UI (`crates/corepilot-theme`, `crates/corepilot-ui`).
Page compositions live in [PAGES.md](PAGES.md). When this file and code disagree, this file wins.

> **The failure this spec exists to prevent:** a generic dark dashboard recolored yellow.
> Endfield style is NOT "black background + yellow text + chamfers". It is ink on plates,
> one signal color used as paint, information docked at edges, and short hard motion.

---

## 0. Sources and provenance

Every color in this file is an exact value from a primary source. Tags used below:

| Tag | Source | Where to verify |
|---|---|---|
| `[G]` | Game prefab `watchpanel_pc` (the in-game ESC watch terminal), serialized values | `.tmp/ref/watch_colors.txt`, `.tmp/ref/EndfieldHUD/Resources/WatchSource/Scene/scene.json` |
| `[GA]` | Game animation clips `watch_in01`, `watch_out`, button `Highlighted`/`Pressed`/`Normal` | `.tmp/ref/watch_clips.txt`, `.../Scene/clips.json` |
| `[P]` | Game profile-card prefab | `.../Scene/desktop-profile-card.json` |
| `[W]` | Official Endfield website shipped CSS | `.tmp/ref/hypergryph-design-md/endfield-website.md` |
| `[H]` | EndfieldHUD fan replica design spec (metrics and motion only, never colors) | `.tmp/ref/EndfieldHUD/Sources/HUDDesign*.swift` |

Rules:
- **Never invent, lighten, darken or blend a hex.** If a shade is needed, pick the nearest token below and vary it with alpha only when that exact alpha pair appears here.
- No `hsla()` literals, no `rgb(0x…)` literals in `corepilot-ui`. Views read colors only from `corepilot_theme::ef` tokens.
- `[H]` values may be used for sizes and timing. `[H]` colors are forbidden (they are a fan redesign, not game data).

---

## 1. Color tokens (exact)

### 1.1 Signal yellow family

| Token | Hex | Source | Only job |
|---|---|---|---|
| `yellow` | `#FFF100` | `[G]` NEW-badge fill ×28 | Fill of: the one primary action, active tab, toggle ON knob, selected marker |
| `yellow_bar` | `#FEEF00` | `[G]` power bar `FgBar`, state color ×13 | Progress and meter fill (grey track + yellow bar) |
| `yellow_line` | `#FAE701` | `[GA]` button line when highlighted | Hairlines and 3–4 px accent bars that turn on at hover/selection, on dark surfaces |
| `yellow_tint` | `#FADA27` | `[G]` `YellowLine` at α 0.22, HUD tint | Decorative ring/line tint at α 0.22 only |
| `yellow_arrow` | `#FFD800` | `[G]` explore arrow, ring at α 0.502 | Direction chevrons and arrowheads |
| `amber_ring` | `#FF9B00` α 0.784 | `[G]` `YellowRing` | The hub lens inner ring only |
| `on_yellow` | `#050505` | `[G]` NEW-badge text | Any text or icon on a yellow fill |
| `site_yellow` | `#FFFA00` | `[W]` | Third band of the tri-strip motif only |

**Yellow budget: at most 10 % of any screen.** Yellow is paint, not light:
- Yellow is a **fill** with `on_yellow` ink on top. Never yellow text on a light surface.
- Yellow text is allowed only on dark surfaces and only for: the rule counter, a numeral's unit, the label of the currently active hub key.
- **Never** a full-perimeter yellow border, never yellow corner brackets around a panel, never a yellow left bar on every button.
- Exactly one yellow primary action per screen.

### 1.2 Signals (each hue has one meaning)

| Token | Hex | Source | Meaning |
|---|---|---|---|
| `notice` | `#FF7600` | `[G]` red-dot ×56 | Needs attention: badges, warnings, thermal throttle, countdown |
| `danger` | `#FD4145` | `[G]` | Destructive, over limit, failed |
| `danger_deep` | `#C8324E` | `[G]` | Danger as a fill behind white text |
| `ok` | `#53E394` | `[P]` | Running, healthy, confirmed |
| `signal_green` | `#00FFA2` | `[W]` | Tri-strip band; CCD0 / V-Cache identity |
| `data` | `#72E3FF` | `[G]` blue ring | Quantities over time: chart strokes, throughput, GPU identity |
| `ice` | `#20C0D0` | `[W]` | Second cool series (VRAM, network down) |
| `magenta` | `#FF1AAC` | `[W]` | Tri-strip band; fourth series only |
| `fire` | `#F86038` | `[W]` | Temperature series |
| `nature` | `#C0E050` | `[W]` | Gain/delta chips (`+6 %`) with `on_yellow` ink |
| `powersave` | `#D6D670` | `[G]` | Eco / power-saving state |

**Progress is yellow, quantity is cyan, attention is orange, danger is red.** A percentage-complete bar is never cyan; a time series is never a yellow bar.

Hardware identity (chart strokes and 4 px category bars only, never panel borders):
CPU `yellow_bar` · CCD0/V-Cache `signal_green` · GPU `data` · VRAM `ice` · Power `notice` · Temperature `fire` · Network `nature` · Disk `magenta`.

### 1.3 Neutral ladder (dark to light)

`#000000` · `#050505`[G] · `#0F1113`[G] · `#191919`[W] · `#1F1F22`[W] · `#2D2D2D`[P] · `#2E2E2E`[W] · `#303030`[G] · `#313131`[G] · `#323232`[G] · `#353535`[GA] · `#35373C`[W] · `#363636`[G] · `#383838`[W] · `#424242`[W] · `#444444`[G] · `#5B5B5B`[S] · `#5F5F5F`[G] · `#666666`[W] · `#6C6C6C`[G] · `#7A7A7A`[GA] · `#999999`[W][GA] · `#A6A6A6`[GA] · `#AEAEAE`[S] · `#B3B3B3`[W] · `#C6C6C6`[W] · `#C8C8C8`[G] · `#CCCCCC`[W] · `#D3D3D3`[G] · `#D9D9D9`[G][W] · `#E0E0E0`[G] · `#E6E6E6`[W] · `#E7E7E7`[G] · `#E8E8E8`[G] · `#EEEEEE`[G] · `#F0F0F0`[W] · `#F2F2F2`[W] · `#F5F5F5`[G] · `#FAFAFA`[W] · `#FFFFFF`

The only alphas allowed are ones the game uses `[G]`: 0.039, 0.102, 0.118, 0.149, 0.196, 0.2, 0.22, 0.251, 0.298, 0.349, 0.392, 0.4, 0.5, 0.502, 0.588, 0.6, 0.624, 0.698, 0.706, 0.784, 0.961. A unit test in `ef::tokens` enforces this.

### 1.4 Semantic mapping per mode

| Semantic token | OBSIDIAN (dark) | ALABASTER (light) |
|---|---|---|
| `canvas` | `#191919` | `#F2F2F2` |
| `surface` (raised panel) | `#1F1F22` | `#FFFFFF` |
| `surface_alt` (hover, zebra, tile) | `#2E2E2E` | `#FAFAFA` |
| `surface_muted` (pressed, track) | `#35373C` | `#E6E6E6` |
| `band` (data band, table head, always dark) | `#191919` on `#0F1113` stage, else `#1F1F22` | `#191919` |
| `well` (sunken, input, chart floor) | `#0F1113` | `#F0F0F0` |
| `plate` (ceramic control surface) | `#E7E7E7` | `#FFFFFF` |
| `plate_hover` | `#FFFFFF` | `#FAFAFA` |
| `plate_pressed` | `#A6A6A6` | `#E6E6E6` |
| `plate_rest_icon` | `#EEEEEE` | `#EEEEEE` |
| `control` (dark button, on plates and on canvas) | `#383838` | `#383838` |
| `control_hover` | `#444444` | `#444444` |
| `control_pressed` | `#353535` | `#353535` |
| `ink` (text on canvas/surface) | `#FFFFFF` | `#191919` |
| `ink_body` | `#D3D3D3` | `#323232` |
| `ink_secondary` | `#999999` | `#666666` |
| `ink_muted` | `#666666` | `#999999` |
| `ink_ghost` (giant background word) | `#FFFFFF` α 0.118 | `#D9D9D9` |
| `plate_ink` (text on plate) | `#323232` | `#191919` |
| `plate_icon` | `#313131` | `#313131` |
| `plate_ink_secondary` | `#666666` | `#666666` |
| `on_dark` (text on `control`/`band`) | `#EEEEEE` | `#EEEEEE` |
| `on_dark_secondary` | `#E8E8E8` α 0.588 | `#E8E8E8` α 0.588 |
| `line` (1 px hairline) | `#444444` | `#C6C6C6` |
| `line_soft` (divider inside a surface) | `#FFFFFF` α 0.149 | `#D9D9D9` |
| `line_strong` (2 px baseline, input underline) | `#6C6C6C` | `#191919` |
| `ring_line` (HUD rings, technical strokes) | `#FFFFFF` α 0.196 | `#191919` α 0.2 |
| `scrim` | `#000000` α 0.624 | `#000000` α 0.624 |
| `shadow` | `#000000` α 0.298 | `#000000` α 0.118 |

Disabled: same element at α 0.502 `[G]` (`#C8C8C8` α 0.502 for plates). Never a different hue.

Because yellow, cyan and green are illegible as thin strokes on white, **charts, sparklines, meters and telemetry rows always sit on a dark `band` in both modes.** Light mode never draws a colored stroke on a light surface.

---

## 2. Typography

Family: bundled `HarmonyOS Sans SC` (Regular, Medium, Bold; Latin and Simplified Chinese, digits are tabular) for every style from Regular to Bold, and the bundled Latin subset `HarmonyOS Sans` for the two weights the Chinese cut lacks, Light (`Numeral`) and Black (`Ghost`). The Latin of both is the same design with the same advances. `Microsoft YaHei UI` stays the fallback for glyphs neither has. (Until 2026-11-21 only the Latin subset was bundled and all Chinese fell back to YaHei: the user's verdict was "字体还是不对". The framework resolves fallback families from the system's fonts only, so the Chinese cut must be the primary family: `EndfieldFonts::family_for`.) The bundled faces have no triangle, chevron or box-drawing glyphs: triangles and chevrons are painted as paths, never typed as text (ASCII square brackets are ordinary text).
GPUI has no letter-spacing; a "spaced" style is uppercased and tracked with U+200A hair spaces (0.14 em) by `ef::typo::spaced()`. Strings containing CJK are never spaced.

Chinese carries reading. English carries structure (section names, codes, units). Micro-text must be true: real codes, real versions, real counts. No fake hex, no fake coordinates, no sci-fi filler.

| Style | Size | Weight | Notes `[H]` |
|---|---|---|---|
| `Ghost` | 168 | Black | Uppercase Latin, `ink_ghost`, background plane, clipped by the stage, never overlapping readable text |
| `Numeral` | 64 | Light | line-height 0.9, tabular; hero metric |
| `NumeralUnit` | 22 | Medium | sits on the numeral baseline, `yellow` on dark, `plate_ink_secondary` on plates |
| `ChamberTitle` | 30 | Bold | CJK chamber title |
| `ModuleTitle` | 26 | Bold | Uppercase Latin, spaced |
| `TitleSub` | 13 | Medium | English subtitle beside a CJK title, `ink_secondary`, baseline-aligned |
| `Section` | 15.5 | Bold | Section heading |
| `RowLabel` | 15.5 | Medium | line-height 1.2, `plate_ink` |
| `RowSub` | 11 | Regular | line-height 1.2, `plate_ink_secondary` |
| `Body` | 13 | Regular | |
| `Caption` | 11.5 | Regular | |
| `Label` | 10 | Regular | Uppercase Latin, spaced, `ink_secondary` |
| `LabelCjk` | 11.5 | Regular | `ink_secondary` |
| `Crumb` | 10.5 | Regular | Uppercase, spaced; current crumb in `ink` |
| `Button` | 13 | Medium | Not uppercased, not spaced (small 11, large 17). Revision 3, [R3-CONTROLS.md](R3-CONTROLS.md) section 2.2 |
| `Tab` | 13 | Medium | |
| `Chip` | 9.5 | Bold | Uppercase, spaced |
| `StatValue` | 18 | Regular | tabular |
| `StatUnit` | 11 | Regular | `ink_secondary` |
| `Readout` | 12 | Bold | tabular, wrapped as `[ 100% ]` with brackets in `ink_muted` |
| `Counter` | 11 | Bold | tabular, `yellow` on `#191919` plate |
| `Micro` | 7 | Bold | Uppercase micro tag |

Scale jumps on purpose: 7 → 11 → 15.5 → 30 → 64 → 168. Do not add in-between sizes.

---

## 3. Shape, texture, depth

**Shape carries meaning. One shape per role, everywhere.**

| Shape | Used for | Never for |
|---|---|---|
| Square, 0 radius | Panels, bands, tables, inputs, dialogs, tag pairs | |
| 45° chamfer, **top-right only** (`[H]` row 11 px, button 9 px) | Row plates, primary and light buttons, hero plates | All four corners; panels; inputs |
| Wedge (right edge slanted 12 px) | First-level tabs sitting on a 2 px baseline | |
| Circle | Unit avatars, gauges, tick rings, close medallion, glyph disc of a pill | |
| Pill (full radius) | Filter chips, resource chips, confirm pills, counters, status | Static attributes |

**No full-perimeter borders by default.** Separate things with a surface step, one hairline on one edge, or a 3 px left bar. A panel is a surface plus optionally a dark title band, never a box with an outline.

Textures (budget: one per chamber, plus the stage backdrop):
- `hatch`: 45° lines, 1 px every 3.5 px `[H]`. Dark hatch `#000000` α 0.392, light hatch `ink` α 0.149. Used for back buttons, disabled wells, empty states, the 34×7 header tail.
- `dot_grid`: 2 px dots every 24 px, `ink` α 0.196.
- `blueprint_grid`: 24 px minor at `ink` α 0.102, 96 px major at α 0.196. Flow pages only.
- `contour`: topographic isolines (existing `topo.rs`), `ink` α 0.118. Storage chamber only.
- `tri_strip`: three hard bands `#FF1AAC`, `#00FFA2`, `#FFFA00` `[W]`, 3 px each. At most once per chamber, under a hero title.
- `hazard`: 45° stripes `notice` / `#050505`, 6 px. Warning banners and destructive confirms only.
- Forbidden: neon glow, bloom halos on panels, glassmorphism/blur, hexagon honeycombs, scanlines, noise.

Depth and the one light:
- There is **one key light, top-left** (matches the Blender renders). Plates get a 1 px top edge `#FFFFFF` α 0.706 and a 2 px bottom edge `#C8C8C8`; nothing else is "lit".
- Floating plates and keys cast a shadow straight down: `0 6px 10px -2px shadow` plus contact `0 1.5px 2px shadow`. Data bands, tables and panels cast none.
- No runtime lighting, no animated glows. A hover sheen (section 6) is the only moving highlight.

Micro tag `[H]`: `#191919` block with `Micro` text `#EEEEEE` (4 px side padding, 7 px tall) followed by a 44×7 dark hatch. Sits at x 18, y 4 on a row plate.

---

## 4. Layout

Window 1360×860 default, 1060×680 minimum. Title bezel 40 px, footer 24 px, stage between them.
Spacing scale: 2, 4, 6, 8, 12, 16, 24, 32, 48, 64. Stage padding 24 px sides, 16 px top and bottom.

Three planes, always:
1. **Background**: stage backdrop, ghost word, grid or contour. Lowest contrast, may be clipped, never interactive.
2. **Content**: hero model, plates, bands, tables.
3. **Foreground**: rails, the primary action, overlays. Small area, highest contrast.

Composition rules:
- The protagonist is **off-center** (hero model, treemap, chart). Navigation, labels and secondary entries each dock to one edge.
- Columns are unequal (for example 1.6 : 0.8). Never "header + three equal cards + footer". Never a centered column of identical rows floating in empty space: rows dock to an edge and the freed side holds the hero, a summary, or a ghost word.
- Density is high at the edges and empty in the middle.

---

## 5. Components

This section is the overview. Exact anatomy lives in [COMPONENTS.md](COMPONENTS.md); where a number or a detail differs, COMPONENTS.md wins.

**Revision 3 (2026-11-20).** Rows, buttons and controls follow the game's own pages, not the `[H]`
replica: [R3-CONTROLS.md](R3-CONTROLS.md) replaces what 5.1 says about `EfPlate`, all of 5.3 and 5.4
(except `EfInput`, `EfCheckbox`, `EfSwatch`), `EfSectionTitle` and `EfKeycap` in 5.2, and in section 3
the rows "45° chamfer" (now the hub keys and `EfHeroPlate` only) and "Pill" (now also every button
and control). Hover changes colour only: the plate slide and the sheen of 5.1 are gone. Its sources
`[S]` (real screens, sampled) and `[K]` (the user's `endfield-ui` rulebook) rank above `[H]`.

All live in `corepilot_theme::ef`. Every interactive component takes a stable `ElementId` and owns its hover/press/selection transitions. Sizes are logical px `[H]` unless tagged otherwise.

### 5.1 Stage and surfaces

- **`EfStage`**: full-bleed chamber background. Variants: `Field` (dark `#0F1113` to `#191919` vertical step with the perspective dot floor and two floor arcs in `ring_line`), `Studio` (light cyclorama, existing `CycloramaBackdrop` recolored to section 1.4), `Blueprint`, `Contour`. Optional ghost word (`Ghost` style, top-right, clipped).
- **`EfPanel`**: `surface` fill, no border. Optional title band: 32 px tall `band` strip, 3 px `yellow_line` bar at its left end, `Section`-size title in `on_dark`, right slot for a code in `Label`. Body padding 16.
- **`EfBand`**: fixed-dark strip for data (section 5.6).
- **`EfPlate`** (row plate, the signature control surface):
  - Height 50 (standard), 44 (compact), 56 (tall). Gap between rows 6. Chamfer 11 top-right.
  - Fill `plate`; 1 px top edge white α 0.706; 2 px bottom edge `#C8C8C8`.
  - Left notch 3 px wide from y 9 to height−9, color `#2E2E2E`; micro tag at (18, 4).
  - Label at x 18, vertically centered in the box from y 10 to height−8; optional sublabel 1 px below it.
  - Right cluster: controls right-aligned, 12 px from the right edge, 8 px gaps. Nav variant ends in a 16 px bold chevron in `#323232`.
  - Hover `[H]`: plate slides +3 px in x, fill goes to `plate_hover`, notch turns `yellow_line` and grows to y 5…height−5, one sheen pass. 220 ms.
  - Controls on a plate are **dark** (`control` family): this black-on-ceramic contrast is the Endfield look. Light controls on light plates are wrong.
- **`EfHeroPlate`**: `plate` fill, chamfer 11, for a hero summary (name left in `RowLabel` Bold 20, big value right in `Numeral` Light 34).
- **`EfWell`**: `well` fill, 2 px bottom line `line_strong`, no other border. Inputs and chart floors.

### 5.2 Headers and navigation

- **`EfChamberHeader`** (81 px tall, the only page header) `[H]`:
  - Row 1, 14 px: crumbs `// COREPILOT / NEXUS / PROCESSES` (`Crumb`, last one `ink`), right side a code such as `NXS-02` then the 34×7 hatch tail.
  - 6 px gap. Row 2, 30 px: optional 30×30 back button, then title (`ChamberTitle`) + 12 px + English subtitle (`TitleSub`) on one baseline; right-aligned action slot, 8 px gaps.
  - 10 px gap. Row 3, 9 px: 1 px rule in `ink` α 0.2 (token `rule`) across the full width at y 4; yellow lead 56×3 at the left (y 3); tick ladder 90×9 with 1 px ticks every 9 px ending 46 px before the right edge; counter plate (`#191919`, `Counter` text) flush right.
  - 12 px bottom margin.
- **`EfSectionTitle`**: 3 px × 16 px `ink` bar, 8 px gap, `Section` title, then a `Label` English tag; a 1 px `line_soft` rule fills the remaining width with the section index (`01`) at the far right in `Label`.
- **`EfTabs`**: `Wedge` (first level: selected = `yellow` fill wedge with `on_yellow` text, others text-only in `ink_secondary`, all on a 2 px `line_strong` baseline, 40 px tall, one group per chamber), `Capsule` (filters: selected = `ink` fill with inverse text, 28 px), `Block` (second level: selected = `surface_muted` fill, text shifts 4 px left and a `›` fades in on the right).
- **`EfKeycap`**: 22×22 `surface_alt` square, 1 px `line`, `Chip` text. Shows `Q`, `E`, `ESC`, `TAB`.
- **`EfAvatarSwitcher`**: vertical stack of 44 px circles, 10 px gaps; selected has a 2 px `yellow` ring 4 px outside and a tick ring; others `surface_alt` with icon in `ink_secondary`.
- **`EfSideRail`**: 64 px wide strip docked to a stage edge, `surface`, items 64×64 (icon 20 + `Chip` label), selected item = `plate` fill with `plate_ink` and a 4 px `yellow` bar on the outer edge.
- **`EfBreadcrumb`**, **`EfPager`** (`01 / 12` in `Counter` style between two icon buttons).

### 5.3 Buttons `[H]`

Heights: small 26, regular 32, large 40. Horizontal padding 11 / 16 / 22.

| Variant | Anatomy | Hover | Press |
|---|---|---|---|
| `Primary` | `yellow` fill, chamfer 9 top-right, `on_yellow` text, 4×4 `on_yellow` pixel 6 px from the right and 5 px from the bottom | white α 0.102 overlay, lifts 1 px | scale feel: sinks 1 px, fill `yellow_bar` |
| `Secondary` | `control` fill, square, `on_dark` text, 4×12 bar in `yellow_line` at x 8 that morphs into a ▶ on hover | `control_hover`, bar becomes ▶ over 200 ms | `control_pressed` |
| `Light` | `plate` fill, chamfer 9, `plate_ink` text | `plate_hover`, lifts 1 px | `plate_pressed` |
| `Danger` | `danger_deep` fill, white text, square | `danger` | sinks 1 px |
| `Text` | no fill, `ink` text with a 1 px underline that wipes in from the left | | |

Icon + label: 15 px icon, 8 px gap. A screen has at most one `Primary`. `Secondary` is for dark canvas and for controls on plates; `Light` is for actions floating on the dark stage.
- **`EfIconButton`**: 30×30 (big 44). `Dark` (`surface_alt`, 1 px `line`, icon `on_dark`, hover ring `#999999`, icon scale 1.06), `On` (`yellow`, icon `on_yellow`), `Light` (`plate`, 1 px `#C6C6C6`), `Back` (circle, 2 px `#D9D9D9` ring, fills white with `#191919` icon on hover in 120 ms).
- **`EfPill`** (confirm bars) `[H]`: 38 px tall, min 150 wide, radius 19; a 1 px line, the label, then a 28 px glyph disc at the right. `Confirm` light fill `#E7E7E7` with `#191919` disc; `Cancel` `#444444` α 0.698 with `#EEEEEE` disc; `Danger` adds a 1 px `danger` outer ring 3 px outside and a `danger` disc.

### 5.4 Controls `[H]`

- **`EfToggle`**: 88×26, `#1F1F22` track, 1 px `#444444` ring. Two 44 px cells labelled `OFF` and `ON` (`Chip` style). Knob 42×22 inset 2 px with two 5 px corner marks; OFF knob `#999999`, ON knob `yellow`. The label under the knob is `on_yellow`, the other `ink_muted`. Knob slides 42 px in 180 ms SNAP; labels cross-fade in 140 ms.
- **`EfSegmented`**: equal columns, 30 px tall, 4 px gaps. Unselected `control` with 1 px `#444444` ring and `on_dark` text; selected `plate` fill, `plate_ink` text, 3 px `#191919` bar on its left edge. `yellow` variant: selected = `yellow` fill, no bar. Hover ring `#999999`.
- **`EfSlider`**: track 4 px `#2E2E2E` on plates (`surface_muted` on canvas), fill `yellow_bar`, 11 tick marks below in `#999999`, thumb 12×18 `plate` with 1 px `#191919` ring. Value as `Readout` `[ 20% ]`. While dragging, a bubble (yellow, `on_yellow` text, 4 px arrow) fades in 140 ms above the thumb.
- **`EfDropdown`**: 30 px tall `control` field, 1 px `#444444`, value in `on_dark`, yellow caret that rotates 180° in 160 ms. Menu: `#1F1F22` panel, 1 px `#444444`, a 50 %-width `yellow` strip on its top edge, items 30 px; current item has a 3 px `yellow_line` left bar and `ink` text; hover `surface_alt`. Opens with a top-down wipe in 180 ms.
- **`EfInput`**: `well` fill, 2 px bottom line; on focus a `ink` (or `yellow_line` on dark) underline wipes left to right in 300 ms.
- **`EfCheckbox`** (16 px square, checked = `yellow` fill with `on_yellow` tick), **`EfStepper`** (`−` value `+`, 30 px), **`EfSwatch`** (24 px square, 1 px `#191919`; selected adds a 2 px `#191919` ring and a 3 px `yellow` ring).

### 5.5 Data display

- **`EfStat`**: no card. A 3 px `ink` left bar, `Label` on top, `StatValue` + `StatUnit` below. Optional delta chip.
- **`EfNumeral`**: `Numeral` + `NumeralUnit`, optional `Label` above and a 56×3 `yellow` underline.
- **`EfTagPair`**: square name/value pair with no gap: key block `#191919` with `#EEEEEE` text, value block `surface_alt` with `ink` text, 22 px tall. Static attributes only.
- **`EfChip`**: pill, 20 px. `Filter` (1 px `line`, selected = `ink` fill), `Resource` (icon + tabular value on `#444444` α 0.698), `Status` (dot + label), `Gain` (`nature` fill, `on_yellow` text).
- **`EfBadge`**: `notice` square 16 px with `on_yellow` count, or a 6 px `notice` rotated-square dot. `New`: `yellow` with `on_yellow` text.
- **`EfProgress`**: 6 px track `surface_muted`, fill `yellow_bar`; `Segmented` (cells 8×10 with 2 px gaps, lit = `yellow_bar`, last lit cell over a threshold = `notice` or `danger`); `Indeterminate` only while work is running.
- **`EfDataBand`** (telemetry and list rows): 40 px `band` strip, 4 px category bar on the left in the hardware identity hue, optional 6 px status dot, name in `on_dark`, inline `EfSparkline` (no axes, 120×24), right-aligned tabular values. Gap 2 px. Selected = 4 px `yellow` bar replaces the category bar and the band becomes `#2E2E2E`.
- **`EfTable`**: head = 28 px `band` with `Label` text in `on_dark_secondary`; rows 36 px separated by 1 px `line_soft`, **no vertical rules**, numbers right-aligned tabular; hover `surface_alt`; selected row = 4 px `yellow` left bar plus corner brackets. Must stay virtualized (`v_virtual_list` / `DataTable`).
- **`EfSparkline` / `EfChartFrame`**: always inside a `band` or `well` that is dark. Stroke 1.5 px in the identity hue, area fill same hue α 0.196, grid lines `#FFFFFF` α 0.118, axis labels `Label`. Wipes in left to right in 600 ms on mount.
- **`EfTickRing`**: circle outline α 0.196, 40 ticks, two unequal thick arcs; **`EfGauge`**: ring track `surface_muted`, value arc `yellow_bar`.
- **`EfCallout`**: dotted leader (2 px dots every 6 px in `ring_line`) from a model anchor to a label block (`Label` + value).
- **`EfCornerBrackets`**: four 8 px L marks 4 px outside a selected item, 1.5 px `yellow_line`; they travel in from 12 px outside over 200 ms.

### 5.6 Overlays

- **`EfDialog`**: centered `surface` panel, 64 px `band` header with dark hatch, title in `on_dark`, close medallion (white circle, `#191919` ×). Scrim `scrim`. Footer: `Light` cancel + one `Primary` or `Danger`.
- **`EfConfirmBar`**: full-width band that wipes open from its center in 300 ms; title, description, countdown in `Counter` 22 px, pills staggered 60 ms.
- **`EfToast`**: `#191919` α 0.961 strip docked top-right, 4 px tone bar (ok / notice / danger), slides in 24 px with a 2-blink flicker, stays 1500 ms, leaves in 250 ms.
- **`EfTooltip`**: `#191919` block, `Caption` in `#EEEEEE`, 50 % yellow strip on top; appears after 400 ms, fades in 140 ms.
- **`EfHazardBanner`**: `surface` strip with a 4 px `notice` left bar and an 8 px hazard strip on the left end; no outer border.

### 5.7 Flow (industrial pipeline)

Only where a real flow exists: one-click optimize pipeline, affinity routing (process → rule → core group), fan control chain (sensor → curve → PWM → fan), hub hardware bus.
- **`EfFlowNode`**: 96×56 `plate` station with a `Counter`-style code (`01`), label, and a state dot. States: idle (`#999999` dot), running (`yellow` fill, `on_yellow` ink), done (`ok` dot), failed (`danger` dot).
- **`EfFlowLink`**: orthogonal 2 px polyline in `ring_line` with `yellow_arrow` chevrons; the active segment fills with `yellow_bar` along its path. It moves only while a run is active.
- A ghost stage number (`Ghost`) sits behind each lane. Background is `blueprint_grid`.
Tables, settings and the OSD designer never use flow visuals.

---

## 6. Motion

Every user action gets a transition. All motion is finite; a still screen renders 0 frames.
`FxTier::Eco`: no motion at all. `Tactical`: everything in 6.2. `Overdrive`: adds 6.3.

### 6.1 Curves and durations

Curves `[H]`: `E` = cubic-bezier(0.2, 0.8, 0.2, 1) (default) · `SNAP` (0.2, 0.9, 0.1, 1) (knobs, pops) · `LIST` (0.20, 0.75, 0.30, 1) · `SHUTTER` (0.18, 0.72, 0.26, 1) · `EASE` (0.25, 0.1, 0.25, 1).
**No bounce.** The only overshoot allowed is the hub's settle (6.4), which the game itself has.

| Constant | ms | Source | Use |
|---|---|---|---|
| `SUMMON` | 750 | `[GA]` `watch_in01` | Hub deploy |
| `DISMISS` | 333 | `[GA]` `watch_out` | Hub retract, window close |
| `HOVER` | 267 | `[GA]` `Highlighted` | Full hover choreography; color part completes at 167 |
| `HOVER_COLOR` | 167 | `[GA]` | Fill/line color and icon scale |
| `PRESS` | 33 | `[GA]` `Pressed` | Press is immediate (two frames) |
| `BLINK` | 17 | `[GA]` | One flicker step (1/60 s) |
| `ENTER` | 380 | `[H]` | Element entrance |
| `LEAVE` | 130 | `[H]` | Element exit |
| `STAGGER_BASE` / `STAGGER_STEP` | 60 / 36, capped at index 14 | `[H]` | List cascades |
| `PAGE` | 300 | `[H]` | Sub-page and chamber swap |
| `TITLE_WIPE` / `RULE_WIPE` | 450 / 420 (+50 delay) | `[H]` | Chamber header |
| `MENU_WIPE` | 180 | `[H]` | Menus, dropdowns |
| `TAB_ON` | 200 | `[H]` | Tab fill |
| `KNOB` / `TOGGLE_LABEL` | 180 / 140 | `[H]` | Toggle |
| `THUMB` / `BUBBLE` | 120 / 140 | `[H]` | Slider |
| `LIST_SLIDE` | 180 | `[H]` | Reorder, reflow |
| `BAND_IN` / `BAND_OUT` | 300 / 180 | `[H]` | Confirm bar |
| `DIM` | 220 | `[H]` | Scrim |
| `TOAST_HOLD` / `TOAST_OUT` | 1500 / 250 | `[H]` | Toast |
| `SHEEN` | 700 | `[H]` | Hover sheen |
| `VALUE` | 150 | existing `telemetry_spring` | Numeral glide on a telemetry tick |
| `CHART_WIPE` | 600 | | Chart first draw |

### 6.2 Vocabulary (Tactical)

- **Enter**: fade in (fully opaque at 60 % of the eased time) while sliding to rest from an offset; default offset (0, +14).
- **Leave**: fade out in `LEAVE` while moving −0.6 × the incoming direction.
- **Stagger**: item *i* starts at `60 + 36·min(i, 14)` ms.
- **Flicker (power-on)** `[GA]`: opacity steps 0 → 1 → 0 → 1 at 17 ms per step (2 blinks, 50 ms). Emphasized items use 3 blinks (83 ms). Hard steps, no easing. Plays once when an element is deployed; never loops.
- **Wipe**: reveal by growing a clip from the left, the top, or the center.
- **Directional swap**: content enters from `normalize(target − origin) × 44 px`. Forward (E, next tab, deeper) comes from the right; back (Q, Esc) from the left; the outgoing content leaves the opposite way.
- **Hover** `[GA]`: over 167 ms the icon scales to 1.107, the accent line goes grey → `yellow_line`, the plate goes `#EEEEEE` → `#FFFFFF`; then the icon double-blinks to α 0.392 at 133–267 ms.
- **Press** `[GA]`: within 33 ms the plate goes to `#A6A6A6`, dark parts to `#353535`. Release returns over `HOVER_COLOR`.
- **Value change**: numerals glide for `VALUE` on a telemetry tick; crossing into notice or danger plays one 3-blink flicker on the label.
- **Selection**: corner brackets travel in over 200 ms; the 4 px yellow bar grows from its center in 140 ms.
- **List changes**: insert = enter from (0, +8) in `LIST_SLIDE`; remove = leave; sort and reflow = visible rows slide to their slots in `LIST_SLIDE` with `LIST`.
- **Expand/collapse**: height in `PAGE` with `E`, content fades over the last 200 ms.
- **Theme switch**: stage dips to α 0 in `LEAVE`, tokens swap, returns in `ENTER`.

Every action maps to one of these. If an interaction has no entry here, use Enter/Leave.

### 6.3 Overdrive additions

- **Sheen**: one 105° white band (α 0.298) crosses a hovered plate from −110 % to +110 % in `SHEEN`.
- **Parallax**: on the hub, pointer movement shifts planes (rings ±6 px, lens content ±3 px, keys ∓4 px, cards ∓8 px) with a 120 ms follow. Frames are produced only while the pointer moves.
- **Decode**: uppercase codes resolve from cipher glyphs over 220 ms on entrance (existing `decode_technical_text`).
- **Registration lines**: on a chamber swap, thin `ring_line` guides flash 0 → 0.36 → 0.18 → 0 over `PAGE`.

### 6.4 Hub deploy (exact, from `watch_in01`)

Time in seconds from summon. Total 0.75.

| Start | End | What |
|---|---|---|
| 0.000 | 0.750 | Whole hub approaches from depth: scale 0.86 → 1 about the ring pivot (CorePilot's own reading of the game's entrance; the per-unit motions come from the game's clips, 51-hub-watch.md W4, W9) |
| 0.250 | 0.750 | Hub vertical tilt: held at 35° until 0.40, swings to 0° by 0.55, overshoots to −0.9°, settles at 0.75. In GPUI: vertical squash 0.82 → 1.0 → 1.005 → 1.0 on the same timing |
| 0.000 | 0.550 | Amber lens ring scales 0 → 1 |
| 0.000 | 0.667 | Main ring scales 0 → 1 while rotating −35° → 0°; its α goes 1 → 0.4 and blinks twice at 0.55–0.617 |
| 0.000 | 0.750 | Blue ring scales 0 → 1 while rotating 80° → 0°; its tint fades 1 → 0.102 during 0.167–0.583 |
| 0.133 | 0.700 | Yellow line pair and mesh scale 0 → 1; lines rotate −60° → 0° |
| 0.200 | 0.617 | Outer deco fades 0 → 1 and scales 0.5 → 1 (to 0.750) |
| 0.283 | 0.700 | Outer ring scales 0 → 1 (rotating −8° → 0°); triangles finish at 0.550 |
| 0.417 | 0.750 | Key glows fade in (left to α 0.6, right to α 0.35) |
| 0.483 | 0.750 | Left keys slide outward 20–24 px to rest, one after another (starts 0.483, 0.517, 0.550, 0.550, 0.550), each with a 2-blink flicker at 0.517, 0.533, 0.550, 0.583, 0.667 |
| 0.533 | 0.750 | Right key rows flick on top to bottom at 0.533, 0.550, 0.583, 0.617, 0.617, 0.650, 0.667, 0.683, 0.700, each rising from 50 units behind to rest |
| 0.533 | 0.750 | Top-left chips flick on with 3 blinks at 0.533, 0.617, 0.667 |
| 0.550 | 0.600 | Lens content switches on; back/close button fades 0.550–0.633 |
| 0.617 | 0.750 | Resource chip: 3 uneven blinks |
| 0.700 | 0.750 | Identity card, quit button, logo text switch on last |

Hub retract (`watch_out`, 0.333 s): all labels and chips fade out in the first 0.100 s, keys slide back inward within 0.067 s, the hub recedes and tilts forward to 50°, rings scale to 0. On close-to-tray the window is destroyed when the retract ends.

### 6.5 Performance contract (unchanged, binding)

- Finite animations only. No `repeat()`, no unconditional `request_animation_frame()`, no ambient loops. The game's 13.7 s idle ring drift (`watch_loop`) is deliberately **not** reproduced.
- **The single exception (2026-11-20, asked for by the user): the hub's production line** ([pages/52-hub-line.md](pages/52-hub-line.md)). It runs only while the hub is on screen, deployed, uncovered and in the active window, runs at the display's rate and redraws only the lens view (the hub around it is a cached view), never starts under `FxTier::Eco`, and stops at once when any of those ends.
- **The second exception (2026-11-20, asked for by the user): the performance page's production line** ([pages/21-perf-stage.md](pages/21-perf-stage.md)), under the same bounds: only while that section is on screen, uncovered and in the active window; at the display's rate; redrawing only the stage view (the page beside it is a cached view); never under `FxTier::Eco`. Nothing else may loop.
- Telemetry repaints are gated on generation counters; numerals glide at most `VALUE` per tick.
- Sweeps and indeterminate bars run only while their operation is running.
- Parallax and hover produce frames only in response to pointer events.
- Closing to tray destroys the window: 0 % UI CPU and GPU, no timers, no textures.
- Budgets from `.agents/skills/corepilot-performance/SKILL.md` apply to every component.

---

## 7. Rendering constraints (GPUI)

- Text is always axis-aligned. Perspective exists only in pre-rendered Blender sprites and in path geometry (rings, plates, lines). Do not fake tilted text.
- There is no blur and no backdrop filter. Translucent fills are flat.
- Available per element: opacity, relative offset, size, rectangular clip, box shadow (drop and inset), linear gradient fills on paths, affine transform on monochrome SVG icons only.
- Wipes are rectangular clips; rotations of rings are redrawn paths; "scale" of a group is done by laying it out at the scaled size.
- Static geometry (rings, grids, hatch, ticks) is built once and cached; never rebuilt in `render` or `paint` while idle.

---

## 8. Do / Don't

| Do | Don't |
|---|---|
| Put controls on ceramic plates and make the controls dark | Dark controls on dark panels with grey outlines |
| One yellow primary action; yellow as fill with `#050505` ink | Yellow outlines, yellow brackets, yellow text on light |
| Separate with a surface step, one hairline, or a 3 px bar | Box everything in a full border |
| Dock information to edges; keep the protagonist off-center | Centered symmetric dashboards of equal cards |
| Charts and telemetry on dark bands in both modes | Colored strokes on white |
| Give each hue one meaning | Yellow for values, charts, borders and highlights at once |
| Short, hard, directional motion with stepped flicker | Springy bounce, floating hover, ambient loops |
| Real codes, versions and counts in micro-text | Fake hex, fake coordinates, sci-fi filler |
| `—` when a sensor is unavailable | `0.0 °C` for a missing sensor |
