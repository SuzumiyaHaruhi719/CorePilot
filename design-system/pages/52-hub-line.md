# L. The hub's production line

Files: `crates/corepilot-ui/src/shell/hub_line.rs` (new, pure), `crates/corepilot-ui/src/shell/mod.rs`,
`crates/corepilot-ui/src/model_assets.rs`, `crates/corepilot-ui/src/shell/orbital_hub.rs`.
Asked for by the user on 2026-11-20: the conveyors move, every unit has its own working motion,
and every unit really puts its own product on its conveyor and sends it to the protocol core.
The game's base works the same way: facilities feed products over belts into the core.

Everything on this page happens inside the lens diorama of the hub (51-hub-watch.md W6). Layout,
docks, callouts, hit boxes, deploy, retract and sway do not change.

## L0. Assets (generated; never edit by hand)

`assets/blender/model_orbital.py` writes them to `crates/corepilot-ui/assets/models/`, all on the
960 x 960 diorama canvas, all in the one dark palette of the lens:

| File | What |
|---|---|
| `orbital_base.webp` | the deck (the core and the conveyors are no longer in it) |
| `orbital_core.webp` | the protocol core |
| `orbital_core_pulse.webp` | the parts of the core that light up when a product arrives, drawn over the core |
| `orbital_core_anim.webp` | atlas of the core's working motion, 1 row |
| `orbital_{cpu,gpu,disk,thermal}_{idle,active}.webp` | the unit sprites, as before |
| `orbital_{id}_anim.webp` | atlas of that unit's working motion, 2 rows: row 0 over the idle sprite, row 1 over the active sprite |
| `orbital_belt_{id}.webp` | that unit's conveyor |
| `orbital_belt_{id}_anim.webp` | atlas of that conveyor's moving chevrons, 1 row |
| `orbital_item_{id}.webp` | that unit's product, as it looks half way down its conveyor |

28 files in all. `orbital_meta.json` gains (rects are `[u0, v0, u1, v1]` of the canvas, as before):

```
"core":    { "rect", "pulse_rect", "anim": ANIM }
"modules": { "<id>": { ...as before..., "anim": ANIM } }
"belts":   { "<id>": { "rect", "anim": ANIM, "item_rect", "from": [u, v], "to": [u, v],
                       "travel_s", "slots", "back" } }
ANIM = { "rect", "cell": [w, h], "frames", "rows", "gutter", "loop_s" }
```

An atlas is `frames` cells wide and `rows` cells high; a cell is `cell` px with `gutter` transparent
px on every side, so the atlas is `frames x (w + 2 x gutter)` by `rows x (h + 2 x gutter)` px and cell
`(frame, row)` starts at `(frame x (w + 2g) + g, row x (h + 2g) + g)`. Drawn at `ANIM.rect`, a cell
replaces exactly the pixels that move; **cell 0 of a row is identical to the still under it**.
`from` / `to` are the two ends of a product's path (the point under its centre), `item_rect` is the
product's rect when it is at the middle of that path, `travel_s` is how long it rides, `slots` is
how many products the conveyor carries at full load, `back` says the conveyor is behind the core.

## L1. `model_assets.rs`

- `ModelAssetId` gains `OrbitalCore`, `OrbitalCorePulse`, `OrbitalCoreAnim`, `OrbitalModuleAnim(u8)`,
  `OrbitalBelt(u8)`, `OrbitalBeltAnim(u8)`, `OrbitalItem(u8)` (the `u8` is the module index of
  `module_by_index`: 0 cpu, 1 gpu, 2 disk, 3 thermal). They behave like the other orbital ids
  everywhere an orbital id is matched (bytes, prefix `"orbital"`, no polarity, eviction).
  `ORBITAL_ALL` lists all 28.
- Manifest types: `OrbitalAnimMeta { rect: [f32; 4], cell: [u32; 2], frames: u32, rows: u32,
  gutter: u32, loop_s: f32 }`, `OrbitalCoreMeta { rect, pulse_rect, anim }`,
  `OrbitalBeltMeta { rect, anim, item_rect, from: [f32; 2], to: [f32; 2], travel_s: f32, slots: u8,
  back: bool }`; `OrbitalModuleMeta` gains `anim`; `OrbitalDioramaMeta` gains `core` and
  `belts: HashMap<String, OrbitalBeltMeta>` with `belt_by_index(idx)` (same keys as `module_by_index`).
- `pub fn anim_cell_bounds(dst: Bounds<Pixels>, anim: &OrbitalAnimMeta, frame: u32, row: u32) -> Bounds<Pixels>`:
  where the **whole atlas** must be laid out so that cell `(frame, row)` lands exactly on `dst`
  (`kx = dst.w / cell.w`, `ky = dst.h / cell.h`; origin = `dst.origin - (cell start x kx, cell start x ky)`;
  size = atlas px x `(kx, ky)`).
- `pub fn paint_anim_cell(window, canvas_rect, anim, frame, row, dy_px, img)`:
  `dst = compute_subrect_bounds(canvas_rect, anim.rect)` moved down by `dy_px`, then
  `window.paint_image(dst, anim_cell_bounds(dst, anim, frame, row), Corners::default(), img, 0, false)`
  (the first bounds clip, the second place the image; `paint_image` already draws that sub-tile).
- `pub fn product_bounds(canvas_rect, belt: &OrbitalBeltMeta, t: f32, k: f32) -> Bounds<Pixels>`:
  `rest = compute_subrect_bounds(canvas_rect, belt.item_rect)`; `mid = project_uv(canvas_rect, (from + to) / 2)`;
  `at = project_uv(canvas_rect, from + (to - from) x t)`; the product's bounds are `rest` moved by
  `at - mid`, then scaled by `k` about `at` (origin = `at + (origin - at) x k`, size x `k`).
