# P. The performance page's stage (Control Nexus, section 01)

Files: `crates/corepilot-ui/src/model_assets.rs`, `crates/corepilot-ui/src/shell/hub_line.rs`,
`crates/corepilot-ui/src/shell/hub_lens.rs`, `crates/corepilot-ui/src/shell/mod.rs`,
`crates/corepilot-ui/src/views/nexus_perf_stage.rs` (new), `crates/corepilot-ui/src/views/mod.rs`,
`crates/corepilot-ui/src/views/nexus_perf.rs`, `crates/corepilot-ui/src/views/control_nexus.rs`.

Asked for by the user on 2026-11-20, on seeing the page: "这个页面是不是也过于扁平了 而且缺乏流水线",
and on the first draft of the answer: "而且有点缺少全息张力和光照". The left stage of the page becomes a
lit stage with the hub's production line (52-hub-line.md) at six units: every unit sends its own
product up a climbing conveyor into the protocol core, at a speed that follows that subsystem's
live load. Light without a body lies over it: relay links from every unit's mast to the core, a beam
and two turning rings over the core, and a cage of light around the selected unit.

This page replaces "Left stage (R2)" of 20-nexus.md N1, except its bottom-left bar and its card
picker, which stay exactly as they are. The right inspector does not change here (22 will).

The work is two tasks, done one after the other:

- **Task A** (P1 additions, P2): `model_assets.rs`, `shell/hub_line.rs`, `shell/hub_lens.rs`, `shell/mod.rs`.
- **Task B** (P1 removals, P3 to P6): `model_assets.rs`, `views/nexus_perf_stage.rs`, `views/mod.rs`,
  `views/nexus_perf.rs`, `views/control_nexus.rs`.

## P0. Assets (generated; never edit by hand)

`assets/blender/model_perf.py` writes them to `crates/corepilot-ui/assets/models/`, all on one
1680 x 1120 canvas, every sprite once per theme (`{m}` = `light` | `dark`):

| File | What |
|---|---|
| `perf_base_{m}.webp` | ground, deck and dais, with every contact shadow and the floor projections baked in |
| `perf_{id}_{idle,active}_{m}.webp` | each unit alone (`id` = `cpu`, `gpu`, `mem`, `disk`, `net`, `pwr`) |
| `perf_{id}_anim_{m}.webp` | atlas of that unit's working motion, 2 rows: row 0 over the idle sprite, row 1 over the active one |
| `perf_belt_{id}_{m}.webp` | that unit's conveyor |
| `perf_belt_{id}_anim_{m}.webp` | atlas of that conveyor's moving chevrons, 1 row |
| `perf_port_{id}_{m}.webp` | that unit's output port: a hood over the start of its conveyor |
| `perf_item_{id}_{m}.webp` | that unit's product, as it looks half way up its conveyor |
| `perf_core_{m}.webp` | the protocol core |
| `perf_core_pulse_{m}.webp` | the parts of the core that light up when a product arrives, drawn over the core |
| `perf_core_anim_{m}.webp` | atlas of the core's working motion, 1 row |
| `perf_core_ports_{m}.webp` | the core's four intake hoods that are drawn again over the products entering them |
| `perf_links_{m}.webp` | the six relay links, mast to core |
| `perf_holo_{m}.webp` | the beam and the two rings over the core |
| `perf_holo_anim_{m}.webp` | atlas of the rings turning, 1 row |
| `perf_cage_{id}_{m}.webp` | the selection cage of a unit (what stands in front of it is already cut out of it) |

56 files per theme, 112 in all. `perf_meta.json` (rects are `[u0, v0, u1, v1]` of the canvas):

```
{ "canvas_w": 1680, "canvas_h": 1120,
  "link_from": { "<id>": [u, v] },        the unit end of each relay link
  "link_to":   [u, v],                    the core end of every relay link
  "light": THEME, "dark": THEME }
THEME = { "base":    { "rect", "bytes" },
          "core":    { "rect", "pulse_rect", "ports_rect", "anim": ANIM },
          "modules": { "<id>": { "idle_rect", "active_rect", "hitbox", "anchor", "idle_bytes", "active_bytes", "anim": ANIM } },
          "belts":   { "<id>": { "rect", "anim": ANIM, "port_rect", "item_rect", "from", "to", "travel_s", "slots", "back" } },
          "links":   { "rect" },
          "holo":    { "rect", "anim": ANIM },
          "cages":   { "<id>": { "rect" } } }
```

