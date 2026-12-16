# Orbital Hub

Family "watch terminal": the game's ESC terminal. A ring lens in the middle holds the hardware
diorama; keys fan out to the left, tile keys stack on the right, two blade keys sit under the lens;
status docks in the four corners. Motion follows `watch_in01` exactly (MASTER.md 6.4).
Global rules: `00-global-shell.md` section G. Inventory: `orbital_hub.md` (rows `R1#…`).
Source: `shell/orbital_hub.rs`, sprites through `model_assets.rs`.

No `Primary` button on this screen: the keys are the actions.

> **Superseded parts.** The rings, keys and decoration of O1, all of O2, the ring and key rows of O6 and the
> parallax paragraph of O7 are replaced by [51-hub-watch.md](51-hub-watch.md) (chrome generated from
> measurements of the game's Watch menu). Where the two pages disagree, 51 wins.

## O0. What stays

- The design coordinate system (`tfm`), ring centre, `ring_scale`, and every geometry function that
  places things: `left_band_metrics`, `right_tile_bounds`, `bottom_blade_bounds`,
  `orbital_callout_bounds`, `orbital_diorama_rect`, `compute_subrect_bounds`.
- All handlers, navigation targets, telemetry reads, generation gating, the cached-path branch, and
  the sprite draws (R1#24–25: the sprites are new AIC-style renders with the same file names and the
  same `orbital_meta.json` schema).
- Hit boxes R4 (transparent), with their hover and click behaviour.

## O1. Stage

Root: `EfStage(Field)` (replaces R1#1). The hub painter draws on top of it, in this order. `c` is the
ring centre, radii are today's design radii.

| Rows | New painting |
|---|---|
| R1#5 | lens floor: filled circle, `stage_floor` |
| R1#12 | lens bezel: full circle, 3 px, `line_strong` |
| R1#14 | amber lens ring: full circle 6 px outside the bezel, 2 px, `amber_ring`; plus the yellow line pair: two 3 px `yellow_line` arcs of 40° centred on 0° and 180° at the outer ring radius |
| R1#4, #26 | main ring: `shape::paint_tick_ring(c, r_main, 36, 6.0, ring_line)` |
| R1#16 | telemetry arcs (CPU, GPU, RAM): tracks 3 px `ring_line`; value arcs 3 px in `ef.hue(EfHue::Cpu)`, `ef.hue(EfHue::Gpu)`, `ef.hue(EfHue::Vram)`; sweep = value, gliding with `motion::glide` |
| R1#20 | outer ring: the five arcs, 1.5 px, `ring_line` |
| R1#7, #19 | outer deco: the four registration crosshairs as `shape::paint_crosshair(…, 9.0, ring_line)` and the six triangles as solid 6 px triangles in `ring_line` |
| R1#21 | left keys: each annular band filled `mix(plate, plate_hover, t)` with a 1 px `plate_edge_top` line on its outer arc and a 3 px inner-arc notch `mix(plate_notch, yellow_line, t)`; pressed fill `plate_pressed` |
| R1#22 | right tile keys: `shape::paint_plate(bounds, shape::ROW_CUT, mix(plate, plate_hover, t), plate_edge_top, plate_edge_bottom)` plus a 3 px left notch as on `EfPlate`; pressed fill `plate_pressed` |
| R1#18 | blade keys: the blade path filled `mix(plate, plate_hover, t)`, 1 px `plate_edge_top` on its top edge; pressed `plate_pressed` |
| R1#28 | hovered or selected module: `shape::paint_corner_marks(module hitbox, 10.0, 1.5, o, yellow_line)` where `o` travels 12 → 4 px over `dur::SELECT` |
| R1#30 | leaders: `shape::paint_dotted_line(module anchor, callout, 2.0, 4.0, ring_line)` |

`t` is `motion::toward(key id, hovered, dur::HOVER_COLOR)` of that key.
**Removed** (painting and the code that builds it): R1#2, #3, #6, #8, #9, #10, #11, #13, #15, #17, #23, #27, #29, and every gradient, glow, halo, gold fill and shadow copy in the remaining rows.

## O2. Keys

Each key keeps its hit `div`, id and handler. Content: a 18 px icon in `plate_icon` and the label in `EfText::Tab`, `plate_ink`, laid out as today.
- Hover (`[GA]`): fill and notch as in O1; the icon uses `motion::hover_icon` (scale 1.107 and the double blink); the key moves 3 px × `t` outward (left keys: away from the centre along their radius; right tiles: +x; blades: +y).
- Press: `plate_pressed` for as long as the button is down.
- Click: the key records its launch vector with `set_launch_vector(cx, key centre − ring centre)` (00-global-shell S5) and then runs its existing handler. Nothing else is animated on click.
- Left keys R5#1–4, right tiles R7#1–8, blades R9#1–2 (R10#2–3). R7#9: `EfBadge::new(Dot)` at the tile's top-right corner, inset 6 px.
**Removed**: R10#1.

## O3. Lens content

- Sprites R1#24–25 unchanged. Module callouts (R6#1–4): `EfCallout::new(title, value).hue(Disk → EfHue::Disk, Thermal → EfHue::Temp, Cpu → EfHue::Cpu, Gpu → EfHue::Gpu).anchor(module anchor).at(today's callout position)`; each keeps its transparent click target with the existing handler.
- Title strip (R8): R8#1 in `EfText::Section`, `ink`; R8#2 in `EfText::Label`, `ink_secondary`; centred as today.

## O4. Corner docks (no boxes, no underplates)

**Top-left (R2)**: `v_flex` gap 8 at design (50, 34).
- Row, gap 6: R2#1 and R2#2 as `EfButton` `Light` `Small` with their icons, `.busy` while running (busy labels as inventoried); R2#3 as `EfButton::new("orb-util-osd", current label, Light).size(Small)`.
- Hazard row (R2#4–7), gap 6: `EfChip::new(id, text, Status).tone(Danger)` (R2#7: tone `Notice`); a chip that appears plays `motion::flicker(…, 3, 0, cx)`.

**Top-right (R3)**: `v_flex` gap 8, width 252, at design (716, 34), items end.
- `EfMicroTag::new("SYS CHRONOMETER")` (R3#2). R3#4 in `EfText::ChamberTitle`, `ink`, tabular; R3#3 in `EfText::Counter`, `ink_secondary`.
- R3#5: `EfCells::new("orb-cores", per-core loads, EfHue::Cpu).columns(logical cores when ≤ 16, else half of them rounded up).cell((252 − 4 × (columns − 1)) / columns, 20.0)`.
- Row, gap 8, items centred: `OPTIMIZE` in `EfText::Label`, `ink_secondary`; `EfToggle::new("orb-opt-toggle", on)` (R3#6); spacer; R3#7 as `EfChip::new("orb-rec-status-pill", text, Status)` with tone `Danger` while recording, else `Ok`, clickable as today.
- **Removed**: R3#1 and the card's fill and border.

**Bottom-left (R11)**: `h_flex` gap 10, items centred, at design (50, 504).
- R11#1: `EfIconButton::new("orb-power-btn", Power, Dark).big()`.
- Identity, `v_flex` gap 4, width 264: `EfMicroTag::new("SYSTEM HOST")` (R11#2); row, gap 8, baseline: R11#4 in `EfText::Section`, `ink`, truncated; R11#3 as `EfChip` `Code`. R11#5 in `EfText::Counter`, `ink_secondary`. R11#6: `EfProgress::new("orb-headroom", fraction, Bar)` with the inventoried thresholds as `.warn_at` / `.danger_at`.
- **Removed**: R11#7, R11#8.

**Bottom-right (R13)**: `v_flex` gap 6, width 252, at design (716, 534).
- Row, items centred: R13#2 in `EfText::LabelCjk`, `ink_secondary`; spacer; R13#4 as `EfChip::new("orb-plan-state", text, Status)` (tone `Notice` while switching, else `Ok`).
- `EfSegmented::new("orb-power-plan-seg", 3 options R13#5, selected).width(252.0)`, `.disabled(true)` while switching.
- R13#6 (only while switching): `EfProgress::new("orb-plan-apply", 0.0, Indeterminate).height(2.0)`.
- **Removed**: R13#1, #3, #7, #8.

**Bottom-centre (R12)**: `COREPILOT` in `EfText::Crumb`, `ink_muted`.

## O5. Overlays

- O1: `EfScrim::new("orb-power-scrim")` (click and Escape run the O1#5 handler) holding `EfConfirmBar::new("orb-power-confirm", O1#1 title).desc(O1#2 text).cancel_label(O1#3 text).confirm_label(O1#4 text).danger(true)` with the existing two handlers. **Removed**: O1#5 button.
- O2: the `window.push_notification` calls stay as they are (their look comes from the remapped theme json).

## O6. Deploy (exact)

`s = motion::clock("hub-deploy", activation counter, dur::SUMMON, window, cx)` seconds; `E` = `CubicBezier::STANDARD`; `seg` and `flick` are `motion::seg` / `motion::flick`. When motion is off `s` is 0.75 at once and everything is at rest. The cached-path branch is used only when `s >= 0.75`.

Whole-hub transform, applied to every hub position `p` and radius `r` (docks excluded):
`scale = 0.86 + 0.14 × seg(s, 0.0, 0.75, E)`;
`squash = 0.82 + 0.18 × seg(s, 0.40, 0.55, E) + 0.005 × (seg(s, 0.55, 0.62, E) − seg(s, 0.62, 0.75, E))`;
`p' = (c.x + (p.x − c.x) × scale, c.y + (p.y − c.y) × scale × squash)`; rings are drawn as ellipses with radii `(r × scale, r × scale × squash)` (a private ellipse-arc builder in the hub; at rest they are circles).

| Element | Animation |
|---|---|
| amber lens ring | radius × `seg(s, 0.0, 0.55, E)` |
| main ring | radius × `seg(s, 0.0, 0.667, E)`; first tick angle −35° × (1 − that); opacity × `flick(s, 0.55, 2)` once `s ≥ 0.55` |
| telemetry arcs | radius × `seg(s, 0.0, 0.75, E)`; start angle +80° × (1 − that) |
| yellow line pair | radius × `seg(s, 0.133, 0.70, E)`; angle −60° × (1 − that) |
| outer deco | opacity `seg(s, 0.20, 0.617, E)` |
| outer ring | radius × `seg(s, 0.283, 0.70, E)`; angle −8° × (1 − that) |
| left keys 1–4 | inward offset 22 px × (1 − `seg(s, start, 0.75, E)`) with starts 0.483, 0.517, 0.550, 0.550; opacity `flick(s, f, 2)` with f = 0.517, 0.533, 0.550, 0.583 |
| blade keys 1–2 | upward offset 22 px × (1 − `seg(s, 0.550, 0.75, E)`); opacity `flick(s, 0.667, 2)` |
| right tiles 1–8 (top to bottom, left column first in each row) | x offset −26 px × (1 − `seg(s, start, 0.75, E)`); opacity `flick(s, start, 2)` with starts 0.533, 0.550, 0.583, 0.617, 0.617, 0.650, 0.667, 0.683 |
| top-left buttons 1–3 | opacity `flick(s, f, 3)` with f = 0.533, 0.617, 0.667 |
| lens content (sprites, callouts, title strip, module marks) | opacity `seg(s, 0.55, 0.60, motion::EASE)` |
| hazard chips | opacity `flick(s, 0.617, 3)` |
| top-right, bottom-left, bottom-right and bottom-centre docks | opacity `seg(s, 0.70, 0.75, motion::EASE)` |

## O7. Retract and parallax

- Retract runs only for "minimize to tray" and "quit" (O1): `r = motion::clock("hub-retract", sequence, dur::DISMISS, …)`; docks, labels and chips at opacity `1 − seg(r, 0.0, 0.10, EASE)`; keys return by their deploy offsets over `seg(r, 0.0, 0.067, E)`; rings' radius × `1 − seg(r, 0.067, 0.333, E)`. The existing tray / quit action runs when `r` reaches 0.333 s. Chamber navigation does not wait for it (the shell swap handles the exit).
- Overdrive only: mount `ParallaxTracker::new("hub-parallax")` as the first child of the hub root, and call `motion::parallax("hub-parallax", …)` in the same render function (no element with an `.id()` between them). Offsets from the returned `(x, y)`: rings ±6 px, lens content ±3 px, keys ∓4 px, docks ∓8 px.

## O8. Performance

Static geometry is cached exactly as today once the deploy clock has ended; hover changes repaint only through `motion::toward` (finite); nothing on this screen requests frames while idle; telemetry repaints stay generation-gated.