- Tests: the embedded manifest parses with every new field; every atlas decodes to exactly
  `frames x (w + 2g)` by `rows x (h + 2g)` px, with `rows` = 2 for the four units and 1 for the core
  and the belts; `anim_cell_bounds` of cell `(0, 0)` on a `dst` of the cell's own size starts at
  `dst.origin - (g, g)` and has the atlas's size; `product_bounds(.., 0.5, 1.0)` equals
  `compute_subrect_bounds(.., item_rect)`; the two `back` belts are `cpu` and `thermal`. The existing
  "decode all assets" test counts the 28 orbital files.

## L2. `shell/hub_line.rs` (new, pure; declared `mod hub_line;` in `shell/mod.rs`)

No GPUI types. Units are in module-index order (0 cpu, 1 gpu, 2 disk, 3 thermal).

```rust
pub(crate) const UNITS: usize = 4;
/// Longest time one step may cover: a frame that comes late does not make the line jump.
pub(crate) const MAX_STEP_S: f32 = 0.1;
/// How long the core stays lit after a product arrives.
pub(crate) const PULSE_S: f32 = 0.40;
/// Output of a unit with no load at all, as a share of its full output.
pub(crate) const RATE_FLOOR: f32 = 0.2;
/// Share of a path over which a product grows out of its port and shrinks into the core's.
pub(crate) const EDGE: f32 = 0.12;

pub(crate) struct LineSpec { pub belt_loop_s: f32, pub core_loop_s: f32,
    pub unit_loop_s: [f32; UNITS], pub travel_s: [f32; UNITS], pub slots: [u8; UNITS] }

pub(crate) struct Line { pub belt_phase: f32, pub core_phase: f32, pub unit_phase: [f32; UNITS], /* private: belts, pulse_age */ }
```

- `rate(load) = RATE_FLOOR + (1 - RATE_FLOOR) x clamp(load, 0, 1)`; a NaN load counts as 0.
- `frame(phase, frames) = min(floor(phase x frames), frames - 1)`.
- `product_scale(t) = clamp(min(t / EDGE, (1 - t) / EDGE), 0, 1)`.
- `running(motion_on, deployed, retracting, overlay_open, active, occluded) = motion_on && deployed && !retracting && !overlay_open && active && !occluded`.
- A conveyor is `Belt { head: f32, occ: u8, acc: f32 }`. `head` (0..1) is how far its newest slot
  has moved toward the next slot's place; slot `j` (0 = newest) is at `t = (head + j) / slots` and
  carries a product when bit `j` of `occ` is set; `acc` is output not yet shipped.
  `advance(dt, slot_s, slots, rate) -> u8` (products that reached the core):
  ```
  head += dt / slot_s
  while head >= 1 {
      head -= 1
      if occ has bit (slots - 1) { arrived += 1 }
      occ = (occ << 1) & ((1 << slots) - 1)
      acc += rate
      if acc >= 1 { acc -= 1; occ |= 1 }
  }
  ```
- `Line::new()`: every phase 0; the four conveyors start empty with `acc = 1.0` (each ships a
  product on its first slot) and `head` = `[0.0, 0.5, 0.25, 0.75]` (they do not tick together);
  `pulse_age = PULSE_S` (no pulse).
- `Line::step(&mut self, dt, loads: [f32; UNITS], spec: &LineSpec)` with `dt` already limited to
  `MAX_STEP_S` by the caller:
  `belt_phase = fract(belt_phase + dt / belt_loop_s)`; `core_phase = fract(core_phase + dt / core_loop_s)`;
  per unit `u`: `r = rate(loads[u])`, `unit_phase[u] = fract(unit_phase[u] + dt x r / unit_loop_s[u])`,
  `arrived += belts[u].advance(dt, travel_s[u] / slots[u], slots[u], r)`;
  `pulse_age += dt`, and `pulse_age = 0` when `arrived > 0`.
- `Line::pulse() = max(0, 1 - pulse_age / PULSE_S)^2`.
- `Line::products(unit, slots) -> impl Iterator<Item = f32>`: the `t` of every product on that
  conveyor, oldest first.
- Tests: at rate 1 every slot ships (after `slots + 3` slot times the conveyor is full and
  `advance` has returned 3); at rate 0.2 over 50 slot times 9 to 10 products ship (rounding of the
  sum decides the last one); `dt = 0`
  changes nothing; every `t` from `products` is in `0..1` and they come oldest first; `frame`
  never returns `frames`; `product_scale` is 0 at both ends and 1 from `EDGE` to `1 - EDGE`;
  `running` is true for exactly one of its 64 inputs; `pulse` is 1 right after an arrival and 0
  after `PULSE_S`.

## L3. Loads (`orbital_hub.rs`), from the telemetry the hub already shows (`tel`)

| Unit | Load (clamped to 0..=1) |
|---|---|
| CPU | `cpu_pct / 100` |
| GPU | `gpu_pct / 100`, 0 without a reading |
| DISK | `disk_pct / 100`, 0 without a reading |
| THERMAL | `(cpu_temp - 35) / 50`; without a temperature reading `cpu_pct / 100` (cooling follows heat) |

So a busier unit works faster and ships more, and an idle one still ticks over at a fifth.

## L4. When it runs, and the frame cap (`orbital_hub.rs`)

`hub_line::running(..)` with: `motion_on` = `motion::motion_on(cx)`; `deployed` = the deploy clock
has reached `DEPLOY_END`; `retracting` = `self.retract.is_some()`; `overlay_open` =
`self.power_confirm_open`; `active` = `window.is_window_active()` or the capture tool is running
(`COREPILOT_CAPTURE` is set; read once into a `OnceLock<bool>`: its window is never the active
one); `occluded` = `corepilot_core::ui_visibility::ui_occluded()`.