`THEME.base`, `.core`, `.modules.<id>`, `.belts.<id>` and `ANIM` have exactly the fields of the
hub's manifest (52-hub-line.md L0 and LA0), with the same meaning. `back` is true for `cpu` and
`disk`. `hitbox`, `anchor`, `from`, `to`, `travel_s`, `slots` and `back` are the same in both themes.
No two hit boxes overlap: where a unit stands in front of another, the back one's box ends at
the front one's top.

The 26 `nexus_*.webp` files and `nexus_meta.json` are the scene this one replaces; Task B deletes them.

## P1. `model_assets.rs`

**Task A adds:**

- ```rust
  /// One sprite of the performance page's diorama (`perf_meta.json`). The `u8` is the module index
  /// of `SubsystemKind::index`: 0 cpu, 1 gpu, 2 mem, 3 disk, 4 net, 5 pwr.
  #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
  pub enum PerfSprite {
      Base, Core, CorePulse, CoreAnim, CorePorts, Links, Holo, HoloAnim,
      /// `(module_index, active)`
      Module(u8, bool),
      ModuleAnim(u8), Belt(u8), BeltAnim(u8), Port(u8), Item(u8), Cage(u8),
  }
  ```
  and the variant `ModelAssetId::Perf(PerfSprite, bool)` (`bool` = `is_dark`), each with a doc
  comment in the style of the orbital ones.
- `raw_webp_bytes`: one arm per sprite, both themes through this macro (defined above the `impl`):
  ```rust
  /// Bytes of `perf_<stem>_{light,dark}.webp` for the theme `$dark`.
  macro_rules! perf_bytes {
      ($dark:expr, $stem:literal) => {
          if $dark {
              Some(include_bytes!(concat!("../assets/models/perf_", $stem, "_dark.webp")).as_slice())
          } else {
              Some(include_bytes!(concat!("../assets/models/perf_", $stem, "_light.webp")).as_slice())
          }
      };
  }
  ```
  Stems: `base`, `core`, `core_pulse`, `core_anim`, `core_ports`, `links`, `holo`, `holo_anim`,
  and per module index `i` with its id (`cpu`, `gpu`, `mem`, `disk`, `net`, `pwr`): `{id}_idle`,
  `{id}_active`, `{id}_anim`, `belt_{id}`, `belt_{id}_anim`, `port_{id}`, `item_{id}`, `cage_{id}`.
  A module index above 5 gives `None`.
- `pub const fn perf_all_for(is_dark: bool) -> [Self; 56]`: the stills first, in painting order
  (P3.5), then the atlases, the pulse and the products: `Base`; `Module(i, false)` and
  `Module(i, true)` for `i` in 0..6; `Belt(i)` x6; `Port(i)` x6; `Core`; `CorePorts`; `Cage(i)` x6;
  `Links`; `Holo`; `CorePulse`; `CoreAnim`; `HoloAnim`; `ModuleAnim(i)` x6; `BeltAnim(i)` x6;
  `Item(i)` x6.
- `prefix()` of a `Perf` id is `"nexus"` (the chamber's keep list in `root_shell.rs` stays as it
  is); `polarity()` is `Some(is_dark)`; `storage_manifest_key` is `None`.
- Manifest types (all `#[derive(Clone, Debug, Deserialize)]`), reusing the hub's:
  ```rust
  pub struct PerfRectMeta { pub rect: [f32; 4] }
  pub struct PerfHoloMeta { pub rect: [f32; 4], pub anim: OrbitalAnimMeta }
  pub struct PerfThemeMeta {
      pub base: OrbitalBaseMeta, pub core: OrbitalCoreMeta,
      pub modules: HashMap<String, OrbitalModuleMeta>, pub belts: HashMap<String, OrbitalBeltMeta>,
      pub links: PerfRectMeta, pub holo: PerfHoloMeta, pub cages: HashMap<String, PerfRectMeta>,
  }
  pub struct PerfDioramaMeta {
      pub canvas_w: u32, pub canvas_h: u32,
      pub link_from: HashMap<String, [f32; 2]>, pub link_to: [f32; 2],
      pub light: PerfThemeMeta, pub dark: PerfThemeMeta,
  }
  ```
  `const fn perf_key(idx: u8) -> Option<&'static str>` (0 `cpu`, 1 `gpu`, 2 `mem`, 3 `disk`,
  4 `net`, 5 `pwr`). `PerfDioramaMeta::theme(&self, is_dark: bool) -> &PerfThemeMeta` and
  `link_from_by_index(&self, idx: u8) -> Option<[f32; 2]>`; `PerfThemeMeta::module_by_index`,
  `belt_by_index`, `cage_by_index` (`idx: u8`, each `Option<&..>`).
  `pub fn perf_meta() -> &'static PerfDioramaMeta` (a `OnceLock`, as `orbital_meta`).
