# Orbital Hub: watch-exact chrome

This page replaces, in [50-hub.md](50-hub.md): the ring, key and decoration rows of **O1**, all of
**O2**, the ring and key rows of **O6**, and the parallax paragraph of **O7**. Everything else in
50-hub.md stays (handlers, lens content, overlays, performance rules), with the positions given in
W6 below.

## W0. Principle

The hub chrome is no longer drawn from hand-written geometry. It is **generated from measurements of
the game's Watch menu**: every node's layout, depth, colour, alpha and animation curve is read from
the unpacked scene, projected through the camera the game really runs (W9: 40° vertical field of
view, world root 1.25 × the reference, eye 1854.55 canvas units; menu plane turned 22° / 1° / 3°)
to the settled pose, and written to
`crates/corepilot-ui/src/shell/watch_chrome_data.rs`. The painter only replays that data.

- **Never edit numbers by hand and never "improve" a shape.** If something looks wrong, report it;
  the generator is fixed and the file regenerated.
- Generator: `.tmp/keys/gen_watch.py` + `emit_watch.py` (to be moved to `assets/watch/`). Reference
  picture of the result at rest (dark, Chinese): `.tmp/keys/out/final.png`.
- Copyright boundary (same as the `endfield-ui` skill): only the language is taken. Simple geometric
  plates, rings and lines are re-drawn as flat polygons; the icons, the contour lines on the keys,
  the glows, the labels and the wordmark are CorePilot's own. No game texture, icon, logo or font
  file is in the repository.

## W1. Stage

- Design space: `DESIGN_W × DESIGN_H` = 1920 × 1080, x right, y down.
- `s = min(stage_width / 1920, stage_height / 1080)`; the design space is centred in the stage
  (the area between bezel and footer). `to_px(p) = stage_origin + offset + p × s`. No reflow: the
  whole hub scales as one picture. This replaces `tfm`, `ring_scale`, `left_band_metrics`,
  `right_tile_bounds`, `bottom_blade_bounds` and every other hub geometry function; delete them.
- `VERTS` are `[i16; 2]` in 1/`FIXED` design px. A polygon is `RINGS[i] = (first vertex, count)`.
  A `Layer` owns `rings` consecutive polygons starting at `first_ring`; they are filled **together,
  even-odd** (`PathBuilder::fill()` with `FillRule::EvenOdd`, one `add_polygon(points, true)` per
  ring, one `Path` per layer).

## W2. Painting

One `canvas` painter, in this order:

1. `EfStage(Field)` behind everything (as O1).
2. For each `Unit` of `UNITS`, in array order:
   1. its `glows` (`GLOWS[start .. start + count]`): the PNG `assets/` + `file` (embed with
      `include_bytes!`, decode once through the existing image cache), drawn into `bbox`
      (design px) with `window.paint_image`, tinted by drawing it as a white-with-alpha image at
      opacity `alpha` (the files are white; `rgb` is always white today);
   2. its `layers` (`LAYERS[start .. start + count]`), each as one path filled with
      `rgb` at `alpha` (multiplied by the unit's motion alpha, W4).
3. Labels of the keys (W3), then the wordmark: `window.paint_svg(to_px(box), key, Some(svg bytes),
   TransformationMatrix::unit(), color, cx)` with `WORDMARK.0` in `ink` (dark mode: `0xFFFFFF`).
4. CorePilot content (W6) as ordinary elements above the canvas.

Roles:

| `Role` | Painted |
|---|---|
| `Static`, `Deco` | always |
| `Shadow`, `Plate`, `Icon`, `IconShadow` | always; colour and offset follow the key state (W3) |
| `Focus` | only while the key has keyboard focus (yellow outline with halo); never on pointer hover |
| `Mark` | only while the key has something pending: `orb-rt-update` when an update is available (replaces the R7#9 dot), `orb-rt-gpu` while `gpu_oc_blocked`. It does not blink |

Light mode (`DIJIANG // ALABASTER`), applied when the layer colour is read:
- a `Static` or `Deco` layer whose `rgb` is achromatic (r = g = b) and brighter than `0x7F7F7F`
  is painted in `ef.ink` at the same alpha;
- `Shadow` layers are painted in `0x808080` at the same alpha;
- glows are not painted;
- the lens disc (unit `lens`, `Sub::Fill`) and every chromatic layer and every `Plate`, `Icon`,
  `Mark`, `Focus` layer are unchanged.

Caching: when no hub animation is running (deploy finished, no key transition in flight, sway at
rest) every layer path is built once per stage size and reused; a key in transition rebuilds only
its own unit; during deploy and during sway paths are rebuilt per frame. Nothing requests frames at
rest.

## W3. Keys

`KEYS` lists the 18 keys. `id` is the existing element id; keep its handler, navigation target and
`set_launch_vector` call (vector = centre of `hit_quad` − lens centre (990, 500)) exactly as today.

Hit testing: one transparent `div` per key covering the bounding box of its hit area; a pointer
event counts only if the point is inside `RINGS[hit_ring]` (even-odd point-in-polygon in design
space) when `hit_ring` is `Some`, else inside `hit_quad`. Cursor `pointer`.

Content per key: the `Icon` (and `IconShadow`) layers are CorePilot's icons already in the key's
perspective; the label is `LABELS[label]`: `zh` or `en` by the UI language, `(svg, box)`.

### States of `Left` and `Tile` keys (from the game's `Highlighted` / `Pressed` clips)

Let `h` = seconds since the pointer entered (stops counting at 0.1667).
`lerp_keys(TABLE, h)` = piecewise-linear value of a `[(time, value)]` table.

- `lift = lerp_keys(HOVER_KEY_LIFT, h)` depth units: **every** layer of the unit, and the label,
  move by `key.lift × lift` design px.
- `content = lerp_keys(HOVER_CONTENT_LIFT, h)`: `Icon` layers and the label move by a further
  `key.lift × content`.
- `b = lerp_keys(HOVER_BLINK, h)` (0, 1, 0, 1 at 0, 33, 67, 100 ms; linear between): `Plate`,
  `Icon` layers use `mix(rgb, rgb_hot, b)` at `mix(alpha, alpha_hot, b)`; the label uses
  `mix(label.rgb, label.rgb_hot, b)`. After 100 ms the key stays hot while hovered.
- Pointer leaves: all three values return to 0 linearly in `HOVER_RELEASE` (0.1 s).
- Pressed (button down): the Normal values at once (lift 0, content 0, `b` = 0): the key drops.
  Release while still over the key: restart the hover from `h = 0`.
- Drive `h` with `motion::clock((key id, "hov"), enter counter, 167 ms, …)` and the release with
  `motion::toward`; both are finite. With motion off the key is simply hot while hovered.

### `Top` keys (`orb-util-logs`, `orb-util-ram`, `orb-util-osd`)

Icon + underline, no label on the plate. `t = motion::toward((id, "hov"), hovered, 167 ms)`;
every layer uses `mix(rgb, rgb_hot, t)` (icon `0xEEEEEE → 0xFFFFFF`, underline grey → yellow).
- Each gets `overlay::tooltip` with the inventoried text of R2#1–3 (busy and on/off variants).
- Busy (`exporting_logs`, `quick_ram_busy`): underline at `rgb_hot`, icon at alpha 0.392.
- `orb-util-osd` while OSD is on: underline stays at `rgb_hot`.
- The R2 `EfButton`s of O4 are removed.

### `Blade` keys and `Quit`

`t = motion::toward((id, "hov"), hovered, 100 ms)`.
- Blade: `Plate` layers at alpha `× (1 + 0.25 t)` (clamped to 1), label and icon white, pressed
  alpha `× 0.78`.
- Quit (`orb-power-btn`): all layers alpha `× (1 + 0.25 t)`, pressed `× 0.78`. Its handler opens
  the O5 confirm bar as today. The `EfIconButton` of O4 bottom-left is removed.

## W4. Deploy and retract

`s = motion::clock("hub-deploy", activation counter, dur::SUMMON, …)` seconds (0 … 0.75). Every unit
has `deploy: Motion`; apply to the whole unit (layers, glows, label):

| Field | Meaning at time `s` |
|---|---|
| `alpha: &[(t, a)]` | unit opacity = piecewise-linear over the keys; before the first key: its value; after the last: its value; empty = 1 |
| `slide: (t0, t1, dx, dy)` | offset = `(dx, dy) × (1 − seg(s, t0, t1, E))`; all zero = none |
| `scale: (t0, t1)` | the unit is scaled about the lens centre (990, 471) by `seg(s, t0, t1, E)`; `(0, 0)` = none |
| `spin: (t0, t1, deg)` | the unit is rotated about the lens centre by `deg × (1 − seg(s, t0, t1, E))`, as a rotation in the menu plane: rotate in design space after dividing `y − 471` by `0.927` and multiply back afterwards |

Whole-hub approach of O6 (`scale 0.86 → 1`, `squash`) stays and is applied on top, about (990, 471).
Units without their own motion (`lens`, `tech`, `stars`, `deco_misc`) fade in with
`seg(s, 0.20, 0.617, E)`.

Retract (`retract: Motion`, `r = motion::clock("hub-retract", …, dur::DISMISS)`, 0 … 0.333): same
fields with the reversed meaning documented on `Motion` in the data file. Used only for tray / quit.

## W5. Camera sway (the menu floats)

Tiers `Tactical` and `Overdrive`; never in `Eco`. This replaces the fixed pixel offsets of O7.

- Pointer position over the stage → `x, y ∈ [−1, 1]` (x right, y up).
- Target `yaw = SWAY_YAW_MAX × hermite(SWAY_YAW_CURVE, x)`, `pitch = SWAY_PITCH_MAX ×
  hermite(SWAY_PITCH_CURVE, y)` (cubic Hermite through the `(position, value, slope)` keys).
- The current angles follow the target by elapsed time: `now += (to − now) × (1 − e^(−dt/τ))`,
  `τ = SWAY_TIME / 6`, landing exactly on the target within 0.002°. (2026-11-21: the measured
  `t (2 − t)` ease over `SWAY_TIME`, restarted on every target change, trailed a moving pointer by
  about SWAY_TIME / 2; the user called it 不跟手. A single jump still settles in about SWAY_TIME.)
- Every layer, glow and label is shifted by `sway[0..2] × yaw + sway[2..4] × pitch` design px,
  rounded to whole device pixels. Layers at different depths shift by different amounts: that is
  the thickness of the plates.
- CorePilot content elements (W6) shift with the `lens` unit's first layer.
- Frames are produced only while the pointer moves or the follow is in flight. Pointer leaves
  the window: target 0, 0.

## W6. CorePilot content in the design space

| Content (50-hub section) | Place (design px) |
|---|---|
| Diorama sprite and module hit boxes (O0, O3) | square of side 820 centred at (990, 505) |
| Module callouts (O3) | as today relative to the diorama square |
| Title strip R8 (O3) | centred at (990, 760) |
| Hazard chips R2#4–7 (O4 top-left hazard row) | one centred row, baseline y = 84, centre x = 990, gap 6 |
| Clock dock R3 (O4 top-right) | inside the `card_tr` frame: content box x 1372, y 24, width 452 (cells: `EfCells.cell` width from 452 instead of 252) |
| Identity dock R11#2–6 (O4 bottom-left, without the power button) | x 236, y 872, width 264 |
| Power-plan dock R13 (O4 bottom-right) | x 1470, y 820, width 380 (`EfSegmented.width(380.0)`) |
| `COREPILOT` (O4 bottom-centre) | removed: the wordmark of the data file replaces it |

All sizes above are multiplied by `s`; text inside the docks keeps its token sizes multiplied by
`max(s, 0.75)`.

### W6 Revision A (2026-11-20): docks sit in the game's own slots

Found on the first screenshot: the clock dock was taller than the banner frame, so the core-load
cells crossed the frame's lower edge and the OPTIMIZE row covered the first row of tiles. The table
above is replaced for the clock dock by the rows below; everything else in it stays.

| Content | Game slot | Place (design px, before `× s`) |
|---|---|---|
| Clock dock | the banner card (`BannerCell` quad (1371,13) (1811,−9) (1830,124) (1384,145)) | box x 1384, y 14, width 427, height 110, `overflow_hidden`. A row, bottom-aligned, gap 14: **left** the core-load cells in a block 250 wide (`core_grid(count, 250 × s)`; hidden when there are no cores); **right** (`flex_1`, right-aligned column, gap 4): `EfMicroTag` "SYS CHRONOMETER", the time, the date, exactly as today. Nothing else is in this dock. |
| Recorder / OSD status chip (`orb-rec-status-pill`) | the wallet capsules above the lens | its own centred row: centre x 990, bottom edge y 60. Same chip, same text, tone and click as today. Opacity: the dock fade. |
| Hazard chips | under them | centred row, centre x 990, bottom edge y 100 (was 84), gap 6. |
| OPTIMIZE switch (`orb-opt-toggle`) | the stamina capsule at the lens's upper left | a capsule at x 566, y 134, width 327, height `max(56 × s, 34)` px: `rounded_full`, fill `chip_fill`, 1 px border `ring_line`, padding-x `max(16 × s, 10)`, row centred vertically, gap 8: the label "OPTIMIZE" (`dock_text(EfText::Label, …)` in `on_dark`), a flex spacer, the same `EfToggle` with the same handler. Opacity: the dock fade. It moves with the lens sway like the other docks. |

`CLOCK_DOCK` becomes `[1384, 14, 427, 110]`; `HAZARD_ROW` y becomes 100; add `STATUS_ROW = [990, 60]`
and `OPT_DOCK = [566, 134, 327, 56]`. Rewrite `orbital_hub_core_grid_fills_the_dock` for the 250 wide
block. No handler, id, text or condition changes.

**Resize.** The stage must refit whenever its measured size changes (drag-resize, maximize, restore
from the tray, a move to a monitor with another scale): the frame after the size changes is laid out
with the new `s`, and every cached `UnitGeo` built for the old stage is rebuilt. Trace the path from
the prepaint measurement to `Stage::new` and to the geometry cache key; if a size change can leave
the old stage in use (seen once: a window resized from 1346 × 853 to 1060 × 680 logical before its
first frame kept the old scale), fix it there. Add a unit test for the pure part (the cache key or
the comparison that decides a rebuild).

**Corrections to the text above** (the code already does this; no code change): the glow rasters
carry their own colour and every `Glow.rgb` is `0xFFFFFF`; `Unit` has no `bbox` field any more; the
units that only fade in (W4) are the ones whose `deploy` motion is empty in the data; a key's hover
release is the linear 0.1 s blend from the values shown at that moment.

### W6 Revision B (2026-11-20): the third-generation diorama

The diorama sprites were rebuilt (`assets/blender/model_orbital.py`, third generation): the compute
tower and the cooling stack now stand in the back row, the storage stash and the render array in
front, and a front unit may cover part of a back one. `orbital_meta.json` keeps its schema; rects,
hit boxes and anchors are new. Two constants of `HubModule` follow the new arrangement:

- `PAINTER_ORDER = [Cpu, Thermal, Disk, Gpu]` (back to front). Sprites, hit boxes and everything
  else that iterates the modules in paint order use it, so a front unit's hit box lies above a back
  unit's.
- `callout()` in legacy lens units `(dx, dy, w, h)`:

| Module | Block | Where it sits |
|---|---|---|
| `Cpu` | `[-224.0, -80.0, 90.0, 30.0]` | left of the tower |
| `Thermal` | `[126.0, -96.0, 98.0, 32.0]` | right of the stack, clear of its mast |
| `Disk` | `[-168.0, 108.0, 90.0, 30.0]` | below the stash |
| `Gpu` | `[78.0, 98.0, 92.0, 32.0]` | below the array (unchanged) |

Nothing else changes: ids, handlers, texts, leaders (they still end on the module's anchor from the
manifest) and motion stay. Update any test that pins the old order or the old blocks.

### W6 Revision D (2026-11-20): the diorama is a working line

The lens is painted in the layers of [52-hub-line.md](52-hub-line.md) section L5 (the core and the
conveyors are layers of their own now), and the line of that page runs in it. Painter order of the
unit sprites, callouts and hit boxes stays as in Revision B.

### W2 Revision C (2026-11-20): light mode, content on the dark surfaces

Found on the first light-mode screenshot (`.tmp/shots/h1/hub_b_light.png`): the lens disc and the
banner card stay dark in ALABASTER (W2), but the content CorePilot draws on them took the light
palette's inks, so it was dark on dark: callout labels and values, the title strip, the wordmark,
the time and date, the status chip. The two idle `Top` keys were pale grey on the pale stage.

Rule: **what sits on the lens disc or on the banner card is drawn with `Ef::dark()` in both
palettes.** That is:

| Content | Change |
|---|---|
| Module callouts (label, value, unit, bar, leader dots) | every colour from `Ef::dark()` |
| Title strip (title and sub line) | `Ef::dark()` inks |
| Wordmark | `Ef::dark().ink` |
| Clock dock (time, date) | `Ef::dark()` inks; `EfMicroTag` and `EfCells` already are pinned |
| Status chip row and hazard row | `EfChip::dark(true)` (new builder option, below) |
| OPTIMIZE capsule | already pinned; no change |
| Host dock, power-plan dock | they sit on the stage, not on the lens: they keep `Ef::of(cx)` |

`Top` keys in the light palette: their `Icon` layers are drawn in `ef.ink` at rest and when hot (the
underline keeps `#6C6C6C` → `yellow_line`); the busy blink and the latched rule are unchanged. Dark
palette: no change.

New in `ef::data` (API.md, `EfChip`): `pub fn dark(self, pinned: bool) -> Self`. When pinned, every
colour of the chip (fill, ring, dot, label, hover) comes from `Ef::dark()` instead of `Ef::of(cx)`;
default `false` = today's behaviour. Same pattern as `EfKeycap::dark` / `EfInput::dark`.

## W7. Module wiring

- `shell/mod.rs`: add `mod watch_chrome_data;`.
- Glow files are in `crates/corepilot-ui/assets/watch/`.
- Icons are layers already; the hub no longer calls `endfield_icon` for keys.
- Tests (pure functions, no window): point-in-polygon on a known key (centre of `hit_quad` of
  `orb-left-cpu` is inside its ring, a point 400 px away is not); `lerp_keys(HOVER_BLINK, 0.05)`;
  every `Key.unit` < `UNITS.len()`; every layer's rings are within `RINGS`; every ring within
  `VERTS`.

## W8. Acceptance

A screenshot of the hub at a 1920 × 1080 stage, dark theme, Chinese, deploy finished, pointer
outside the window, must match `.tmp/keys/out/final.png` in the position and shape of every key,
ring and line (the lens interior and the docks differ: they hold CorePilot content).

## W9. Revision E (2026-11-20): the real camera

The first bake projected the scene through the serialized camera (15.3818°). The game overwrites
that at run time. Measured on a real 4K capture (43 landmarks, 2.8 px rms), the camera is:

- **40° vertical field of view**, the world root spanning **1.25 ×** the 1920 × 1080 reference
  (2400 × 1350 canvas units fill the screen), eye **1854.55** canvas units from the canvas plane;
- `k = 1854.55 / (1854.55 + z) / 1.25`, `screen = (960 + x · k, 540 − y · k)`.

The generator uses it now, and `watch_chrome_data.rs` and `assets/watch/glow_*.png` are regenerated
(same declarations and table shapes; only numbers differ). **Both are already in the tree; they are
generated files and are not edited by hand.** Under the wider lens the disc is smaller and sits
lower, the banner card is smaller and lower, the top keys sit lower, and the right tiles reach the
stage's right edge, as they do in the game.

The same regeneration takes the **rest pose from the entrance clip's last key** instead of the
serialized prefab: six groups of the middle decoration (the out ring with its dots, the two outer
arcs, the six triangles, the blue ring, the yellow line arcs, the ring mesh) are serialized turned
14.5° about the lens axis, and the clip ends them unturned. Checked against a second, independent
bake of the same scene: 408 of 442 drawables agree within 1 px; the rest are run-time content
CorePilot does not draw (wallet, power, the game's own icon sprites). In the game those groups
then keep swaying slowly; CorePilot shows them where the entrance leaves them (the line is the
hub's one ambient loop).

Not built, recorded for a later decision (game data, clip `watch_loop`): a loop of 13.683 s turns
five of those groups (out ring, outer arcs, triangles, blue ring, yellow line arcs) about the lens
axis from 0 to +15° and back as a linear triangle wave (2.19°/s, turning at 6.84 s), and the ring
mesh from 0 to −25° and back: `angle = A × (1 − |2 × frac(t / 13.683333) − 1|)`. Building it means
those groups are redrawn every frame, so it has to be weighed against the frame cost of
52-hub-line.md Revision D.

CorePilot's own constants in `shell/orbital_hub.rs` follow. Everything on the lens disc moves with
the disc (old disc centre (990.6, 488.2), width 1000.7 → new centre (989.2, 521.4), width 914.9:
scale 0.914); every dock on a plate moves with its plate. These values replace the ones in W3, W4,
W6 and W6 Revision A; nothing else in those sections changes.

| Constant | Was | Is | What it is |
|---|---|---|---|
| `PIVOT` | `[990.0, 471.0]` | `[989.0, 473.0]` | projection of the ring pivot: centre of unit `scale` and `spin` (W4) and of the whole-hub approach |
| `LENS_CENTRE` | `[990.0, 500.0]` | `[989.0, 540.0]` | centre of the amber ring: origin of the launch vectors (W3) |
| `DIORAMA_C` | `[990.0, 505.0]` | `[989.0, 537.0]` | centre of the diorama square |
| `DIORAMA` | `820.0` | `750.0` | side of the diorama square |
| `TITLE_C` | `[990.0, 760.0]` | `[989.0, 770.0]` | centre of the title strip |
| `STATUS_ROW` | `[990.0, 60.0]` | `[989.0, 138.0]` (E2; first `130.0`) | status chip row: centre x, bottom edge y |
| `HAZARD_ROW` | `[990.0, 100.0, 6.0]` | `[989.0, 175.0, 6.0]` (E2; first `167.0`) | hazard row: centre x, bottom edge y, gap |
| `CLOCK_DOCK` | `[1384.0, 14.0, 427.0, 110.0]` | `[1359.0, 54.0, 385.0, 95.0]` | the box inscribed in the banner card (`BannerCell` quad (1339,54) (1744,35) (1779,149) (1359,169)) |
| `OPT_DOCK` | `[566.0, 134.0, 327.0, 56.0]` | `[601.0, 198.0, 299.0, 51.0]` | OPTIMIZE capsule: x, y, width, height |
| `HOST_DOCK` | `[236.0, 872.0, 264.0]` | `[195.0, 918.0, 264.0]` | right of the quit key (its box is now x 92..167, y 880..950), below the deco tick at (298, 908) |
| `PLAN_DOCK` | `[1470.0, 820.0, 380.0]` | `[1466.0, 826.0, 380.0]` (E2; first `1490.0`) | under the right tiles |

Unchanged on purpose: `PLANE` (0.927 = cos 22°, the plane did not turn), `LEGACY_DIORAMA`, the
callout table (it is relative to the diorama square and scales with it), `CORE_BLOCK` (the block
already narrows to what the clock column leaves), `OPT_PAD`, `OPT_GAP`, `OPT_MIN_H`, `OPT_MIN_PAD`,
`MODULE_LIFT`, every duration and the whole-hub approach `0.86 → 1`, which now scales about the new
`PIVOT`.

Doc comments that state one of the old numbers are corrected with it. A test that pins an old
number is updated to the new one; a test that uses the pivot as a fixed point takes it from
`PIVOT`. No handler, id, text, colour, condition or motion changes.

### W9 E3 (2026-11-21): the clock dock lies in the card's perspective

The banner card is a perspective quad; upright rows and level text on it read as pasted on
(user: "为什么这个卡片是歪的你还要硬把正的文字塞进去"). The dock is no longer elements. It is
one canvas, `shell/hub_card.rs`:

- The content is laid out on the card as if it lay flat (`FLAT` = 413 × 118, the mean length of
  the quad's opposite edges; `PAD_X` 14 leaves the 385 `core_block` plans the row with), with the
  hub's existing decisions (`core_block`, `tag_fits`, text scale `max(s, 0.75)`), then projected
  through the homography of the `BannerCell` quad. The card's data is untouched.
- Core cells are filled polygons (track `band`, bar `hue(Cpu)` at 0.5, 2 px top line), three
  paths for the whole grid.
- Text is set glyph by glyph from outlines: `card_glyphs.rs`, generated from HarmonyOS Sans Bold
  by `.tmp/tools/gen_card_glyphs.py` (digits in their tabular forms). Each glyph is one SVG
  sprite drawn through the projection's local slope at its centre, positioned to a fraction of
  a device px by the sprite's transform. GPUI can transform a sprite, not a text run.
- The dock moves with the card under camera sway (the card unit's first layer's `sway`), not with
  the lens as before. Colours are `Ef::dark()` in both palettes, as W2 Revision C says.

### W9 E1: the clock tag gives way before the core cells are covered

The banner card is narrower now (385 instead of 427). The clock column is as wide as its widest
line, and that is the `SYS CHRONOMETER` tag, which does not scale (about 130 px). At the minimum
window (1060 × 680, `s` = 0.552) with 32 logical cores the box is 212.6 px: 7.7 gap + 130 column
leaves 74.8 px, less than the narrowest block (16 × 2 + 15 × 4 = 92 px), so the tag would run over
the cells. The tag is a caption; the cells and the time are content. So the tag gives way:

```rust
/// True when the clock column keeps its tag: there are no cores, or the core-load block still
/// fits at its narrowest beside a column `clock_w` px wide (W9 E1).
fn tag_fits(cores: usize, s: f32, clock_w: f32) -> bool {
    if cores == 0 {
        return true;
    }
    let (cols, _) = core_grid(cores, CORE_BLOCK * s);
    let narrowest = cols as f32 * MIN_CELL_W + CELL_GAP * (cols - 1) as f32;
    (CLOCK_DOCK[2] - CLOCK_GAP) * s - clock_w >= narrowest
}
```

In the hub's render, where `clock_w` is measured today:

- `full_w` = the widest of the three lines (tag, time, date), `ceil`ed: today's `clock_w`.
- `bare_w` = the wider of the time and the date lines, `ceil`ed.
- `tag = tag_fits(tel.per_core.len(), stage.s, full_w)`.
- `clock_w = if tag { full_w } else { bare_w }`; `core_block(.., clock_w)` as today.
- The clock column holds the `EfMicroTag` only when `tag` is true; the time and the date are
  always there. Nothing else in the dock changes; `core_block` itself does not change.

Tests (in the existing `orbital_hub_core_block_gives_way_to_the_clock`, whose minimum-window case
goes back to the real column of 130 px; the 110 px stand-in is removed):

- `tag_fits(32, 1.0, 130.0)`, `tag_fits(32, 0.701, 130.0)`, `tag_fits(0, 0.3, 500.0)` are true;
  with `s = 1060.0 / DESIGN_W`, `tag_fits(32, s, 130.0)` is false and `tag_fits(32, s, 92.0)` is
  true.
- At that `s`, beside the bare column of 92 px the block fits the box:
  `core_block(32, s, 92.0)` gives 16 columns, cells at least `MIN_CELL_W` wide, and
  `width + CLOCK_GAP * s + 92.0 <= CLOCK_DOCK[2] * s`.
- The remaining assertions of that test (the `s = 1` lines, "no cores, no block", the
  `MIN_CELL_W` clamp cases with 160 px) stay as they are.

### W9 E2: four findings on the first captures with the real camera

Captures `.tmp/shots/e/hub_dark.png`, `hub_light.png`, `hub_min.png` (the tree after E and E1,
with the rest pose of the entrance clip).

1. **The wordmark is on the stage now, not on the lens disc.** It sits under the disc (design y
   1022 to 1054), so in the light palette `Ef::dark().ink` is white on the pale stage and cannot
   be read. Its colour becomes the stage's ink: in `orbital_hub.rs`, the `wordmark` `LabelPaint`
   takes `ef.ink.opacity(dock_alpha)` instead of `pinned.ink.opacity(dock_alpha)`. This replaces
   the "Wordmark" row of W2 Revision C. Dark palette: no visible change.
2. **A triangle now rests at the top of the ring** (design (918, 75), reaching down to y 100) and
   the dark disc starts at y 127 there: the status chip sat with its dot on the disc's very edge,
   under the triangle's tip. Both rows move down 8: `STATUS_ROW = [989.0, 138.0]`,
   `HAZARD_ROW = [989.0, 175.0, 6.0]`.
3. **A dot of the out ring now rests at design (1865, 910)**, on the right end of the power-plan
   control. The dock moves left 24: `PLAN_DOCK = [1466.0, 826.0, 380.0]` (right edge 1846).
4. **At the minimum window the title strip runs into the GPU callout.** The strip's two lines are
   set at their token sizes at every stage size, while the callouts around it move in with the
   diorama. Below the stage scale the layout was tuned at, the strip's text now scales with the
   stage:
   - `orbital_hub.rs`: `const TITLE_REF_S: f32 = 0.7;` (stage scale of the default window,
     1346 / 1920) and, in `LensFeed`, a new field
     `/// Scale of the title strip's text (W9 E2): 1 at and above the default stage, down to
     `DOCK_TEXT_MIN`.` `pub title_k: f32`, written by the hub's render as
     `(stage.s / TITLE_REF_S).clamp(DOCK_TEXT_MIN, 1.0)`. (`LensFeed::default()` gives 0; the
     hub writes the field on every render like the others.)
   - `hub_lens.rs`: the strip's two `ef_text` lines get
     `.text_size(px(style.size() * feed.title_k))` with their own style (`EfText::Section`,
     `EfText::Label`), as `dock_text` does for the docks. The strip's box, gap and position do
     not change.
   - Pure helper with a test, in `orbital_hub.rs`:
     `fn title_k(s: f32) -> f32 { (s / TITLE_REF_S).clamp(DOCK_TEXT_MIN, 1.0) }`:
     `title_k(1.0) == 1.0`, `title_k(0.7) == 1.0`, `title_k(1060.0 / 1920.0)` is within 1e-3 of
     0.7887, `title_k(0.2) == DOCK_TEXT_MIN`.

Tests that pin `STATUS_ROW`, `HAZARD_ROW` or `PLAN_DOCK` follow the new values. Nothing else
changes.

Acceptance: as W8, against the regenerated `.tmp/keys/out/final.png`; the docks sit as in
`.tmp/shots/cam40/hub_dark.png` (made with these values except `HOST_DOCK` y, which was 889 there
and put the deco tick across the host name).