In `render`, once: if running, `dt = min(now - last, MAX_STEP_S)` (0 on the first running frame),
`line.step(dt, loads, &spec)`, `last = Some(now)`, then ask for the next frame through the cap;
if not running, `last = None` and nothing is asked for. `now` is `cx.background_executor().now()`.
The `LineSpec` is built once from the manifest (a `OnceLock`).

The cap: the view holds `line_armed: bool`. If it is false: set it, and wait for the first platform
frame at or after `now + LINE_FRAME` (`LINE_FRAME = 15 ms`) with `window.on_next_frame`, re-arming
`on_next_frame` from inside the callback until the time has come; then, through a `WeakEntity`,
clear `line_armed` and `cx.notify()`. So there is at most one such chain, and the line redraws
the hub at most once per 15 ms (60 fps on 60 / 120 / 240 Hz screens). Never
`request_animation_frame` for the line.

The view also keeps `cx.observe_window_activation(window, |_, _, cx| cx.notify())`, so the line
starts again when the window comes back to the front. `trigger_deploy` puts `Line::new()` in place
and clears `last`.

## L5. Painting: strictly back to front (replaces "base, then the four sprites" of W6)

Nothing in a layer is cut out for what stands in front of it; only this order makes it right.
A layer whose image is not decoded yet is skipped.

1. `orbital_base`.
2. CPU sprite, then THERMAL sprite. Right after each unit sprite: its atlas cell
   `(frame(unit_phase, frames), row)` with `row` = 1 when the active sprite was drawn, else 0,
   moved by the same lift `dy` as the sprite.
3. For the two conveyors with `back = true`: the conveyor (`OrbitalBelt`, at `belts.rect`), then
   its chevron cell `(frame(belt_phase, frames), 0)`.
4. The products on those two conveyors.
5. The core (`OrbitalCore` at `core.rect`), then its cell `(frame(core_phase, frames), 0)`.
6. The pulse: `OrbitalCorePulse` at `core.pulse_rect` with opacity `line.pulse()`. It needs an
   element of its own (a canvas inside `div().opacity(..)`), so the lens is painted by two
   canvases: everything up to here, the pulse element (mounted only while the pulse is above 0),
   everything after.
7. The two conveyors with `back = false`, each with its chevron cell.
8. The products on those two conveyors.
9. DISK sprite, then GPU sprite, each with its cell as in 2.
10. The module corner marks, as today.

A product at `t`: `k = product_scale(t)`, skipped below 0.02, painted with `OrbitalItem(unit)` into
`product_bounds(diorama_rect, belt, t, k)`. Products are not lifted with a selected unit.

**A cell of frame 0 is not painted** (it equals the still under it), so with the line at rest the
lens costs what it costs today plus the core and the four conveyors.

All of it sits inside the wrapper that already carries `lens_alpha`, so deploy and retract treat
it like the rest of the lens.

## L6. Motion off, and rest

`FxTier::Eco` or reduce-motion: the line never runs; every phase stays 0 and the conveyors stay
empty, so the lens shows the stills. Window not active, minimised, behind a full-screen game, the
power overlay open, or a retract in flight: the line stops where it is and nothing is scheduled.

## L7. Performance contract

This is the one ambient loop of the app (MASTER.md 6.5 names it as the single exception). Bounds:

- It exists only while the hub is on screen, deployed, uncovered and in the active window.
- At most one redraw per 15 ms comes from it; other redraws (hover, telemetry) are not added to.
- A step allocates nothing; the manifest is looked up, never parsed or cloned, per frame; no path
  is rebuilt because of the line.
- Closing to tray destroys the window and the line with it, as before.

## L8. Acceptance

1. Hub in front: chevrons run toward the core on all four conveyors; products ride each conveyor
   from its unit to the core, growing out at the unit and shrinking into the core's port; back
   products pass behind the core, front ones in front of it; the core's bands flash on arrival.
2. The CPU tower's blade light runs across its bay, the two fan units' rotors turn, the storage
   stash pulls its trays in turn, the core's light ring climbs; each faster under load.
3. Hovering a unit lifts its sprite and its motion together; its motion switches to the active row.
4. Another window in front, or `Eco`: the hub renders 0 frames at rest, exactly as before.
5. `cargo check` and the tests pass with zero warnings; no `#[allow]`, no dead code.

---

# Revision A · ports (2026-11-20, same day)

The user, on seeing the first line run: "这都没有输入输出端口的 传送带上凭空出现/消失吗". A product
must never be seen appearing or vanishing. It now comes out of an **output port** on its unit and
goes into an **intake port** on the core, at full size all the way; both ports are hoods drawn over
it. Where this revision contradicts a line above, this one holds. Everything else above stands.

## LA0. Assets and manifest

The scene was re-rendered (units a little further out and smaller, core a little smaller, so each
conveyor has an open stretch between its two ports). All files changed; five are new:

| File | What |
|---|---|
| `orbital_port_{cpu,gpu,disk,thermal}.webp` | that unit's output port: a hood over the start of its conveyor |
| `orbital_core_ports.webp` | the core's two intake hoods that face the viewer (they are also part of `orbital_core.webp`; this copy is drawn again over the products that enter them) |

33 images in all. In `orbital_meta.json`: `belts.<id>` gains `"port_rect"`, `core` gains
`"ports_rect"`. `from` is now the middle of the output port's cavity and `to` the middle of the
intake port's cavity, so a product is hidden at both ends of its path; `slots` is 3.

## LA1. `model_assets.rs`

- `ModelAssetId` gains `OrbitalPort(u8)` (module index, as the other per-unit ids) and
  `OrbitalCorePorts`; `ORBITAL_ALL` lists all 33; the "decode all assets" test counts 79.