- Tests: the manifest parses and both themes hold all six modules, belts and cages and all six
  `link_from`; every atlas of both themes decodes to exactly `frames x (w + 2g)` by
  `rows x (h + 2g)` px, with `rows` = 2 for the six units and 1 for the core, the belts and the
  holo; in both themes the `back` belts are exactly `cpu` and `disk`; `hitbox`, `anchor`, `from`,
  `to`, `travel_s` and `slots` are equal between the two themes for every id; no two module hit
  boxes of a theme overlap. The "decode all assets" test also decodes the 112 `Perf` ids and its
  name counts them (79 + 112 = 191).

**Task B removes:** `ModelAssetId::NexusBase`, `NexusModule`, `nexus_all_for`, `NexusBaseMeta`,
`NexusModuleMeta`, `NexusDioramaMeta`, `nexus_meta`, every arm and test line that names them, and
the files `crates/corepilot-ui/assets/models/nexus_*.webp` (26) and `nexus_meta.json`. The
"decode all assets" test then counts 165.

## P2. `shell/hub_line.rs` becomes generic over the number of units (Task A)

`shell/mod.rs` declares it `pub(crate) mod hub_line;` (it must be reachable as
`crate::shell::hub_line`; widen `shell` itself only if it is not reachable from `views`).

- `pub(crate) struct LineSpec<const N: usize>` and `pub(crate) struct Line<const N: usize>`: every
  `[T; UNITS]` in them becomes `[T; N]`; `step` takes `loads: [f32; N]` and `&LineSpec<N>`.
  `UNITS` stays 4 with the doc "units of the hub's line", and two aliases are added:
  `pub(crate) type HubLine = Line<UNITS>;` and `pub(crate) type HubLineSpec = LineSpec<UNITS>;`.
  `shell/hub_lens.rs` names those two where it names `Line` and `LineSpec` today; nothing else in
  it changes.
- `Line::new()` gives conveyor `i` the head `stagger(i)`:
  ```rust
  /// Where conveyor `i` starts in its slot, so that no two of the first eight tick together:
  /// 0, 1/2, 1/4, 3/4, 1/8, 5/8, 3/8, 7/8 (the bits of `i` mirrored about the binary point).
  fn stagger(i: usize) -> f32 {
      let (mut x, mut f, mut k) = (0.0, 0.5, i);
      while k > 0 {
          if k & 1 == 1 {
              x += f;
          }
          f *= 0.5;
          k >>= 1;
      }
      x
  }
  ```
  (`belts: std::array::from_fn(|i| belt(stagger(i)))`). For `N = 4` these are the heads the hub
  has today, so the hub does not change.
- What the lens and the stage both need moves from `hub_lens.rs` into `hub_line.rs`, `pub(crate)`,
  unchanged in what it does: `capture_running()`, `stats_path()`, `stats_line(frames, seconds)`
  with its test, `STATS_WINDOW`; and the counting of `HubLensView::count_frame` becomes
  ```rust
  /// Running frames counted since the start of the current stats window, and that start (LC5).
  #[derive(Default)]
  pub(crate) struct FrameStats(Option<(u32, Instant)>);
  impl FrameStats {
      /// Counts a running frame drawn at `now`. After `STATS_WINDOW` of running it starts a new
      /// window and returns the line to write for the one that ended.
      pub(crate) fn count(&mut self, now: Instant) -> Option<String>;
      /// The line rests: the window is dropped.
      pub(crate) fn reset(&mut self);
  }
  ```
  (the same arithmetic as today: the first counted frame opens a window with 0 frames; a later
  one adds 1; when the window's age reaches `STATS_WINDOW` the line is
  `stats_line(frames, elapsed)` and the window restarts at `(0, now)`). `HubLensView` holds a
  `FrameStats` where it holds `stats` today; `count_frame` keeps only the `stats_path()` test and
  the write off the UI thread. `std::time::Instant` and `Duration` are not GPUI types.
- Tests: the existing ones keep passing, written against `UNITS`; new: `stagger` of 0..8 is the
  list above; the conveyors of `Line::<6>::new()` are empty and a `Line::<6>` stepped at load 1
  ships on all six; `FrameStats`: no line before `STATS_WINDOW`, then a line whose frame count
  is the number of counted frames after the first, and after `reset` the next frame opens a new
  window.

## P3. `PerfStageView` (`views/nexus_perf_stage.rs`, new; `mod nexus_perf_stage;` in `views/mod.rs`)

The stage as a view of its own, beside the page's view (P5), built like `HubLensView`
(`shell/hub_lens.rs`; read it first and follow its shapes, names aside). It owns everything the
scene shows and nothing of the inspector.

### P3.1 State

```rust
pub(crate) struct PerfStageView {
    perf: WeakEntity<NexusPerfView>,
    line: Line<6>,
    /// Time of the line's last step; `None` while it rests.
    last: Option<Instant>,
    /// How far each unit's link light has run from its mast to the core (0..1), by module index.
    link_phase: [f32; 6],
    /// Phase of the rings over the core (0..1).
    holo_phase: f32,
    /// The pointer's pull on the scene, each axis -1..=1, glided.
    parallax: [f32; 2],
    hovered: Option<SubsystemKind>,
    /// When the base first showed: the units rise into place once from here.
    revealed_at: Option<Instant>,
    stats: FrameStats,
    _perf: Subscription,        // cx.observe(&perf, |_, _, cx| cx.notify())
    _activation: Subscription,  // cx.observe_window_activation(window, |_, _, cx| cx.notify())
}
```

`pub(crate) fn new(perf: &Entity<NexusPerfView>, window: &mut Window, cx: &mut Context<Self>) -> Self`.
`fn set_hovered(&mut self, kind: SubsystemKind, hovered: bool, cx: &mut Context<Self>)`: today's
`NexusPerfView::set_hovered_subsystem`, moved (same rule, notifies only on a change).

### P3.2 Constants

```rust
/// Upward shift of a fully lifted unit (and of its callout anchor), px.
const MODULE_LIFT: f32 = 5.0;
/// Distance each unit rises into place on the first reveal, px.
const MODULE_RISE: f32 = 10.0;
/// Width of the diorama as a share of the stage left of the inspector.
const SCENE_SPAN: f32 = 1.28;
/// Canvas `v` that sits on the middle of the stage's height above the bottom bar.
const SCENE_V: f32 = 0.53;
/// Opacity of the cage of a unit that is hovered and not selected.
const CAGE_HOVER: f32 = 0.4;
/// Seconds a link light takes from mast to core at full load, its size in px, and the share of
/// its path over which it fades in and out.
const LINK_LOOP_S: f32 = 1.8;
const LINK_DOT: f32 = 4.0;
const LINK_EDGE: f32 = 0.12;
/// Farthest the pointer moves the scene, px (half of it vertically), and how fast it follows (1/s).
const PARALLAX_PX: f32 = 6.0;
const PARALLAX_RATE: f32 = 8.0;
/// Gap under the stage that the bottom bar takes: its 32 px strip and 8 px of air.
const BAR_H: f32 = 40.0;
```

`DIORAMA_DEPTH_ORDER` moves here unchanged (Cpu, Disk, Mem, Power, Gpu, Net): the painting order
of the units. `BACK: [SubsystemKind; 4]` = Cpu, Disk, Mem, Power (painted before the core) and
`FRONT: [SubsystemKind; 2]` = Gpu, Net (painted after everything of the line).

`CALLOUT_UV` (block positions on the new canvas, by `SubsystemKind::index`):

| Unit | `[u, v]` |
|---|---|
| CPU | `[0.270, 0.105]` |
| GPU | `[0.085, 0.800]` |
| RAM | `[0.075, 0.250]` |
| DISK | `[0.545, 0.100]` |
| NET | `[0.640, 0.830]` |
| PWR | `[0.700, 0.205]` |

### P3.3 Geometry (pure functions, tested)

- `fn inspector_w(page_w: f32) -> f32 { (page_w * 0.40).clamp(360.0, 480.0) }` (the column of P4).
- `fn diorama_rect(page: Size<Pixels>, core_u: f32) -> Bounds<Pixels>` (page-local):
  `free_w = max(page.w - inspector_w(page.w) - 16, 32)`; `free_h = max(page.h - BAR_H, 32)`;
  `dw = free_w * SCENE_SPAN`, `dh = dw * 1120 / 1680`; if `dh > free_h * 1.10` then
  `dh = free_h * 1.10` and `dw = dh * 1680 / 1120`;
  `origin = (free_w * 0.5 - dw * core_u, free_h * 0.5 - dh * SCENE_V)`. `core_u` is
  `perf_meta().link_to[0]`. So the core stands on the middle of the free stage, and the right end
  of the deck and its ground run under the inspector.