- `OrbitalBeltMeta` gains `port_rect: [f32; 4]`; `OrbitalCoreMeta` gains `ports_rect: [f32; 4]`.
- `product_bounds` loses its scale: `pub fn product_bounds(canvas_rect, belt, t: f32) -> Bounds<Pixels>`
  is `compute_subrect_bounds(canvas_rect, belt.item_rect)` moved by `at - mid` (same `at`, `mid`).
  Its test: at `t = 0.5` it equals the `item_rect` bounds; at `t = 0` it equals those bounds moved
  by `project_uv(from) - mid`, and at `t = 1` by `project_uv(to) - mid` (same size at all three).
- The manifest test also checks the new fields.

## LA2. `shell/hub_line.rs`

`EDGE` and `product_scale` are removed with their test (a product keeps its size). Nothing else
changes.

## LA5. Painting order (replaces L5 steps 1 to 10; the rules under the list stand)

1. `orbital_base`.
2. CPU sprite then THERMAL sprite, each followed by its motion cell.
3. The two conveyors with `back = true`, each followed by its chevron cell.
4. The products on those two conveyors.
5. The output ports of those two conveyors (`OrbitalPort`, at `belts.port_rect`).
6. The core, then its motion cell.
7. The two conveyors with `back = false`, each followed by its chevron cell.
8. The products on those two conveyors.
9. The output ports of those two conveyors, then `OrbitalCorePorts` at `core.ports_rect`.
10. The pulse (`OrbitalCorePulse`, opacity `line.pulse()`), still an element of its own. So the lens
    is two canvases with the pulse element between them: steps 1 to 9, the pulse, steps 11 to 13.
11. DISK sprite then GPU sprite, each followed by its motion cell.
12. The light without a body (Revision E): `OrbitalLinks`; while the line runs, one light per
    link at `link_phase` between `link_from` and `link_to` in its unit's hue (opacity
    `link_alpha`); `OrbitalHolo`, then its ring cell at `holo_phase`.
13. The module corner marks.

A product at `t` is painted with `OrbitalItem(unit)` into `product_bounds(diorama_rect, belt, t)`,
always at full size. **Products of one conveyor are painted far to near**: in the order of
increasing `v` of their path point (so on a conveyor whose `to.v` is greater than its `from.v` the
newest product is painted first, otherwise the oldest first).

The output ports and `OrbitalCorePorts` are stills: no motion cell, no lift (an output port stays
on the deck when its unit is lifted by selection).

## LA8. Acceptance (replaces point 1 of L8)

1. Hub in front: chevrons run toward the core on all four conveyors; every product slides out of
   its unit's output port already whole, rides the open stretch, and slides under the core's
   intake hood before it ends; no product is ever seen growing, shrinking, fading in or out, or
   standing on a belt end. Back products pass behind the core, front ones in front of it; the
   core's bands flash when a product arrives.

---

# Revision C · the lens is a view of its own; the line runs at the display's rate (2026-11-20)

The user, on being told the cost: "60帧是底线 我要120帧+ 而且禁止偷工减料 优化渲染管线". The line is
**not** capped. It runs once per display frame, and the pipeline is changed so that such a frame is
cheap.

Measured on the release build with the 15 ms cap (`.tmp/tools/cpu_probe.ps1`): hub with the line
running 22 % of one core, a still page 0.8 %. A line frame costs about 3.7 ms, and nearly all of it
is the hub's own render: the line lives in `OrbitalHubView`, so every line frame rebuilds the whole
hub (chrome paths, keys, docks). GPUI repaints a dirty view together with its ancestors and reuses
the recorded paint of every *other* view that is embedded as a cached view. So the lens content
moves into a view that is a **sibling** of the hub, and the hub becomes a cached view: a line frame
then renders the shell (thin), the lens view (a few dozen sprites) and nothing else.

Where this revision contradicts L4 or L5, this one holds. The painting order of LA5 does not change.

## LC1. Three views in one stage

`shell/orbital_hub.rs` gets `pub(crate) fn stage(hub: &Entity<OrbitalHubView>, cx: &App) -> AnyElement`:
a `div().size_full().relative()` with three children, in this order:

1. `AnyView::from(hub.clone()).cached(StyleRefinement::default().size_full())`: the hub.
2. the hub's `Entity<HubLensView>` (new file `shell/hub_lens.rs`): root `div().absolute().inset_0()`.
3. the hub's `Entity<HubPowerView>` (in `orbital_hub.rs`): root `div().absolute().inset_0()`.

`OrbitalHubView` creates and owns views 2 and 3 (fields; made in `new`). `shell/root_shell.rs`
builds the orbital chamber with `orbital_hub::stage(..)` instead of `AnyView::from(hub)`; the
other chambers stay as they are. `shell/mod.rs` declares `mod hub_lens;`.

No root of views 2 and 3 occludes the pointer: what they do not handle falls through to the hub.

## LC2. What moves out of `OrbitalHubView::render`

Out, into `HubLensView`: every lens layer of LA5 (stills, motion cells, conveyors, products, ports,
pulse, corner marks) with the code that builds and paints them; the four callouts; the title strip
(`COREPILOT 空间中枢` / status line); the module and callout click targets (`prism_target`); the
line's state, stepping, its `LineSpec`, the capture hook and the window-activation subscription.
`FocusPrism` stays in `orbital_hub.rs` (`pub(super)`), used by both.