- `fn shifted(rect: Bounds<Pixels>, parallax: [f32; 2]) -> Bounds<Pixels>`: `rect` moved by
  `(-parallax[0] * PARALLAX_PX, -parallax[1] * PARALLAX_PX * 0.5)`.
- `fn callout_origin(kind, rect: Bounds<Pixels>, page: Size<Pixels>) -> Point<Pixels>`: today's
  `callout_tag_origin` with `CALLOUT_UV` above and the clamp box `x` in `6 ..= free_w - 134`
  (`free_w` as in `diorama_rect`), `y` in `4 ..= page.h - BAR_H - 90`.
- `fn link_alpha(phase: f32) -> f32 { (phase.min(1.0 - phase) / LINK_EDGE).clamp(0.0, 1.0) }`.
- `fn glide(from: f32, to: f32, dt: f32) -> f32 { from + (to - from) * (dt * PARALLAX_RATE).min(1.0) }`.
- `fn pointer_pull(pointer: Point<Pixels>, viewport: Size<Pixels>) -> [f32; 2]`: per axis
  `((pointer - viewport / 2) / (viewport / 2)).clamp(-1, 1)`; `[0, 0]` when a viewport side is not above 0.

### P3.4 Render, in this order

1. Read the feed (P4): `perf.read(cx).stage_feed().clone()`; if the page is gone, render the
   empty root `div().absolute().inset_0()`.
2. `dark = Ef::of(cx).dark`; `meta = perf_meta()`; `theme = meta.theme(dark)`.
   `ModelCacheGlobal::prefetch(&ModelAssetId::perf_all_for(dark), window, cx)`. Once
   `Perf(Base, dark)` is decoded and `revealed_at` is `None`, `revealed_at = now`.
3. The line. `running = hub_line::running(motion::motion_on(cx), self.revealed_at.is_some(), false,
   false, window.is_window_active() || hub_line::capture_running(), ui_occluded() || main_hidden())`
   (both from `corepilot_core::ui_visibility`). If running: `dt = min(now - last, MAX_STEP_S)` (0 on the first
   running frame); `line.step(dt, feed.loads, spec)`; per unit `i`:
   `link_phase[i] = fract(link_phase[i] + dt * hub_line::rate(feed.loads[i]) / LINK_LOOP_S)`;
   `holo_phase = fract(holo_phase + dt / theme.holo.anim.loop_s)`; `pull = pointer_pull(
   window.mouse_position(), window.viewport_size())` and `parallax[a] = glide(parallax[a], pull[a], dt)`;
   `last = Some(now)`; the frame is counted (a `FrameStats` field, written out as `HubLensView`
   writes its own: the `COREPILOT_LINE_STATS` hook of LC5 serves both lines);
   `window.request_animation_frame()`. If not running: `last = None`, the stats are reset, nothing is
   scheduled, and `parallax` keeps its value (with motion off it is `[0, 0]` and stays there).
   The `LineSpec<6>` is built once per theme from the manifest (two `OnceLock`s or one holding
   both): `belt_loop_s` = the `cpu` belt's `anim.loop_s`, `core_loop_s` = `core.anim.loop_s`,
   per unit `unit_loop_s` = its `anim.loop_s`, `travel_s` and `slots` from its belt.
4. Motion of the units (all keyed in this view; these are today's lines of
   `render_open_3d_stage`, moved): per unit `i`, `hot = hovered == Some(kind)`,
   `lift[i] = motion::toward(("nxs-mod-lift", i), kind == feed.focused || hot, dur::HOVER_COLOR, window, cx)`;
   the reveal cascade over `DIORAMA_DEPTH_ORDER` exactly as today (`stagger_delay`, `dur::ENTER`,
   `MODULE_RISE`, the frame request while it runs) from `self.revealed_at`;
   `shift[i] = (1 - risen) * MODULE_RISE - MODULE_LIFT * lift[i]`.
   New: `cage[i] = max(sel, CAGE_HOVER * hov)` with
   `sel = motion::toward(("nxs-cage-sel", i), kind == feed.focused, dur::SELECT, window, cx)` and
   `hov = motion::toward(("nxs-cage-hov", i), hot, dur::HOVER_COLOR, window, cx)`; and
   `cage_rise[i] = sel` when the unit is the focused one, else 1 (a hovered cage is whole).
5. `rect = shifted(diorama_rect(feed.page, meta.link_to[0]), parallax)`. Everything below is laid
   out in `rect`.
6. Elements, back to front (P3.5), then the callouts and the hit targets (P3.6).

### P3.5 Painting: strictly back to front

A layer whose image is not decoded yet is skipped. A cell of frame 0 is not painted (it equals the
still under it). Sprites are `ModelAssetId::Perf(.., dark)`, rects from `theme`. "Unit `k`" means:
its sprite (`Module(i, active)` at `active_rect`, falling back to the idle sprite at `idle_rect`
while the active one decodes; `active` = `kind == feed.focused || hot`), moved down by `shift[i]`,
then its motion cell `(hub_line::frame(line.unit_phase[i], frames), row)` with `row` = 1 when the
active sprite was drawn, else 0, moved by the same `shift[i]`.

Canvas 1 (one `canvas` element filling the root):

1. `Base` at `base.rect`.
2. Units Cpu, Disk, Mem, Power, in this order.
3. The conveyors of Cpu and Disk (`back = true`): `Belt(i)` at `belts.rect`, then its chevron cell
   `(frame(line.belt_phase, frames), 0)`.
4. The products on those two conveyors (rule below).
5. The output ports of those two conveyors: `Port(i)` at `belts.port_rect`.
6. `Core` at `core.rect`, then its cell `(frame(line.core_phase, frames), 0)`.
7. The conveyors of Mem, Power, Gpu, Net (`back = false`), each followed by its chevron cell.
8. The products on those four conveyors.
9. The output ports of those four conveyors, then `CorePorts` at `core.ports_rect`.

Then the pulse, an element of its own mounted only while `line.pulse() > 0`: `CorePulse` at
`core.pulse_rect` in a canvas inside `div().absolute().inset_0().opacity(line.pulse())`.

Canvas 2:

10. Units Gpu, Net.

Then, each an element of its own because it carries an opacity:

11. For every unit with `cage[i] > 0`: `Cage(i)` at `cages.rect` in a canvas inside
    `div().absolute().inset_0().opacity(cage[i])`. The canvas paints it under a content mask that
    is the cage's bounds with its top edge lowered by `(1 - cage_rise[i]) x height`, so a cage
    that is being selected grows from its foot upward. A cage is not moved by `shift`.

Canvas 3:

12. `Links` at `links.rect`.
13. The link lights, only while the line is running: per enabled unit `i` (`feed.enabled[i]`), a
    filled circle of diameter `LINK_DOT` (a quad with corner radius `LINK_DOT / 2`) centred on
    `project_uv(rect, from + (to - from) x link_phase[i])` (`from` = `link_from_by_index(i)`,
    `to` = `link_to`), in that unit's hue (`SubsystemKind::hue` resolved through the theme, as the
    callout resolves it) with its alpha multiplied by `link_alpha(link_phase[i])`.
14. `Holo` at `holo.rect`, then its cell `(frame(holo_phase, frames), 0)`.

A product at `t` is painted with `Item(i)` into `product_bounds(rect, belt, t)`, always at full
size. Products of one conveyor are painted far to near, as in the hub (52-hub-line.md LA5): in
the order of increasing `v` of their path point.

All three canvases and the elements between them sit in one wrapper
`div().absolute().inset_0()`; nothing in it handles the pointer.

### P3.6 Callouts and hit targets (today's code of `render_open_3d_stage`, moved)

- One callout per enabled card, inside `motion::swap(("nxs-callout", idx), shown, SwapDir::None, ..)`
  exactly as today: `EfCallout::new(code, value).hue(kind.hue()).anchor(ax, ay + shift[idx]).at(tx, ty)`
  with `(ax, ay) = project_uv(rect, modules.anchor)` and `(tx, ty) = callout_origin(kind, rect, feed.page)`;
  and the hit area over its block carrying the sub line, unchanged. `value` and `sub` come from
  `feed.callout[idx]`. Hover calls `set_hovered` of this view; click calls
  `NexusPerfView::focus_subsystem` through the weak handle.
- One hit target per unit at `compute_subrect_bounds(rect, modules.hitbox)`, ids
  `("nxs-mod-hit", idx)`, as today: hover calls `set_hovered`, click calls `focus_subsystem`.
  The stage-wide `on_mouse_down` fallback and `module_hits` are removed (the targets do it).
- The root is `div().absolute().inset_0()` holding the layers wrapper, the callouts and the hit
  targets, in this order.

## P4. `NexusPerfView` (`views/nexus_perf.rs`)

It keeps the data, the texts, the inspector, the bottom-left bar and the card picker, and becomes
a cached view. It no longer draws the scene.