Out, into `HubPowerView`: the power overlay (scrim and confirm bar, its open / close slide, its
handlers, which call the hub's existing methods through a `WeakEntity<OrbitalHubView>`).

Everything else stays where it is and behaves as today.

In their place the hub's render writes one value into a field of the hub, every render:

```rust
pub(super) struct LensFeed {
    /// The diorama square, stage-local px (today's `diorama_rect`).
    pub rect: Bounds<Pixels>,
    /// Per module (module index): lift in px (today's `dy`), selection amount (today's `sel`),
    /// and whether it is the active module (the one whose active sprite is wanted).
    pub lift: [f32; 4],
    pub sel: [f32; 4],
    pub active: [bool; 4],
    /// Per module (module index): the callout's value text, its leader's end point and its block
    /// (today's `value`, `anchor` before the lift is added, `block`).
    pub callout_value: [SharedString; 4],
    pub callout_anchor: [Point<Pixels>; 4],
    pub callout_block: [Bounds<Pixels>; 4],
    /// Centre of the title strip (today's `title`) and its second line (today's `op_status`).
    pub title: [f32; 2],
    pub status: SharedString,
    /// Opacity of the layers (today's `lens_alpha`) and of the labels (`lens_alpha * fade`).
    pub alpha: f32,
    pub label_alpha: f32,
    /// What `hub_line::running` needs from the hub, and the loads of L3.
    pub deployed: bool,
    pub retracting: bool,
    pub overlay_open: bool,
    pub loads: [f32; hub_line::UNITS],
}
```

`OrbitalHubView` exposes it read-only (`pub(super) fn lens_feed(&self) -> &LensFeed`). The hub's
render keeps computing these values exactly as it does today; it only stops building elements
from them. `trigger_deploy` resets the line through the lens view (`Line::new()`, no last step).

## LC3. `HubLensView` (`shell/hub_lens.rs`)

State: `hub: WeakEntity<OrbitalHubView>`, `line: Line`, `last: Option<Instant>`, and two
subscriptions kept alive: `cx.observe(&hub, |_, _, cx| cx.notify())` (whenever the hub notifies,
its feed may have changed) and `cx.observe_window_activation(window, |_, _, cx| cx.notify())`.

Render, in this order:

1. Read the feed (`hub.read(cx).lens_feed()`); if the hub is gone, render nothing.
2. `running = hub_line::running(motion_on, feed.deployed, feed.retracting, feed.overlay_open,
   window.is_window_active() || capture hook, ui_occluded())`.
3. If running: step the line as in L4 (`dt = min(now - last, MAX_STEP_S)`, 0 on the first running
   frame), then `window.request_animation_frame()`: this view, and only this view, is notified on
   the next display frame. If not running: `last = None`, nothing is scheduled.
4. Build the elements: the layers div at opacity `feed.alpha` holding the back canvas, the pulse
   element (only while the pulse is above 0) and the front canvas, in the order of LA5; the labels
   div at opacity `feed.label_alpha` holding the four callouts (leader end = `callout_anchor` plus
   that module's lift) and the title strip; the eight click targets. All as today, only built here.
   The click targets act on the hub through the weak handle (`hovered_prism` and its notify;
   navigation as today).

`LINE_FRAME`, `line_armed`, `arm_line_frame` and `wait_line_frame` are removed: there is no cap.
A frame of this view allocates what its element tree needs and nothing else; the manifest and the
`LineSpec` are looked up, never rebuilt.

## LC4. The hub as a cached view

A cached view is rendered again only when it is notified or its bounds change. The hub's render
reads things that change without the hub being told; it must be told:

- The shell's telemetry tick already notifies the hub (`root_shell.rs`); keep it.
- The hub observes every global its render reads (theme tokens / mode, language, and any other it
  reads) and notifies itself when one changes. Check each `cx.global` / `try_global` / `Ef::of` in
  its render path, including the functions it calls.
- Everything the hub animates already notifies it (clocks, glides, hover). Nothing else changes.

## LC5. Counting frames (tooling)

When the environment variable `COREPILOT_LINE_STATS` holds a file path (read once into a
`OnceLock<Option<PathBuf>>`), `HubLensView` counts its running renders and, every 2 s of running,
overwrites that file with one line: `<frames> <seconds>` (frames rendered and seconds elapsed in
that window, seconds with 3 decimals). Without the variable nothing is counted or written. This is
the hook `.tmp/tools/cpu_probe.ps1` reads; it sits beside the existing `COREPILOT_CAPTURE` hook.

## LC6. Tests and acceptance

- The tests that exist for the moved code move with it and keep passing; `hub_line.rs` and
  `model_assets.rs` do not change.
- New pure test: the stats line is formatted `"<frames> <seconds:.3>"`.
- `cargo check` and the tests pass with zero warnings; no `#[allow]`, no dead code.
- Measured afterwards by the spec owner (not by the implementer): with the hub in front and the
  line running, `OrbitalHubView::render` is not called by line frames (the hub's CPU share drops
  accordingly), and the line view renders once per display frame.

---

# Revision D · the chrome at rest is one image (2026-11-20)

Measured on the release build with the profiler on, hub in front, line running, 165 Hz display
(`.tmp/tools/frame_probe.ps1`): the line runs at **162 to 165 frames per second**, a frame costs
2.0 ms of draw and 1.1 ms of present, the process takes 68 % of one core and **17.9 % of the GPU's
3D engine**, and its working set is about 240 MB larger than without the vector chrome.

Why: the hub's chrome is 413 vector paths. The hub is a cached view, so a line frame does not
rebuild them, but its recorded paint is replayed into every frame, and the renderer rasterises
every batch of paths again: per batch it clears a window-sized 4 × multisampled texture, draws,
resolves it and copies it back (`gpui-fast-windows`, `directx_renderer.rs`,
`draw_paths_to_intermediate`). Sprites and text between the paths split them into many batches.

So while nothing of the chrome moves, the hub paints it as **one image** made once on a
background thread. Deploy, retract, a key in transition and camera sway keep today's vector
painter, untouched. The line is not slowed and nothing is skipped: this removes work that draws
the same pixels again.

Where this revision contradicts W2 "Caching" of 51-hub-watch.md, this one holds. Nothing else of
W2 to W5 changes: same layers, same colours, same order, same motion.

## LD1. `shell/hub_bake.rs` (new, pure; `mod hub_bake;` in `shell/mod.rs`)

No window, no view, no global: it turns a list of shapes into pixels. It is the only user of the
`tiny-skia` crate.

Dependency (the one new dependency this revision allows; the crate is already in `Cargo.lock` at
0.11.4 through GPUI's SVG renderer, so nothing new is downloaded or built): in
`crates/corepilot-ui/Cargo.toml`, `tiny-skia = { version = "0.11", default-features = false,
features = ["std", "simd"] }`. `Cargo.lock` gains that edge.

```rust
/// One part of the chrome, in bake px: device pixels from the bake's top-left corner.
pub(super) enum BakeItem {
    /// Polygons filled together, even-odd, in one colour (straight-alpha RGBA, each 0..=1).
    Fill { rings: Vec<Vec<[f32; 2]>>, rgba: [f32; 4] },
    /// An image stretched over `rect` (x0, y0, x1, y1) at opacity `alpha`.
    Glow { image: Arc<RenderImage>, rect: [f32; 4], alpha: f32 },
}

/// The chrome of one rest state, back to front.
pub(super) struct BakeJob {
    /// Width and height, device px.
    pub size: [u32; 2],
    pub items: Vec<BakeItem>,
}

/// Largest bake, px (width × height), and longest side (Direct3D 11's texture limit).
pub(super) const MAX_BAKE_PX: u64 = 40_000_000;
pub(super) const MAX_BAKE_SIDE: u32 = 16_384;

/// Bake size for a stage `stage_px` logical px at `dpr` device px per logical px: each side
/// `ceil(side × dpr)`; `None` when a side is not finite, is 0, exceeds `MAX_BAKE_SIDE`, or the
/// area exceeds `MAX_BAKE_PX`.
pub(super) fn bake_size(stage_px: [f32; 2], dpr: f32) -> Option<[u32; 2]>;

/// `job` rasterised: straight-alpha BGRA8, `width × height × 4` bytes, rows top to bottom.
/// `None` when the pixmap cannot be made.
pub(super) fn rasterize(job: &BakeJob) -> Option<Vec<u8>>;

/// `bgra` (as `rasterize` returns it) as an image GPUI paints; `None` if the length is not
/// `size[0] × size[1] × 4`.
pub(super) fn image(bgra: Vec<u8>, size: [u32; 2]) -> Option<Arc<RenderImage>>;
```

`rasterize`, exactly:

1. `tiny_skia::Pixmap::new(width, height)` (transparent).
2. Items in order. `Fill`: one `tiny_skia::Path` holding every ring with at least 3 points
   (`move_to` the first point, `line_to` the others, `close`); skip the item when no ring
   qualifies or the colour's alpha is not above 0. `fill_path` with `FillRule::EvenOdd`,
   `Transform::identity()`, no mask, and a `Paint` with `anti_alias: true`, source-over, the solid
   colour `Color::from_rgba(r, g, b, a)` (each clamped to 0..=1).
3. `Glow`: skip when `alpha` is not above 0, the rect is empty or the image has no frame 0. The
   image's bytes are GPUI's straight-alpha BGRA (`RenderImage::as_bytes(0)`, `size(0)`): build a
   premultiplied RGBA `Pixmap` of the image's size from them, then
   `draw_pixmap(0, 0, .., &PixmapPaint { opacity: alpha, blend_mode: SourceOver, quality:
   FilterQuality::Bilinear }, Transform::from_row(sx, 0.0, 0.0, sy, x0, y0), None)` with
   `sx = (x1 − x0) / image width`, `sy = (y1 − y0) / image height`.
4. Output: every pixel un-premultiplied (`demultiply`) and written as B, G, R, A.

Colours are blended as stored (no gamma conversion), as GPUI blends them.

`image`: `image::RgbaImage::from_raw(width, height, bgra)` (the buffer is BGRA: GPUI's
convention for a `RenderImage`, as `tinted_glow` in `orbital_hub.rs` already does), one
`image::Frame`, `RenderImage::new`.

## LD2. The rest key (`orbital_hub.rs`)

```rust
/// Everything the pixels of the chrome at rest depend on (LD2). Equal keys, equal pixels.
#[derive(Clone, PartialEq, Debug)]
struct BakeKey {
    stage: Stage,
    dpr: f32,
    /// Window px of the stage's top-left corner, as measured at the last prepaint.
    origin: [f32; 2],
    /// Bake size, device px.
    size: [u32; 2],
    dark: bool,
    hub: [f32; 2],
    sway: [f32; 2],
    looks: Vec<UnitLook>,
}
```

`Look` and `UnitLook` gain `PartialEq`. A method of the hub,
`fn bake_key(&self, f: &Frame, ef: &Ef, looks: &[UnitLook]) -> Option<BakeKey>`, returns `None`
unless **all** of these hold:

- the environment variable `COREPILOT_NO_BAKE` is not set (read once into a `OnceLock<bool>`,
  like `COREPILOT_CAPTURE` in `hub_lens.rs`): a diagnostic switch that keeps the vector painter;
- the deploy has finished and no retract runs: `f.s >= DEPLOY_END && f.r.is_none()`;
- the stage has been measured: `self.stage_bounds.get()` has a width and a height above 0, and
  `hub_bake::bake_size([its width, its height], f.dpr)` is `Some(size)`;
- in the dark palette the glows are decoded: `!ef.dark || self.glows.len() == GLOWS.len()`.

Then `stage: f.stage, dpr: f.dpr, origin` = the measured bounds' origin, `size`, `dark: ef.dark`,
`hub: f.hub, sway: f.sway, looks: looks.to_vec()`.

## LD3. Bake px, and the job

A point of the chrome in stage-local logical px `q` (what the vector painter gives
`window.paint_path` before it adds the canvas origin) is, in bake px:

```rust
/// Stage-local px `q` in bake px: device px from the bake's top-left corner, which is the
/// device pixel nearest to the stage's corner `origin` (window px) (LD3).
fn bake_px(q: [f32; 2], origin: [f32; 2], dpr: f32) -> [f32; 2] {
    [0, 1].map(|i| (origin[i] + q[i]) * dpr - (origin[i] * dpr).round())
}
```

`fn bake_job(&self, key: &BakeKey, f: Frame, ef: &'static Ef, poses: &[(Pose, f32)]) -> BakeJob`
walks `UNITS` in array order, as the loop of `build_chrome` does, and pushes for each unit `u`
with pose `pose`, opacity `alpha` and look `key.looks[u]`:

1. Its glows (dark palette only), exactly the ones the vector painter shows: for each glow with
   a decoded image and `a = glow.alpha * alpha > 0`, the box
   `b = poly_bounds(corners(glow.bbox).map(|p| f.place(pose, p, [0.0; 2], f.shift(glow.sway))))`
   as today; `rect` = its left, top, right, bottom through `bake_px`, each then rounded to the
   nearest whole number (GPUI snaps an image to device pixels); `alpha: a`.
2. If `alpha > 0`: each of its layers whose colour is `Some` with alpha above 0, as one `Fill`:
   `rings` = every ring of the layer (`layer.first_ring .. + layer.rings`), each vertex `v` as
   `bake_px(m.apply(f.stage.px(design(v))) + f.shift(layer.sway), key.origin, f.dpr)` with
   `m = pose.on_stage(f.stage, raised)` for `Role::Icon` layers and
   `pose.on_stage(f.stage, look.lift)` for the others (`raised` = lift + content, as today);
   `rgba` = the layer's colour as `Rgba` (r, g, b, a).

The colour is the vector painter's: `layer_color`. It takes a `&UnitFrame` today only to read the
look and the opacity; change its signature to
`fn layer_color(layer: &Layer, lens: bool, look: &UnitLook, alpha: f32, ef: &Ef) -> Option<Hsla>`
and update `paint_chrome` (the body does not change). `job.size = key.size`.

## LD4. Painting (`build_chrome`)

New fields of `OrbitalHubView`:

```rust
/// The rest chrome as one image (52-hub-line.md LD): the bake in use with its key, the rest key
/// of the last render, and the job in flight.
bake: Option<(BakeKey, Arc<RenderImage>)>,
bake_seen: Option<BakeKey>,
bake_task: Option<Task<()>>,
```

In `build_chrome`, after `poses`, `looks`, the key hits and the `labels` are built exactly as
today, compute `key = self.bake_key(&f, ef, &looks)`. Then:

- **Baked.** If `key` is `Some` and `self.bake` holds that same key: set `self.bake_seen = key`
  and return two elements: `bake_canvas(image, size)` and
  `chrome_canvas(Chrome { ef, frame: f, units: Vec::new(), labels })`. No unit path is built or
  cloned, no glow element is made.
- **Otherwise** the body runs as today (unit runs split at the glows, then the labels). After it:
  if `key` is `Some(k)`: when `self.bake_seen` equals `k` and `self.bake_task` is `None`, start a
  bake for it (LD5); then `self.bake_seen = Some(k)`. If `key` is `None`: `self.bake_seen = None`.

So a bake starts on the second consecutive render that shows the same rest state (the hub renders
at least once a second for its clock), and never while something moves.

```rust
/// The baked chrome, 1 : 1 on device pixels at the stage's corner (LD4).
fn bake_canvas(image: Arc<RenderImage>, size: [u32; 2]) -> AnyElement
```

a `canvas` (`absolute().inset_0()`) whose paint computes, with `dpr = window.scale_factor()`,
`snap(v) = (v × dpr).round() / dpr`, the bounds `origin = (snap(bounds.origin.x),
snap(bounds.origin.y))`, `size = (size[0] / dpr, size[1] / dpr)` logical px, and calls
`window.paint_image(b, b, Corners::default(), image, 0, false)` (the result is ignored, as the
lens does).

The labels and the wordmark stay live in both cases: they are atlas sprites, not paths.

## LD5. Making a bake

`fn start_bake(&mut self, key: BakeKey, job: BakeJob, cx: &mut Context<Self>)`:

1. `let made = cx.background_executor().spawn(async move { ... })`: `hub_bake::rasterize(&job)`
   then `hub_bake::image(bgra, job.size)`; it also measures its own duration (`Instant`).
2. `self.bake_task = Some(cx.spawn(async move |this, cx| { ... }))`: awaits `made`, then in
   `this.update`: `bake_task = None`; if there is no image, or `bake_seen` is not this key any
   more (the chrome moved on), stop there. Otherwise log once
   (`tracing::info!(width, height, ms, "hub chrome baked")`), put `(key, image)` into `bake`,
   free the image it replaces (`cx.drop_image(old, None)`), and `cx.notify()`.

The hub frees its bake when it is released: in `new`, `cx.on_release(|hub, cx| { if let Some((_,
image)) = hub.bake.take() { cx.drop_image(image, None); } })`, kept in a field with the hub's
other subscriptions. A bake whose key stopped matching stays until a new one replaces it: the
state often comes back (the pointer leaves a key).

Nothing here schedules a frame at rest: the one `cx.notify()` is the answer to a finished job.

## LD6. Tests

`hub_bake.rs` (pure; jobs are a few px large):

1. A red opaque square fills its inside (centre pixel B 0, G 0, R 255, A 255) and leaves a pixel
   outside it 0, 0, 0, 0.
2. Even-odd: one `Fill` with an outer square ring and an inner square ring leaves a pixel in the
   hole transparent and a pixel between the rings filled.
3. Order: an opaque red `Fill`, then a blue `Fill` at alpha 0.5 over it: the pixel is R and B
   within 1 of 128, A 255.
4. A 2 × 2 opaque white image as a `Glow` over the whole 8 × 8 bake at alpha 0.5: the centre
   pixel is B, G, R 255 and A within 1 of 128 (straight alpha).
5. `bake_size`: `[1346.0, 789.0]` at 1.75 gives `[2356, 1381]`; a zero or NaN side, a side above
   `MAX_BAKE_SIDE` and an area above `MAX_BAKE_PX` give `None`.
6. `image`: a buffer of the right length gives an image whose frame 0 has the job's size; a wrong
   length gives `None`.

`orbital_hub.rs`:

7. `bake_px`: with `origin = [0.0, 40.0]`, `dpr = 1.75` (corner on a device pixel)
   `bake_px([10.0, 20.0], ..)` is `[17.5, 35.0]`; with `origin = [0.3, 40.0]` the x is
   `(0.3 + 10.0) × 1.75 − round(0.525) = 17.025` (within 1e-3).
8. The bake draws what the vector painter draws: for the first unit of `UNITS` that has a layer
   with at least one ring, `Stage::new(1346.0, 789.0)`, `Pose::REST`, no lift, no sway,
   `origin = [0.0, 40.0]`, `dpr = 1.75`: the bounding box of that layer's bake rings equals the
   bounding box of `layer_path(layer, |p| stage.px(p))` (the vector painter's rest path) put
   through `bake_px`, within 0.01 px: in device pixels, the bake's rings plus the bake's corner
   `round(origin × dpr)` are where the vector painter draws, `(path + origin) × dpr`. The rings come from the same helper
   `bake_job` uses (factor one out if needed, e.g. `fn bake_rings(layer, map, shift, origin,
   dpr) -> Vec<Vec<[f32; 2]>>`).

## LD7. Contract and acceptance

- L7 gains: while the chrome rests, a line frame replays no chrome path: the hub's part of the
  frame is one image and the label sprites.
- With `COREPILOT_NO_BAKE` set the hub looks and behaves exactly as before this revision.
- Deploy, retract, key hover / press / focus and sway look and move exactly as before: they are
  painted by the unchanged vector painter. The bake only ever replaces a frame the vector painter
  would have drawn with the same key.
- `cargo check` and the tests pass with zero warnings; no `#[allow]`, no dead code.
- Measured afterwards by the spec owner (GPU free): GPU share, per-frame draw and present, the
  working set, and a pixel comparison of a capture with and without `COREPILOT_NO_BAKE`.

## LD8. A rectangle is not a path (`corepilot-theme`, `ef/shape.rs`)

Every vector path in a frame costs the renderer its path pass (LD intro), however small the path.
Two of the theme's painters draw a plain rectangle as a path:

- `paint_chamfer(window, bounds, cut, corners, fill)`: when no corner is cut (`corners ==
  Cut::NONE`) or the clamped cut is 0 (`clamp_cut(cut, rect) <= 0.0`), it paints the rectangle
  with `paint_rect(window, rect.x0, rect.y0, rect.w(), rect.h(), fill)` (a quad) and builds no
  path. Otherwise as today. `EfCallout`'s anchor square is such a rectangle, and the hub's lens
  paints four of them in every line frame.
- `paint_plate(window, bounds, cut, fill, edge_top, edge_bottom)`: when the clamped cut is 0, the
  face is that same `paint_rect`; the two edge lines as today.

`chamfer_path` itself does not change (it still returns the outline for callers that want a
path). A pure helper decides, with a test:

```rust
/// True when a chamfer of `cut` px on `corners` of `rect` leaves the plain rectangle (LD8).
fn is_plain(cut: f32, corners: Cut, rect: Rect) -> bool {
    corners == Cut::NONE || clamp_cut(cut, rect) <= 0.0
}
```

Test: for a 10 × 6 rect, `is_plain(0.0, Cut::TR, ..)`, `is_plain(4.0, Cut::NONE, ..)`,
`is_plain(f32::NAN, Cut::TR, ..)` and `is_plain(-2.0, Cut::TR_BL, ..)` are true;
`is_plain(4.0, Cut::TR, ..)` is false.

---

# Revision E · the lens is lit as the performance stage (2026-11-21)

The user: "主页面的光照和动效你也没有按照这个性能示波页调整". The diorama of the hub is lit and dressed
as the performance page's stage (`assets/blender/model_perf.py`, dark theme), at the hub's scale:

- **Light** (`model_orbital.py` `stage_lighting`): one hard spot from the top left pools on the
  deck and dies toward its rim, a cold rim light from behind, a kick and a fill, almost no ambient;
  the core and each output port are small lamps of their own colour. Every render gets the stage's
  bloom (`sprite_tools.py bloom 244 0.72`).
- **Lines of light on the deck**, baked into `orbital_base`: a ticked ring round the core inside
  the units' pads, an arc toward the viewer near the rim.
- **Light without a body**, rendered with everything solid as a holdout and painted over
  everything (LA5 step 12): `orbital_links` (dashed relay links, each unit's mast to the core's),
  `orbital_holo` (the beam over the core and two rings), `orbital_holo_anim` (the rings turning,
  12 frames, 2.4 s). The manifest gains `links`, `holo`, `link_from` and `link_to` (the
  performance manifest's fields, same types).
- **Motion**: while the line runs, each link carries a light from mast to core at
  `hub_line::rate(load) / LINK_LOOP_S` in its unit's hue, and the rings turn: `HubLensView` keeps
  `link_phase` and `holo_phase` and steps them with the line. At rest nothing moves and nothing is
  scheduled, as before. `LINK_LOOP_S`, `LINK_DOT`, `LINK_EDGE` and `link_alpha` move into
  `hub_line.rs`, shared by both stages.