- New field `stage: Entity<PerfStageView>`, made in `new` (as `OrbitalHubView::new` makes its lens
  view); `pub(crate) fn stage_view(&self) -> &Entity<PerfStageView>`.
- New, written on every render and read by the stage:
  ```rust
  #[derive(Clone)]
  pub(crate) struct StageFeed {
      /// Size of the page's area, px (measured; estimated before the first paint).
      pub page: Size<Pixels>,
      pub focused: SubsystemKind,
      /// By `SubsystemKind::index`: the card is enabled (its callout and link light show).
      pub enabled: [bool; 6],
      /// By `SubsystemKind::index`: the callout's value and its sub line.
      pub callout: [(SharedString, SharedString); 6],
      /// By `SubsystemKind::index`: how hard the unit works, 0..=1.
      pub loads: [f32; 6],
  }
  ```
  `pub(crate) fn stage_feed(&self) -> &StageFeed`. `loads[i]` is `texts[i].readout.gauge` clamped
  to 0..=1 (a NaN counts as 0): the same share the inspector's gauge shows, so a unit works as
  hard as its gauge reads. `callout[i]` is `texts[i].callout`. Before the first render the feed
  holds: the estimate of `page`, `focused` = the initial subsystem, `enabled` from the settings,
  empty texts, loads 0.
- `page`: today's `measured_stage` becomes `measured_page`, measured by a `canvas` that fills the
  root and paints nothing (its prepaint is today's: when the bounds differ from the stored size
  by 0.5 px or more, store them through `cx.defer` and notify). The estimate before the first
  paint is `((vw - 118).max(480), (vh - 152).max(260))`.
- Root: `div().relative().size_full()` with, in this order: the measuring canvas
  (`absolute().inset_0()`); the bottom bar exactly as today (`h_flex().absolute().left_0().bottom_0()…`
  with the tabs and the card picker); the inspector column
  `v_flex().absolute().top_0().right_0().bottom_0().w(px(inspector_w))` with
  `inspector_w = (page.w * 0.40).clamp(360, 480)` holding `render_focused_inspector` unchanged.
  `inspector_width(stage_w)` is replaced by that width (`content_w = inspector_w - PANEL_PAD * 2`);
  its test is rewritten for the new function. The root handles no pointer event itself, so what
  the bar and the column do not take reaches the stage under it. The column `.occlude()`s: the
  part of the scene that runs under it gets no hover and no click.
- Moved to the stage or removed (with their tests, constants and imports): `hovered_subsystem`,
  `set_hovered_subsystem`, `focus_started` (and its two writes), `revealed_at`, `module_hits`,
  `deck`, `StagePaint`, `DeckPaths`, `ModuleHitRects`, `paint_deck`, `paint_hover_ring`,
  `paint_modules`, `line_path`, `ellipse_path`, `placed`, `hub_radii`, `reticle_radii`,
  `paintable` (moved if the canvas still needs it), `HUB_CENTER_UV`, `CALLOUT_UV`, `CALLOUT_SUB_X`
  (moved), `nexus_diorama_rect`, `module_footprint_uv`, `callout_tag_origin`,
  `DIORAMA_DEPTH_ORDER` (moved), `MODULE_LIFT`, `MODULE_RISE` (moved), `TRACE_W`, `TRACE_FILL_W`,
  `RETICLE_*`, `RING_W`, `ELLIPSE_SEGMENTS`, the scene half of `render_open_3d_stage` (what is
  left of that function builds the bottom bar only: rename it `render_bottom_bar`), the
  `ModelCacheGlobal::prefetch` and reveal lines of `render`. The bus traces, the hub ring, the
  hover ring and the reticle are gone: the cage and the links replace them.
- `SubsystemKind::hue` becomes `pub(crate)`; `card_enabled` stays here and fills `enabled`.
- A cached view is rendered again only when it is notified or its bounds change (52-hub-line.md
  LC4). `new` keeps, as the hub does (`orbital_hub.rs`, the five `observe_global` lines):
  `cx.observe_global::<EndfieldTokens>`, `::<Lang>`, `::<FxTier>`, `::<EndfieldFonts>`,
  `::<CorePilotGlobal>`, each notifying. Everything else that changes what it shows already
  notifies it (telemetry, GPU detail, settings, selection, toggles, the measured size).
- `pub(crate) fn stage(perf: &Entity<NexusPerfView>, cx: &App) -> AnyElement`, the twin of
  `orbital_hub::stage`: `div().size_full().relative().overflow_hidden()` with two children, in
  this order: `AnyView::from(perf.read(cx).stage_view().clone()).cached(over())` and
  `AnyView::from(perf.clone()).cached(over())`, `over` = `StyleRefinement::default().absolute().inset_0()`.

## P5. `views/control_nexus.rs`

In the `motion::swap` of the section content, `SectionHost::Perf` returns
`nexus_perf::stage(&perf_view, cx)` (`cx` is the closure's third argument) where it returns
`perf_view.clone().into_any_element()` today. Nothing else changes.

## P6. Contract, tests, acceptance

- This is the app's second ambient loop, with the bounds of the first (52-hub-line.md L7): it
  exists only while the performance section is on screen, uncovered and in the active window; a
  line frame renders the shell, the chamber's container and `PerfStageView`, and **not**
  `NexusPerfView`; a step allocates nothing; the manifest and the `LineSpec` are looked up, never
  parsed, cloned or rebuilt per frame; no path is built per frame. With motion off
  (`FxTier::Eco` or reduce-motion) the line never runs and the stage shows the stills.
- Tests (`nexus_perf_stage.rs`): `diorama_rect` puts canvas point `(core_u, SCENE_V)` on
  `(free_w / 2, free_h / 2)` and keeps the 3:2 shape, for a wide and for a tall page; the six
  callout hit areas (their origin and a 120 x 46 box: label, value and sub line) overlap neither
  each other nor any module hit box and end above `page.h - BAR_H`, at page sizes 942 x 528 (the
  smallest window), 1127 x 580, 1293 x 680, 1616 x 740, 1720 x 1000 and 2400 x 1300; `link_alpha` is 0 at both ends and 1
  from `LINK_EDGE` to `1 - LINK_EDGE`; `glide` reaches its target for `dt >= 1 / PARALLAX_RATE`
  and does not move for `dt = 0`; `pointer_pull` is `[0, 0]` at the middle and clamps at the
  edges; `shifted` moves by at most `PARALLAX_PX` and half of it. The tests of the removed code go
  with it; every other existing test keeps passing.
- Acceptance: performance section in front: chevrons run toward the core on all six conveyors;
  every product leaves its unit's output port already whole and slides under a core intake hood;
  the back two pass behind the core; the core's bands flash on arrival; every unit shows its own
  working motion, faster under load; a light runs along every link to the core; the rings over the
  core turn. Hovering a unit lifts it, switches it to its active sprite and shows its cage at
  0.4; selecting it grows the cage from the foot. Moving the pointer moves the whole scene by a
  few px against it. Another window in front, or `Eco`: no frame is scheduled. Both themes.
  `cargo check` and the tests pass with zero warnings; no `#[allow]`, no dead code.

---

# Revision A · the stage asks for its feed (2026-11-20, same day)

Two things the first build showed. Where this revision contradicts a line above, this one holds.

**A1. The feed is built when the stage asks for it.** The stage view stands before the page's
view in the tree (it must lie under it), so within one frame it renders first: a feed that the
page writes in its own render reaches the stage one frame late, and while the line rests (no
frame of its own) that is the next telemetry tick, a second later. So the feed is no longer a
field written by the page's render:

- `NexusPerfView` loses the field that holds the feed and the line of `render` that writes it.
  `stage_feed` becomes `pub(crate) fn stage_feed(&mut self, lang: Lang) -> StageFeed`: it calls
  `self.refresh_texts(lang)` (which does nothing when the texts are current) and returns the feed
  built from the view's state at that moment (`page` = `measured_page` or the estimate, which
  then needs the viewport: the function also takes `viewport: Size<Pixels>`; `focused`,
  `enabled`, `callout`, `loads` as P4 defines them).
- `PerfStageView::render` step 1 becomes: `lang` as the page reads it
  (`cx.try_global::<Lang>().copied().unwrap_or_default()`), then
  `let feed = perf.update(cx, |page, _| page.stage_feed(lang, viewport))` with
  `viewport = window.viewport_size()` (if the page is gone, the empty root). It updates the page
  only to read: nothing is notified.
- Everything that changes what the feed holds already notifies the page (selection, cards,
  telemetry, the measured size), and the stage observes the page, so it renders in that same
  frame with the state of that frame. Nothing else changes: the page stays a cached view, and a
  line frame still does not render it.
- Tests: none of the pure functions change. If a test read the stored feed, it reads the built one.

**A2. The scene comes home when motion is off.** In step 3 of P3.4, when the line is not running
and `motion::motion_on(cx)` is false, `parallax = [0.0, 0.0]`. (At rest for another reason, an
inactive or covered window, it keeps its value, so the scene does not jump when the window
comes back.)
