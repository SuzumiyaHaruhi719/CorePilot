//! Chamber 0: the orbital hub, family "watch terminal" (the game's ESC terminal).
//!
//! The chrome (rings, keys, glows, key labels, wordmark) replays `watch_chrome_data.rs`, measured
//! from the game's Watch menu; the lens holds the hardware diorama and the docks hold live status.
//! Spec: `design-system/pages/51-hub-watch.md` (W1–W7) over `50-hub.md`. Every clock is finite,
//! so the screen settles to 0 FPS once the deploy, hover, sway and telemetry glides end. The one
//! exception is the diorama's production line (`design-system/pages/52-hub-line.md`): it runs only
//! while the hub is deployed, uncovered and in the active window, at the display's rate, and
//! redraws only the lens view (`hub_lens.rs`) beside this one, which is drawn as a cached view
//! (Revision C). While nothing of the chrome moves, it is painted as one image baked on a
//! background thread (`hub_bake.rs`, Revision D).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Local;
use corepilot_core::win_util::{self, Overview};
use corepilot_theme::ef::motion::{self, dur};
use corepilot_theme::ef::{
    ChipKind, Ef, EfChip, EfConfirmBar, EfHue, EfProgress, EfScrim,
    EfSegmented, EfStage, EfText, EfToggle, EfTone, ProgressKind, StageKind, ef_text, spaced,
    tooltip,
};
use corepilot_theme::{CubicBezier, EndfieldFonts, EndfieldTokens, FxTier, Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Bounds, ClickEvent, Context, Corners, CursorStyle,
    Div, ElementId, Entity, FillOptions, FillRule, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, ObjectFit,
    ParentElement as _, Path, PathBuilder, PathStyle, Pixels, Point, Render, RenderImage,
    SharedString, Stateful, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    StyledImage as _, Subscription, Task, TextRun, TransformationMatrix, WeakEntity, Window,
    canvas, div, img, point, px, rgb, size,
};

use super::hub_bake::{self, BakeItem, BakeJob};
use super::hub_card;
use super::hub_lens::{HubLensView, LensLabels};
use super::hub_line;
use super::watch_chrome_data::{
    DESIGN_H, DESIGN_W, FIXED, GLOWS, Glow, HOVER_BLINK, HOVER_CONTENT_LIFT, HOVER_KEY_LIFT,
    HOVER_RELEASE, HOVER_TOP, KEYS, Key, KeyKind, LABELS, LAYERS, Label, Layer, Motion, RINGS,
    Role, SWAY_PITCH_CURVE, SWAY_PITCH_MAX, SWAY_TIME, SWAY_YAW_CURVE, SWAY_YAW_MAX, Sub, UNITS,
    Unit, VERTS, WORDMARK,
};
use crate::app_model::{
    CorePilotGlobal, HardwareUnit, NavTarget, NexusSection, ProtocolSection,
};
use crate::model_assets::{orbital_meta, project_uv};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FocusPrism {
    Cpu,
    Gpu,
    Disk,
    Thermal,
}

impl FocusPrism {
    /// Painter order of sprites and hit boxes, back to front (W6 Revision B).
    pub(super) const PAINTER_ORDER: [Self; 4] = [Self::Cpu, Self::Thermal, Self::Disk, Self::Gpu];

    #[inline]
    pub(super) const fn model_index(self) -> u8 {
        match self {
            Self::Cpu => 0,
            Self::Gpu => 1,
            Self::Disk => 2,
            Self::Thermal => 3,
        }
    }

    /// CPU and THERMAL stand behind the protocol core: they are painted before it (52-hub-line.md
    /// LA5 step 2), DISK and GPU after it and after its pulse (step 11).
    pub(super) const fn behind_core(self) -> bool {
        matches!(self, Self::Cpu | Self::Thermal)
    }

    #[inline]
    pub(super) fn nav_target(self) -> NavTarget {
        match self {
            Self::Cpu => NavTarget::Hardware(HardwareUnit::CpuCores),
            Self::Gpu => NavTarget::Hardware(HardwareUnit::GpuEngine),
            Self::Disk => NavTarget::Storage {
                auto_scan_system: false,
            },
            Self::Thermal => NavTarget::Hardware(HardwareUnit::ThermalFans),
        }
    }

    /// (sprite hit box id, callout click target id).
    pub(super) const fn ids(self) -> (&'static str, &'static str) {
        match self {
            Self::Cpu => ("orb-hit-cpu", "orb-prism-cpu"),
            Self::Gpu => ("orb-hit-gpu", "orb-prism-gpu"),
            Self::Disk => ("orb-hit-disk", "orb-prism-disk"),
            Self::Thermal => ("orb-hit-thermal", "orb-prism-thermal"),
        }
    }

    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Disk => "DISK",
            Self::Thermal => "THERMAL",
        }
    }

    pub(super) const fn hue(self) -> EfHue {
        match self {
            Self::Cpu => EfHue::Cpu,
            Self::Gpu => EfHue::Gpu,
            Self::Disk => EfHue::Disk,
            Self::Thermal => EfHue::Temp,
        }
    }

    /// Callout block `(dx, dy, w, h)` from the diorama centre, in legacy lens units (W6: as today
    /// relative to the diorama square).
    const fn callout(self) -> [f32; 4] {
        match self {
            Self::Cpu => [-224.0, -80.0, 90.0, 30.0],
            Self::Thermal => [126.0, -96.0, 98.0, 32.0],
            Self::Disk => [-168.0, 108.0, 90.0, 30.0],
            Self::Gpu => [78.0, 98.0, 92.0, 32.0],
        }
    }
}

// Stage, deploy and retract (W1, W4), design px and seconds.
/// Pivot of unit scale and spin and of the whole-hub approach.
const PIVOT: [f32; 2] = [989.0, 473.0];
/// Menu-plane foreshortening of spins: `y − 473` is divided by this before rotating.
const PLANE: f32 = 0.927;
/// Launch vectors start at the lens centre (W3).
const LENS_CENTRE: [f32; 2] = [989.0, 540.0];
const LENS: &str = "lens";
const E: CubicBezier = CubicBezier::STANDARD;
const DEPLOY_END: f32 = 0.75;
/// Units without their own deploy motion fade in over this window.
const STILL_FADE: (f32, f32) = (0.20, 0.617);

// Keys (W3).
/// A Left/Tile hover stops counting at the end of `HOVER_CONTENT_LIFT`.
const HOVER_SPAN: f32 = HOVER_CONTENT_LIFT[HOVER_CONTENT_LIFT.len() - 1].0;
/// Blade and Quit hover ease, ms.
const LIT_MS: u64 = 100;
const LIT_GAIN: f32 = 0.25;
const PRESSED_ALPHA: f32 = 0.78;
const WHITE: u32 = 0xFF_FFFF;
/// Colour of `Shadow` layers in light mode (W2).
const LIGHT_SHADOW: u32 = 0x80_8080;

// CorePilot content (W6), design px.
const DIORAMA_C: [f32; 2] = [989.0, 537.0];
const DIORAMA: f32 = 750.0;
/// Side of the old diorama square the callout table was drawn against.
const LEGACY_DIORAMA: f32 = 408.48;
/// Module rise on selection, legacy lens units.
const MODULE_LIFT: f32 = 4.5;
const TITLE_C: [f32; 2] = [989.0, 770.0];
/// Hazard row: centre x, bottom edge y, gap.
const HAZARD_ROW: [f32; 3] = [989.0, 175.0, 6.0];
/// Recorder / OSD status chip row: centre x, bottom edge y.
const STATUS_ROW: [f32; 2] = [989.0, 138.0];
/// Clock dock on the banner card: x, y, width, height of the box inscribed in the card. Only
/// the width plans the row now (`core_block`, `tag_fits`): the dock itself is painted in the
/// card's perspective by `hub_card.rs`.
const CLOCK_DOCK: [f32; 4] = [1359.0, 54.0, 385.0, 95.0];
/// Clock dock: gap between the core-load block and the clock column, gap inside the column,
/// width of the core-load block.
const CLOCK_GAP: f32 = 14.0;
const CLOCK_COL_GAP: f32 = 4.0;
const CORE_BLOCK: f32 = 250.0;
/// Narrowest core cell, px: the block stops narrowing here.
const MIN_CELL_W: f32 = 2.0;
const CLOCK_TAG: &str = "SYS CHRONOMETER";
/// Width `EfMicroTag` adds to its text, px: 2 × 4 padding and the 44 hatch tail.
const MICRO_TAG_CHROME: f32 = 52.0;
/// OPTIMIZE capsule: x, y, width, height; padding-x, gap; floors of height and padding-x, px.
const OPT_DOCK: [f32; 4] = [601.0, 198.0, 299.0, 51.0];
const OPT_PAD: f32 = 16.0;
const OPT_GAP: f32 = 8.0;
const OPT_MIN_H: f32 = 34.0;
const OPT_MIN_PAD: f32 = 10.0;
/// Docks: x, y, width.
const HOST_DOCK: [f32; 3] = [195.0, 918.0, 264.0];
const PLAN_DOCK: [f32; 3] = [1466.0, 826.0, 380.0];
/// Plan segment index past the three options: no capsule, so a custom or unknown plan leaves every
/// segment clickable (`EfSegmented` gives the selected segment no handler).
const PLAN_NONE: usize = 3;
const CELL_GAP: f32 = 4.0;
const CELL_H: f32 = 20.0;
/// Floor of the dock text scale (W6: token size times max(s, 0.75)).
const DOCK_TEXT_MIN: f32 = 0.75;
/// Stage scale of the default window (1346 / 1920): the title strip's text is at its token sizes
/// at and above it (W9 E2).
const TITLE_REF_S: f32 = 0.7;

// Stage fit (W1, Revision A "Resize"), logical px.
/// Chrome between the viewport and the stage until the first prepaint measures it: RootShell's
/// 40 px bezel and 24 px footer.
const SHELL_INSET: [f32; 2] = [0.0, 64.0];
const MIN_STAGE: [f32; 2] = [320.0, 240.0];
/// A measured chrome this far from the one in use refits the stage; layout rounding stays below.
const REFIT_PX: f32 = 1.0;
/// Sway targets closer than this many degrees to the one in flight are not taken (`aim_sway`):
/// about a tenth of a device pixel on the layer that shifts the most.
const SWAY_DEADBAND: f32 = 0.004;
/// Time constant of the sway follow (W5). The old per-move restart of the `SWAY_TIME` ease
/// trailed a moving pointer by about SWAY_TIME / 2; this trails it by SWAY_TAU and still lands a
/// single jump in about SWAY_TIME (6 τ leaves 0.25 %).
const SWAY_TAU: f32 = SWAY_TIME / 6.0;
/// Closer than this many degrees the follow lands on the target and stops asking for frames.
const SWAY_SETTLE: f32 = 0.002;

/// Snapshot of live hardware telemetry painted onto the Orbital Canvas.
#[derive(Clone)]
struct OrbitalTelemetry {
    cpu_pct: f32,
    mem_pct: f32,
    gpu_pct: Option<f32>,
    disk_pct: Option<f32>,
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    cpu_power: Option<f32>,
    /// Per-core load, 0..=1.
    per_core: Arc<[f32]>,
}

/// What the lens view draws, written by the hub on every render (52-hub-line.md LC2).
#[derive(Clone, Default)]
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
    /// Scale of the title strip's text (W9 E2): 1 at and above the default stage, down to
    /// `DOCK_TEXT_MIN`.
    pub title_k: f32,
    /// Opacity of the layers (today's `lens_alpha`) and of the labels (`lens_alpha * fade`).
    pub alpha: f32,
    pub label_alpha: f32,
    /// What `hub_line::running` needs from the hub, and the loads of L3.
    pub deployed: bool,
    pub retracting: bool,
    pub overlay_open: bool,
    pub loads: [f32; hub_line::UNITS],
}

/// Exit the power overlay asks for once the hub has retracted (O7).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RetractAction {
    Tray,
    Quit,
}

/// Pointer and press state of one key (W3).
struct KeyState {
    focus: FocusHandle,
    /// Bumped on every pointer enter; restarts the hover clock.
    enter: u64,
    /// Bumped on every pointer leave; restarts the release clock.
    leave: u64,
    /// Lift, content lift and blink last shown; the release blends down from here.
    last: [f32; 3],
}

/// Hit polygon of one key, stage-local px.
struct KeyHit {
    poly: Vec<[f32; 2]>,
    bounds: Bounds<Pixels>,
}

impl KeyHit {
    fn new(key: &Key, pose: Pose, f: &Frame) -> Self {
        let d = f.shift(hit_sway(key));
        let poly: Vec<[f32; 2]> = match key.hit_ring {
            Some(r) => ring(r)
                .iter()
                .map(|&v| f.place(pose, design(v), [0.0; 2], d))
                .collect(),
            None => key
                .hit_quad
                .iter()
                .map(|&p| f.place(pose, p, [0.0; 2], d))
                .collect(),
        };
        Self {
            bounds: poly_bounds(poly.iter().copied()),
            poly,
        }
    }
}

/// Holographic ESC orbital terminal (`Chamber 0`).
pub struct OrbitalHubView {
    overview: Overview,
    cpu_short: SharedString,
    deploy_seq: u64,
    hovered_prism: Option<FocusPrism>,
    /// Chrome around the stage (viewport minus stage size), measured at the last prepaint.
    stage_inset: [f32; 2],
    /// Stage bounds in window coordinates, written at prepaint for pointer mapping.
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    power_confirm_open: bool,
    /// Sequence of the retract in flight; its tray / quit action waits in `_retract_task`.
    retract: Option<u64>,
    _retract_task: Option<Task<()>>,
    exporting_logs: bool,
    _export_task: Option<Task<()>>,
    quick_ram_busy: bool,
    _quick_ram_task: Option<Task<()>>,
    // Cached runtime flags synced via CoreEvent (eliminates RwLock + deep clones on every render())
    osd_enabled: bool,
    update_available: bool,
    gpu_oc_blocked: bool,
    /// Sampler (metrics, sensors) generations the telemetry below was read at (O8).
    tel_gen: Option<(u64, u64)>,
    // Deadband-quantized primary telemetry targets (>=1.5% / >=1.0°C / >=1.0 W) so idle gauges
    // settle to 0 FPS.
    q_cpu_pct: f32,
    q_mem_pct: f32,
    q_gpu_pct: Option<f32>,
    q_disk_pct: Option<f32>,
    q_cpu_temp: Option<f32>,
    q_gpu_temp: Option<f32>,
    q_cpu_power: Option<f32>,
    core_loads: Arc<[f32]>,
    // Off-UI-thread Windows power plan quick-switcher state
    power_plan: Option<String>,
    power_plan_applying: bool,
    _power_plan_task: Option<Task<()>>,
    // Keys (W3): per-key state in `KEYS` order, the key under the pointer, the pressed key and
    // the hit polygons of the last render.
    keys: Vec<KeyState>,
    hover_key: Option<usize>,
    pressed_key: Option<usize>,
    hits: Vec<KeyHit>,
    // Camera sway (W5): `sway_now` follows `sway_to` (yaw, pitch in degrees); `sway_at` is the
    // last follow step, None while settled.
    sway_to: [f32; 2],
    sway_now: [f32; 2],
    sway_at: Option<Instant>,
    /// Rest layer paths per unit, rebuilt only when the stage changes (W2 caching).
    chrome: Vec<Option<Arc<UnitPaths>>>,
    /// Glow PNGs in `GLOWS` order, tinted by their `rgb`; decoded once off the UI thread on the
    /// first dark frame (light mode paints none).
    glows: Vec<Option<Arc<RenderImage>>>,
    glow_task: Option<Task<()>>,
    /// The rest chrome as one image (52-hub-line.md LD): the bake in use with its key, the rest key
    /// of the last render, and the job in flight.
    bake: Option<(BakeKey, Arc<RenderImage>)>,
    bake_seen: Option<BakeKey>,
    bake_task: Option<Task<()>>,
    // The lens and power views beside the hub in its stage (52-hub-line.md LC1), and what the
    // lens draws, written on every render (LC2).
    lens: Entity<HubLensView>,
    lens_labels: Entity<LensLabels>,
    power: Entity<HubPowerView>,
    feed: LensFeed,
    /// Observers of the globals the render reads: a cached view must be told they changed (LC4);
    /// and the release hook that frees the bake (LD5).
    _globals: [Subscription; 6],
}

impl OrbitalHubView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let overview = rt.overview();
        let cpu_short = compact_cpu_name(&overview.cpu_name);
        let session = rt.session_state();
        let osd_enabled = rt.osd_config().enabled;
        let update_available = session.latest_update.as_ref().is_some_and(|u| u.available);
        let gpu_oc_blocked = session.gpu_oc_block.is_some();
        let hub = cx.entity();
        let lens = cx.new(|cx| HubLensView::new(&hub, window, cx));
        let lens_labels = cx.new(|cx| LensLabels::new(&hub, cx));
        let power = cx.new(|cx| HubPowerView::new(&hub, cx));

        let mut view = Self {
            overview,
            cpu_short,
            deploy_seq: 0,
            hovered_prism: None,
            stage_inset: SHELL_INSET,
            stage_bounds: Rc::new(Cell::new(Bounds::default())),
            power_confirm_open: false,
            retract: None,
            _retract_task: None,
            exporting_logs: false,
            _export_task: None,
            quick_ram_busy: false,
            _quick_ram_task: None,
            osd_enabled,
            update_available,
            gpu_oc_blocked,
            tel_gen: None,
            q_cpu_pct: -100.0,
            q_mem_pct: -100.0,
            q_gpu_pct: None,
            q_disk_pct: None,
            q_cpu_temp: None,
            q_gpu_temp: None,
            q_cpu_power: None,
            core_loads: Arc::from([]),
            power_plan: None,
            power_plan_applying: false,
            _power_plan_task: None,
            keys: KEYS
                .iter()
                .map(|_| KeyState {
                    focus: cx.focus_handle(),
                    enter: 0,
                    leave: 0,
                    last: [0.0; 3],
                })
                .collect(),
            hover_key: None,
            pressed_key: None,
            hits: Vec::with_capacity(KEYS.len()),
            sway_to: [0.0; 2],
            sway_now: [0.0; 2],
            sway_at: None,
            chrome: vec![None; UNITS.len()],
            glows: Vec::new(),
            glow_task: None,
            bake: None,
            bake_seen: None,
            bake_task: None,
            lens,
            lens_labels,
            power,
            feed: LensFeed::default(),
            _globals: [
                cx.observe_global::<EndfieldTokens>(|_, cx| cx.notify()),
                cx.observe_global::<Lang>(|_, cx| cx.notify()),
                cx.observe_global::<FxTier>(|_, cx| cx.notify()),
                cx.observe_global::<EndfieldFonts>(|_, cx| cx.notify()),
                cx.observe_global::<CorePilotGlobal>(|_, cx| cx.notify()),
                // The bake leaves every window's atlas with the hub (LD5).
                cx.on_release(|hub, cx| {
                    if let Some((_, image)) = hub.bake.take() {
                        cx.drop_image(image, None);
                    }
                }),
            ],
        };
        view.refresh_power_plan(window, cx);
        view
    }

    /// Decode the glows off the UI thread once; called on dark frames only (W2).
    fn request_glows(&mut self, cx: &mut Context<Self>) {
        if self.glow_task.is_some() {
            return;
        }
        let decode = cx
            .background_executor()
            .spawn(async { GLOWS.iter().map(tinted_glow).collect::<Vec<_>>() });
        self.glow_task = Some(cx.spawn(async move |this, cx| {
            let glows = decode.await;
            let _ = this.update(cx, |view, cx| {
                view.glows = glows;
                cx.notify();
            });
        }));
    }

    /// Replay the deploy timeline whenever returning to ORBITAL.
    pub fn trigger_deploy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.deploy_seq = self.deploy_seq.wrapping_add(1);
        // The line starts over with the deploy (L4); the lens follows the notify below.
        self.lens.update(cx, |lens, _| lens.reset_line());
        self.sync_runtime_flags(cx);
        self.refresh_power_plan(window, cx);
        cx.notify();
    }

    /// What the lens view draws, as of the last render (52-hub-line.md LC2).
    pub(super) fn lens_feed(&self) -> &LensFeed {
        &self.feed
    }

    /// Pointer over or off the click target of module `kind` on the lens (R4, R6).
    pub(super) fn hover_prism(&mut self, kind: FocusPrism, hovered: bool, cx: &mut Context<Self>) {
        if hover_slot(&mut self.hovered_prism, kind, hovered) {
            cx.notify();
        }
    }

    /// Re-sync cached runtime flags (`osd_enabled`, `update_available`, `gpu_oc_blocked`)
    /// on discrete `CoreEvent` notifications instead of cloning `SessionState`/`OsdConfig` per frame.
    pub(crate) fn sync_runtime_flags(&mut self, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let session = rt.session_state();
        let osd_enabled = rt.osd_config().enabled;
        let update_available = session.latest_update.as_ref().is_some_and(|u| u.available);
        let gpu_oc_blocked = session.gpu_oc_block.is_some();
        if self.osd_enabled != osd_enabled
            || self.update_available != update_available
            || self.gpu_oc_blocked != gpu_oc_blocked
        {
            self.osd_enabled = osd_enabled;
            self.update_available = update_available;
            self.gpu_oc_blocked = gpu_oc_blocked;
            cx.notify();
        }
    }

    /// Load the active Windows power plan off-UI-thread via `rt.spawn_bg` (never blocks GPUI).
    pub(crate) fn refresh_power_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.power_plan_applying {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(win_util::get_power_plan()).await;
            let _ = this.update_in(cx, |view, _, cx| {
                if !view.power_plan_applying {
                    if let Ok(Ok(plan)) = res {
                        if view.power_plan.as_deref() != Some(plan.as_str()) {
                            view.power_plan = Some(plan);
                            cx.notify();
                        }
                    }
                }
            });
        });
        self._power_plan_task = Some(task);
    }

    /// Switch Windows power plan off-UI-thread with optimistic UI update and honest error re-sync.
    fn switch_power_plan(
        &mut self,
        plan: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.power_plan_applying || self.power_plan.as_deref() == Some(plan) {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let rt = CorePilotGlobal::runtime(cx);
        self.power_plan = Some(plan.to_string());
        self.power_plan_applying = true;
        cx.notify();

        let plan_s = plan.to_string();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    match win_util::set_power_plan(plan_s).await {
                        Ok(()) => Ok(()),
                        Err(err) => {
                            let actual = win_util::get_power_plan().await.ok();
                            Err((err.to_string(), actual))
                        }
                    }
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                view.power_plan_applying = false;
                match res {
                    Ok(Ok(())) => {
                        view.power_plan = Some(plan.to_string());
                    }
                    Ok(Err((err, actual))) => {
                        view.power_plan = actual;
                        window.push_notification(
                            Notification::error(err).title(tf(
                                lang,
                                "电源计划切换失败",
                                "Power Plan Switch Failed",
                            )),
                            cx,
                        );
                    }
                    Err(join_err) => {
                        view.power_plan = None;
                        window.push_notification(
                            Notification::error(join_err.to_string()).title(tf(
                                lang,
                                "电源计划切换失败",
                                "Power Plan Switch Failed",
                            )),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        });
        self._power_plan_task = Some(task);
    }

    /// Close the power confirm overlay if currently open (`Esc` handling).
    pub fn dismiss_power_confirm(&mut self, cx: &mut Context<Self>) -> bool {
        if self.power_confirm_open {
            self.power_confirm_open = false;
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Close the power overlay and play the retract; `action` runs when the retract clock reaches
    /// 0.333 s (O7), on a timer so it does not wait for a frame.
    fn begin_retract(&mut self, action: RetractAction, window: &mut Window, cx: &mut Context<Self>) {
        self.retract = Some(self.retract.map_or(1, |seq| seq.wrapping_add(1)));
        self.power_confirm_open = false;
        cx.notify();
        let delay = if motion::motion_on(cx) { dur::DISMISS } else { 0 };
        self._retract_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = this.update_in(cx, |_, window, cx| match action {
                // The shell's `on_window_closed` notes the tray exit.
                RetractAction::Tray => {
                    CorePilotGlobal::close_update_modal(cx);
                    window.remove_window();
                }
                RetractAction::Quit => {
                    CorePilotGlobal::runtime(cx).shutdown();
                    cx.quit();
                }
            });
        }));
    }

    /// Requantize the telemetry targets when the sampler published a new snapshot; between
    /// snapshots a frame reads nothing (O8: generation-gated).
    fn sync_telemetry(&mut self) {
        let gen = (
            corepilot_core::sampler::metrics_generation(),
            corepilot_core::sampler::sensors_generation(),
        );
        if self.tel_gen == Some(gen) {
            return;
        }
        let last = self.tel_gen.replace(gen);
        // Sensor ticks and CPU samples are independent. Never reallocate the
        // per-core array just because a clock or temperature reading changed.
        if last.map(|g| g.0) != Some(gen.0) {
            let metrics = corepilot_core::sampler::metrics_snapshot();
            let load = metrics.cpu_overall;
            if !load.is_finite() || !self.q_cpu_pct.is_finite() || (load - self.q_cpu_pct).abs() >= 1.5 {
                self.q_cpu_pct = if load.is_finite() { load.clamp(0., 100.).round() } else { f32::NAN };
            }
            let memory = if metrics.mem_total > 0 {
                (metrics.mem_used as f64 / metrics.mem_total as f64 * 100.0).clamp(0., 100.) as f32
            } else {
                0.0
            };
            if (memory - self.q_mem_pct).abs() >= 1.5 {
                self.q_mem_pct = memory.round();
            }
            self.core_loads = metrics.per_core.iter()
                .map(|v| if v.is_finite() { (v / 100.).clamp(0., 1.) } else { 0. })
                .collect();
        }
        if last.map(|g| g.1) != Some(gen.1) {
            let sensors = corepilot_core::sampler::sensors_snapshot();
            let load = |v: f32| v.clamp(0., 100.);
            self.q_gpu_pct = deadband(self.q_gpu_pct, sensors.gpu_pct.filter(|v| v.is_finite()).map(load), 1.5);
            self.q_disk_pct = deadband(self.q_disk_pct, sensors.disk_pct.filter(|v| v.is_finite()).map(load), 1.5);
            self.q_cpu_temp = deadband(self.q_cpu_temp, sensors.cpu_temp, 1.0);
            self.q_gpu_temp = deadband(self.q_gpu_temp, sensors.gpu_temp, 1.0);
            self.q_cpu_power = deadband(self.q_cpu_power, sensors.cpu_power, 1.0);
        }
    }

    fn trigger_export_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting_logs {
            return;
        }
        self.exporting_logs = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let folder = format!("CorePilot_Debug_{}", Local::now().format("%Y_%m_%d_%H%M%S"));
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    corepilot_core::debug_log::export_debug_logs(folder)
                        .await
                        .map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|join_err| Err(join_err.to_string()));
            let _ = this.update_in(cx, |view, window, cx| {
                view.exporting_logs = false;
                match res {
                    Ok(path) => {
                        window.push_notification(
                            Notification::success(path).title(tf(
                                lang,
                                "诊断日志已导出",
                                "Debug Logs Exported",
                            )),
                            cx,
                        );
                    }
                    Err(err) => {
                        window.push_notification(
                            Notification::error(err).title(tf(
                                lang,
                                "日志导出失败",
                                "Log Export Failed",
                            )),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        });
        self._export_task = Some(task);
    }

    fn trigger_quick_ram_clean(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_ram_busy {
            return;
        }
        self.quick_ram_busy = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async {
                    let before = win_util::get_memory_detail().ok();
                    let ws = win_util::free_working_sets().await;
                    let sb = win_util::purge_standby().await;
                    let after = win_util::get_memory_detail().ok();
                    (before, after, ws.is_ok(), sb.is_ok())
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                view.quick_ram_busy = false;
                if let Ok((before, after, ws_ok, sb_ok)) = res {
                    // An unread memory figure shows "—", never 0 (G5).
                    let freed_mb = match (before, after) {
                        (Some(b), Some(a)) => format!(
                            "{:.0}",
                            a.avail.saturating_sub(b.avail) as f64 / (1024.0 * 1024.0)
                        ),
                        _ => "—".to_string(),
                    };
                    if ws_ok || sb_ok {
                        let msg = if lang.is_en() {
                            format!("Reclaimed ~{freed_mb} MB available RAM")
                        } else {
                            format!("已释放约 {freed_mb} MB 可用内存")
                        };
                        window.push_notification(
                            Notification::success(msg)
                                .title(tf(lang, "内存整理完成", "Memory Trimmed")),
                            cx,
                        );
                    } else {
                        window.push_notification(
                            Notification::error(tf(
                                lang,
                                "请确认以管理员权限运行",
                                "Elevation required for memory trim",
                            ))
                            .title(tf(lang, "内存整理失败", "Memory Trim Failed")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        });
        self._quick_ram_task = Some(task);
    }

    /// Key whose hit polygon contains window point `pos` (W3).
    fn hit_key(&self, pos: Point<Pixels>) -> Option<usize> {
        let o = self.stage_bounds.get().origin;
        let local = point(pos.x - o.x, pos.y - o.y);
        let p = [f32::from(local.x), f32::from(local.y)];
        // The box first: this runs on every pointer message, and a polygon has up to 90 corners.
        self.hits.iter().position(|h| h.bounds.contains(&local) && inside(&h.poly, p))
    }

    /// Move the pointer hover to `next`; returns true when it changed.
    fn set_hover(&mut self, next: Option<usize>) -> bool {
        if self.hover_key == next {
            return false;
        }
        if let Some(k) = self.hover_key.and_then(|i| self.keys.get_mut(i)) {
            k.leave = k.leave.wrapping_add(1);
        }
        if let Some(k) = next.and_then(|i| self.keys.get_mut(i)) {
            k.enter = k.enter.wrapping_add(1);
        }
        self.hover_key = next;
        true
    }

    /// Retarget the sway follow (W5); returns true when the target changed. The follow keeps its
    /// current angles, so a pointer in motion is tracked without the ease restarting.
    fn aim_sway(&mut self, target: [f32; 2]) -> bool {
        // A target closer than this to the one in flight would move no layer by a device pixel
        // (the largest shift is about 14 design px per degree), so it is not worth a frame.
        // The rest pose is always taken: the follow has to be able to end exactly on 0, 0.
        let near = |a: f32, b: f32| (a - b).abs() < SWAY_DEADBAND;
        if self.sway_to == target
            || (target != [0.0; 2] && near(self.sway_to[0], target[0]) && near(self.sway_to[1], target[1]))
        {
            return false;
        }
        self.sway_to = target;
        true
    }

    /// Pointer move over the stage: the key under it (W3).
    fn pointer_moved(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if self.set_hover(self.hit_key(pos)) {
            cx.notify();
        }
    }

    /// Pointer move anywhere in the window: sway target from its place over the stage (W5).
    fn aim_pointer(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let b = self.stage_bounds.get();
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if !motion::motion_on(cx) || w < 1.0 || h < 1.0 {
            return;
        }
        let x = (f32::from(pos.x - b.origin.x) / w * 2.0 - 1.0).clamp(-1.0, 1.0);
        let y = (1.0 - f32::from(pos.y - b.origin.y) / h * 2.0).clamp(-1.0, 1.0);
        if self.aim_sway([
            SWAY_YAW_MAX * hermite(&SWAY_YAW_CURVE, x),
            SWAY_PITCH_MAX * hermite(&SWAY_PITCH_CURVE, y),
        ]) {
            // From rest the follow starts at the move itself, so the next frame already moves.
            self.sway_at.get_or_insert(cx.background_executor().now());
            cx.notify();
        }
    }

    /// Pointer left the stage or went under an overlay: no key is under it.
    fn pointer_left_stage(&mut self, cx: &mut Context<Self>) {
        if self.set_hover(None) {
            cx.notify();
        }
    }

    /// Pointer left the window: no key, sway target 0, 0 (W5).
    fn pointer_left(&mut self, cx: &mut Context<Self>) {
        if self.set_hover(None) | self.aim_sway([0.0; 2]) {
            if self.sway_now != self.sway_to {
                self.sway_at.get_or_insert(cx.background_executor().now());
            }
            cx.notify();
        }
    }

    /// Button down over the hit box of key `i` (W3). The first key target to see it gives focus to
    /// the key whose polygon holds the pointer and keeps focus where it is outside every polygon:
    /// a bounding-box corner never takes focus.
    fn press(&mut self, i: usize, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let hit = self.hit_key(pos);
        if !window.default_prevented() {
            if let Some(k) = hit.and_then(|j| self.keys.get(j)) {
                window.focus(&k.focus, cx);
            }
            window.prevent_default();
        }
        if hit == Some(i) && self.pressed_key != Some(i) {
            self.pressed_key = Some(i);
            cx.notify();
        }
    }

    /// Button up; `over` when it happened over the key's hit box. A release still over the key
    /// restarts its hover (W3).
    fn release(&mut self, i: usize, over: bool, cx: &mut Context<Self>) {
        if self.pressed_key != Some(i) {
            return;
        }
        self.pressed_key = None;
        if over && self.hover_key == Some(i) {
            if let Some(k) = self.keys.get_mut(i) {
                k.enter = k.enter.wrapping_add(1);
            }
        }
        cx.notify();
    }

    /// Click or keyboard activation of key `i`: its handler, navigation after its launch vector
    /// (W3).
    fn activate(
        &mut self,
        i: usize,
        event: &ClickEvent,
        launch: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event
            .mouse_position()
            .is_some_and(|p| self.hit_key(p) != Some(i))
        {
            return;
        }
        let Some(action) = KEYS.get(i).and_then(|k| key_action(k.id)) else {
            return;
        };
        // The click runs before the key's own mouse-up (bubble listeners go last-registered
        // first) and stops it below: release here, or the key stays pressed with no hover.
        self.release(i, true, cx);
        cx.stop_propagation();
        match action {
            KeyAction::Nav(target) => {
                if let Some(v) = launch {
                    CorePilotGlobal::set_launch_vector(cx, v);
                }
                CorePilotGlobal::navigate(cx, target);
            }
            KeyAction::Update => {
                CorePilotGlobal::open_update_modal(cx);
                window.refresh();
            }
            KeyAction::Logs => self.trigger_export_logs(window, cx),
            KeyAction::Ram => self.trigger_quick_ram_clean(window, cx),
            KeyAction::Osd => {
                CorePilotGlobal::runtime(cx).toggle_osd_enabled();
                self.osd_enabled = !self.osd_enabled;
                cx.notify();
            }
            KeyAction::Power => {
                self.power_confirm_open = true;
                cx.notify();
            }
        }
    }

    /// Current (yaw, pitch): follows the target with time constant `SWAY_TAU`, by elapsed time so
    /// the path is the same at any frame rate (W5).
    fn sway_angles(&mut self, window: &mut Window, cx: &mut Context<Self>) -> [f32; 2] {
        if !motion::motion_on(cx) {
            self.sway_at = None;
            return [0.0; 2];
        }
        if self.sway_now == self.sway_to {
            self.sway_at = None;
            return self.sway_now;
        }
        let now = cx.background_executor().now();
        // A step with no stamp only starts the clock: a stale one would jump the camera.
        let dt = self.sway_at.map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32());
        self.sway_at = Some(now);
        let k = 1.0 - (-dt / SWAY_TAU).exp();
        self.sway_now = [0, 1].map(|i| self.sway_now[i] + (self.sway_to[i] - self.sway_now[i]) * k);
        if (0..2).all(|i| (self.sway_to[i] - self.sway_now[i]).abs() < SWAY_SETTLE) {
            self.sway_now = self.sway_to;
            self.sway_at = None;
        } else {
            window.request_animation_frame();
        }
        self.sway_now
    }

    /// Lift, content lift and blink of a Left/Tile key (W3).
    fn hover_values(
        &mut self,
        i: usize,
        hovered: bool,
        pressed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [f32; 3] {
        let (Some(key), Some(state)) = (KEYS.get(i), self.keys.get_mut(i)) else {
            return [0.0; 3];
        };
        let id = ElementId::from(key.id);
        let values = if pressed {
            [0.0; 3]
        } else if hovered {
            let h = motion::clock((id, "hov"), state.enter, ms(HOVER_SPAN), window, cx);
            [
                lerp_keys(&HOVER_KEY_LIFT, h),
                lerp_keys(&HOVER_CONTENT_LIFT, h),
                lerp_keys(&HOVER_BLINK, h),
            ]
        } else if state.leave > 0 {
            let r = motion::clock((id, "rel"), state.leave, ms(HOVER_RELEASE), window, cx);
            let k = (1.0 - r / HOVER_RELEASE).max(0.0);
            return state.last.map(|v| v * k);
        } else {
            [0.0; 3]
        };
        state.last = values;
        values
    }

    /// Colour state, lift, focus and mark of key `i` this frame (W2, W3).
    fn key_look(
        &mut self,
        i: usize,
        key: &Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> UnitLook {
        let hovered = self.hover_key == Some(i);
        let pressed = self.pressed_key == Some(i);
        let focus = window.last_input_was_keyboard()
            && self.keys.get(i).is_some_and(|k| k.focus.is_focused(window));
        let mark = match key.id {
            "orb-rt-update" => self.update_available,
            "orb-rt-gpu" => self.gpu_oc_blocked,
            _ => false,
        };
        let mut look = UnitLook {
            focus,
            mark,
            ..UnitLook::PLAIN
        };
        let id = ElementId::from(key.id);
        match key.kind {
            KeyKind::Left | KeyKind::Tile => {
                let [lift, content, blink] = self.hover_values(i, hovered, pressed, window, cx);
                look.look = Look::Blink(blink);
                look.lift = key.lift.map(|v| v * lift);
                look.content = key.lift.map(|v| v * content);
            }
            KeyKind::Top => {
                let t = motion::toward((id.clone(), "hov"), hovered, ms(HOVER_TOP), window, cx);
                let busy = match key.id {
                    "orb-util-logs" => self.exporting_logs,
                    "orb-util-ram" => self.quick_ram_busy,
                    _ => false,
                };
                let latched = key.id == "orb-util-osd" && self.osd_enabled;
                let on = busy || latched;
                let hold = motion::toward((id.clone(), "hold"), on, dur::HOVER_COLOR, window, cx);
                let dim = motion::toward((id, "dim"), busy, dur::HOVER_COLOR, window, cx);
                look.look = Look::Top { t, hold, dim };
            }
            KeyKind::Blade | KeyKind::Quit => {
                let t = motion::toward((id.clone(), "hov"), hovered, LIT_MS, window, cx);
                let ease = if pressed { dur::PRESS } else { dur::HOVER_COLOR };
                let press = motion::toward((id, "press"), pressed, ease, window, cx);
                look.look = Look::Lit {
                    t,
                    press,
                    all: key.kind == KeyKind::Quit,
                };
            }
        }
        look
    }

    /// Tooltip of a Top key with its busy / on-off variant (R2#1–3).
    fn top_tooltip(&self, id: &str, lang: Lang) -> Option<&'static str> {
        Some(match id {
            "orb-util-logs" if self.exporting_logs => tf(lang, "导出中…", "EXPORTING…"),
            "orb-util-logs" => tf(lang, "日志导出", "LOGS"),
            "orb-util-ram" if self.quick_ram_busy => tf(lang, "清理中…", "TRIMMING…"),
            "orb-util-ram" => tf(lang, "释放内存", "TRIM RAM"),
            "orb-util-osd" if self.osd_enabled => tf(lang, "OSD 开", "OSD ON"),
            "orb-util-osd" => tf(lang, "OSD 关", "OSD OFF"),
            _ => return None,
        })
    }

    /// Chrome elements in paint order (W2): runs of unit layers split at the glow images, then the
    /// key labels and `wordmark`; at rest with the bake of that rest state ready, the one baked
    /// image instead of the runs (52-hub-line.md LD4). Also refreshes the key hit polygons.
    fn build_chrome(
        &mut self,
        f: Frame,
        ef: &'static Ef,
        lang: Lang,
        wordmark: LabelPaint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let poses: Vec<(Pose, f32)> = UNITS
            .iter()
            .map(|u| unit_pose(u, f.s, f.r, f.hub))
            .collect();
        let mut looks = vec![UnitLook::PLAIN; UNITS.len()];
        let mut labels = Vec::with_capacity(KEYS.len() + 1);
        self.hits.clear();
        for (i, key) in KEYS.iter().enumerate() {
            let look = self.key_look(i, key, window, cx);
            let (pose, alpha) = poses.get(key.unit).copied().unwrap_or((Pose::REST, 0.0));
            self.hits.push(KeyHit::new(key, pose, &f));
            if let Some(label) = key.label.and_then(|l| LABELS.get(l)) {
                labels.push(label_paint(label, look, pose, alpha, lang, &f));
            }
            if let Some(slot) = looks.get_mut(key.unit) {
                *slot = look;
            }
        }
        labels.push(wordmark);

        // Baked (LD4): this rest state's bake is ready, so it stands in for every unit run.
        let key = self.bake_key(&f, ef, &looks);
        let baked = self
            .bake
            .as_ref()
            .filter(|(baked, _)| key.as_ref() == Some(baked))
            .map(|(baked, image)| (Arc::clone(image), baked.size));
        if let Some((image, size)) = baked {
            self.bake_seen = key;
            return vec![
                bake_canvas(image, size),
                chrome_canvas(Chrome {
                    ef,
                    frame: f,
                    units: Vec::new(),
                    labels,
                }),
            ];
        }

        let mut out = Vec::new();
        let mut run = Vec::new();
        for (u, (unit, (&(pose, alpha), &look))) in UNITS
            .iter()
            .zip(poses.iter().zip(&looks))
            .enumerate()
        {
            let glows = unit_glows(unit);
            if !glows.is_empty() {
                if !run.is_empty() {
                    out.push(chrome_canvas(Chrome {
                        ef,
                        frame: f,
                        units: std::mem::take(&mut run),
                        labels: Vec::new(),
                    }));
                }
                // Light mode paints no glows (W2).
                let sources = self.glows.iter().skip(unit.glows.0 as usize);
                for (glow, src) in glows.iter().zip(sources).filter(|_| ef.dark) {
                    let a = glow.alpha * alpha;
                    if let Some(src) = src.as_ref().filter(|_| a > 0.0) {
                        let d = f.shift(glow.sway);
                        let b = poly_bounds(corners(glow.bbox).map(|p| f.place(pose, p, [0.0; 2], d)));
                        out.push(
                            img(Arc::clone(src))
                                .absolute()
                                .left(b.origin.x)
                                .top(b.origin.y)
                                .w(b.size.width)
                                .h(b.size.height)
                                .object_fit(ObjectFit::Fill)
                                .opacity(a)
                                .into_any_element(),
                        );
                    }
                }
            }
            if alpha <= 0.0 || unit_layers(unit).is_empty() {
                continue;
            }
            let paths = match self.chrome.get(u) {
                Some(Some(cached)) if cached.stage == f.stage => Arc::clone(cached),
                _ => {
                    let built = Arc::new(UnitPaths::build(unit, f.stage));
                    if let Some(slot) = self.chrome.get_mut(u) {
                        *slot = Some(Arc::clone(&built));
                    }
                    built
                }
            };
            let raised = [look.lift[0] + look.content[0], look.lift[1] + look.content[1]];
            run.push(UnitFrame {
                unit: u,
                paths,
                alpha,
                look,
                body: pose.on_stage(f.stage, look.lift),
                icon: pose.on_stage(f.stage, raised),
            });
        }
        out.push(chrome_canvas(Chrome {
            ef,
            frame: f,
            units: run,
            labels,
        }));
        // A bake starts on the second consecutive render of one rest state, and never while
        // something moves (LD4, LD5).
        match key {
            Some(k) => {
                if self.bake_seen.as_ref() == Some(&k) && self.bake_task.is_none() {
                    let job = self.bake_job(&k, f, ef, &poses);
                    self.start_bake(k.clone(), job, cx);
                }
                self.bake_seen = Some(k);
            }
            None => self.bake_seen = None,
        }
        out
    }

    /// Everything the pixels of the chrome at rest depend on (52-hub-line.md LD2), or `None`
    /// while the chrome may move or cannot be baked: the bake is switched off, the deploy has not
    /// finished or a retract runs, the camera is swayed or a key is under the pointer, the stage
    /// is not measured or too large, or the dark palette's glows are not decoded yet.
    fn bake_key(&self, f: &Frame, ef: &Ef, looks: &[UnitLook]) -> Option<BakeKey> {
        if no_bake() || !(f.s >= DEPLOY_END && f.r.is_none()) {
            return None;
        }
        // Only the one true rest state is baked: no sway, no key under the pointer. A bake is a
        // full-stage texture (13 MB at the default window, 32 MB maximised on a 4K display) and
        // putting a new one on the GPU holds the UI thread for tens of milliseconds. Keyed on
        // sway, every place the pointer came to rest got its own: each pause over the hub ended
        // in one such hitch, in the middle of the lens line's animation. With the pointer over
        // the hub the chrome is drawn as vectors (1 to 2 ms a frame), and the single bake is
        // there again whenever the pointer has left.
        if f.sway != [0.0; 2] || self.hover_key.is_some() || self.pressed_key.is_some() {
            return None;
        }
        let b = self.stage_bounds.get();
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let size = (w > 0.0 && h > 0.0)
            .then(|| hub_bake::bake_size([w, h], f.dpr))
            .flatten()?;
        if ef.dark && self.glows.len() != GLOWS.len() {
            return None;
        }
        Some(BakeKey {
            stage: f.stage,
            dpr: f.dpr,
            origin: [f32::from(b.origin.x), f32::from(b.origin.y)],
            size,
            dark: ef.dark,
            hub: f.hub,
            sway: f.sway,
            looks: looks.to_vec(),
        })
    }

    /// The chrome of rest state `key` as shapes in bake px (52-hub-line.md LD3): per unit, in
    /// `UNITS` order as `build_chrome` walks them, its glows (dark palette only), then its layers,
    /// exactly what the vector painter shows.
    fn bake_job(&self, key: &BakeKey, f: Frame, ef: &'static Ef, poses: &[(Pose, f32)]) -> BakeJob {
        let mut items = Vec::new();
        for (unit, (&(pose, alpha), look)) in UNITS.iter().zip(poses.iter().zip(&key.looks)) {
            if ef.dark {
                let sources = self.glows.iter().skip(unit.glows.0 as usize);
                for (glow, src) in unit_glows(unit).iter().zip(sources) {
                    let a = glow.alpha * alpha;
                    let Some(src) = src.as_ref().filter(|_| a > 0.0) else {
                        continue;
                    };
                    let d = f.shift(glow.sway);
                    let b = poly_bounds(corners(glow.bbox).map(|p| f.place(pose, p, [0.0; 2], d)));
                    let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
                    let (x1, y1) = (x0 + f32::from(b.size.width), y0 + f32::from(b.size.height));
                    // GPUI snaps an image to device pixels.
                    let at = |q: [f32; 2]| bake_px(q, key.origin, f.dpr).map(f32::round);
                    let ([left, top], [right, bottom]) = (at([x0, y0]), at([x1, y1]));
                    items.push(BakeItem::Glow {
                        image: Arc::clone(src),
                        rect: [left, top, right, bottom],
                        alpha: a,
                    });
                }
            }
            if alpha > 0.0 {
                let lens = unit.name == LENS;
                let raised = [look.lift[0] + look.content[0], look.lift[1] + look.content[1]];
                let body = pose.on_stage(f.stage, look.lift);
                let icon = pose.on_stage(f.stage, raised);
                for layer in unit_layers(unit) {
                    let Some(color) = layer_color(layer, lens, look, alpha, ef).filter(|c| c.a > 0.0)
                    else {
                        continue;
                    };
                    let m = if layer.role == Role::Icon { icon } else { body };
                    let rgba = color.to_rgb();
                    items.push(BakeItem::Fill {
                        rings: bake_rings(
                            layer,
                            |p| m.apply(f.stage.px(p)),
                            f.shift(layer.sway),
                            key.origin,
                            f.dpr,
                        ),
                        rgba: [rgba.r, rgba.g, rgba.b, rgba.a],
                    });
                }
            }
        }
        BakeJob {
            size: key.size,
            items,
        }
    }

    /// Rasterise `job` on a background thread and, if the chrome still rests in state `key` when
    /// it is done, paint it from then on (52-hub-line.md LD5). The one notify answers the job.
    fn start_bake(&mut self, key: BakeKey, job: BakeJob, cx: &mut Context<Self>) {
        let made = cx.background_executor().spawn(async move {
            let start = Instant::now();
            let image = hub_bake::rasterize(&job).and_then(|bgra| hub_bake::image(bgra, job.size));
            (image, start.elapsed())
        });
        self.bake_task = Some(cx.spawn(async move |this, cx| {
            let (image, took) = made.await;
            let _ = this.update(cx, |hub, cx| {
                hub.bake_task = None;
                // The chrome moved on while the job ran: its pixels are not wanted.
                let Some(image) = image.filter(|_| hub.bake_seen.as_ref() == Some(&key)) else {
                    return;
                };
                let [width, height] = key.size;
                let ms = took.as_millis() as u64;
                tracing::info!(width, height, ms, "hub chrome baked");
                if let Some((_, old)) = hub.bake.replace((key, image)) {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        }));
    }

    /// One transparent hit `div` per key over the bounding box of its hit polygon (W3).
    fn key_targets(&self, lang: Lang, s: f32, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        KEYS.iter()
            .zip(self.hits.iter().zip(&self.keys))
            .enumerate()
            .map(|(i, (key, (hit, state)))| {
                let b = hit.bounds;
                let launch = matches!(key.kind, KeyKind::Left | KeyKind::Tile | KeyKind::Blade)
                    .then(|| launch_vector(key, s));
                div()
                    .id(key.id)
                    .absolute()
                    .left(b.origin.x)
                    .top(b.origin.y)
                    .w(b.size.width)
                    .h(b.size.height)
                    .track_focus(&state.focus)
                    .when(self.hover_key == Some(i), |d| d.cursor(CursorStyle::PointingHand))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            this.press(i, e.position, window, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.release(i, true, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.release(i, false, cx)),
                    )
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        this.activate(i, e, launch, window, cx);
                    }))
                    .when_some(self.top_tooltip(key.id, lang), |d, text| {
                        d.tooltip(tooltip(text))
                    })
            })
            .collect()
    }
}

/// Shorten long marketing CPU strings (e.g. `"AMD Ryzen 9 9950X3D 16-Core Processor"` -> `"RYZEN 9 9950X3D"`).
pub(crate) fn compact_cpu_name(raw: &str) -> SharedString {
    let cleaned = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("16-Core Processor", "")
        .replace("12-Core Processor", "")
        .replace("8-Core Processor", "")
        .replace("Processor", "")
        .replace("CPU", "");
    let compact: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        SharedString::new_static("UNKNOWN CPU")
    } else if compact.len() > 26 {
        SharedString::from(compact.chars().take(26).collect::<String>().trim().to_ascii_uppercase())
    } else {
        SharedString::from(compact.to_ascii_uppercase())
    }
}

/// Columns and cell width of the per-core grid across `width` px (R3#5).
fn core_grid(cores: usize, width: f32) -> (usize, f32) {
    let cols = if cores <= 16 { cores } else { cores.div_ceil(2) }.max(1);
    (cols, (width - CELL_GAP * (cols - 1) as f32) / cols as f32)
}

/// Core-load block of the clock dock at stage scale `s` beside a clock column `clock_w` px wide:
/// `(columns, cell width, block width)`, or `None` when there are no cores (W6 Revision A). The
/// block is `CORE_BLOCK × s` wide while the column fits beside it; otherwise it narrows to the room
/// the column leaves, down to cells `MIN_CELL_W` wide.
fn core_block(cores: usize, s: f32, clock_w: f32) -> Option<(usize, f32, f32)> {
    if cores == 0 {
        return None;
    }
    let room = (CLOCK_DOCK[2] - CLOCK_GAP) * s - clock_w;
    let width = (CORE_BLOCK * s).min(room);
    let (cols, cell) = core_grid(cores, width);
    let narrowest = cols as f32 * MIN_CELL_W + CELL_GAP * (cols - 1) as f32;
    Some((cols, cell.max(MIN_CELL_W), width.max(narrowest)))
}

/// Scale of the title strip's text at stage scale `s` (W9 E2).
fn title_k(s: f32) -> f32 {
    (s / TITLE_REF_S).clamp(DOCK_TEXT_MIN, 1.0)
}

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

/// Width in px of `text` set in `style` at `size` px, as `ef_text` sets it (tabular digits,
/// spaced styles tracked).
fn text_width(
    fonts: &EndfieldFonts,
    style: EfText,
    text: SharedString,
    size: f32,
    window: &Window,
) -> f32 {
    let text = if style.is_spaced() { spaced(text.as_ref()) } else { text };
    let run = TextRun {
        len: text.len(),
        font: fonts.numeral_font(style.weight()),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(window.text_system().shape_line(text, px(size), &[run], None).width())
}

/// Single-slot hover bookkeeping; returns true when the slot changed.
fn hover_slot<T: Copy + PartialEq>(slot: &mut Option<T>, me: T, hovered: bool) -> bool {
    let next = if hovered {
        Some(me)
    } else if *slot == Some(me) {
        None
    } else {
        *slot
    };
    let changed = *slot != next;
    *slot = next;
    changed
}

/// What a key does when activated (W3: the handlers of today).
enum KeyAction {
    Nav(NavTarget),
    Update,
    Logs,
    Ram,
    Osd,
    Power,
}

fn key_action(id: &str) -> Option<KeyAction> {
    use KeyAction::Nav;
    Some(match id {
        "orb-left-cpu" => Nav(NavTarget::Hardware(HardwareUnit::CpuCores)),
        "orb-left-fans" => Nav(NavTarget::Hardware(HardwareUnit::ThermalFans)),
        "orb-left-osd" => Nav(NavTarget::Protocol(ProtocolSection::OsdTaskbar)),
        "orb-left-opt" => Nav(NavTarget::Protocol(ProtocolSection::Optimize)),
        "orb-rt-procs" => Nav(NavTarget::Nexus(NexusSection::Processes)),
        "orb-rt-perf" => Nav(NavTarget::Nexus(NexusSection::Overview)),
        "orb-rt-gpu" => Nav(NavTarget::Hardware(HardwareUnit::GpuEngine)),
        "orb-rt-smu" => Nav(NavTarget::Hardware(HardwareUnit::AmdSmu)),
        "orb-rt-reports" => Nav(NavTarget::Nexus(NexusSection::Reports)),
        "orb-rt-svc" => Nav(NavTarget::Nexus(NexusSection::StartupSvc)),
        "orb-rt-settings" => Nav(NavTarget::Protocol(ProtocolSection::Settings)),
        "orb-rt-update" => KeyAction::Update,
        "orb-blade-storage" => Nav(NavTarget::Storage {
            auto_scan_system: true,
        }),
        "orb-blade-nexus" => Nav(NavTarget::Nexus(NexusSection::Overview)),
        "orb-power-btn" => KeyAction::Power,
        "orb-util-logs" => KeyAction::Logs,
        "orb-util-ram" => KeyAction::Ram,
        "orb-util-osd" => KeyAction::Osd,
        _ => return None,
    })
}

/// Centre of the key's `hit_quad` minus the lens centre, px at stage scale `s` (W3).
fn launch_vector(key: &Key, s: f32) -> (f32, f32) {
    let c = key
        .hit_quad
        .iter()
        .fold([0.0; 2], |a, p| [a[0] + p[0] * 0.25, a[1] + p[1] * 0.25]);
    ((c[0] - LENS_CENTRE[0]) * s, (c[1] - LENS_CENTRE[1]) * s)
}

/// Embedded glow PNG named by `Glow::file` (W7).
fn glow_png(file: &str) -> &'static [u8] {
    match file {
        "watch/glow_b_0.png" => include_bytes!("../../assets/watch/glow_b_0.png").as_slice(),
        "watch/glow_b_1.png" => include_bytes!("../../assets/watch/glow_b_1.png").as_slice(),
        "watch/glow_l_0.png" => include_bytes!("../../assets/watch/glow_l_0.png").as_slice(),
        "watch/glow_r_0.png" => include_bytes!("../../assets/watch/glow_r_0.png").as_slice(),
        _ => &[],
    }
}

/// Glow `g` decoded to GPUI's BGRA with its `rgb` multiplied in (W2: the PNGs are white).
fn tinted_glow(g: &Glow) -> Option<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(glow_png(g.file), image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    let [tint_b, tint_g, tint_r] = [0, 8, 16].map(|shift| (g.rgb >> shift) & 0xFF);
    let times = |c: u8, t: u32| (u32::from(c) * t / 0xFF) as u8;
    for p in pixels.chunks_exact_mut(4) {
        let (r, gr, b) = (p[0], p[1], p[2]);
        p[0] = times(b, tint_b);
        p[1] = times(gr, tint_g);
        p[2] = times(r, tint_r);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

/// Dock text: the `style` token size times `k` = max(s, 0.75) (W6).
fn dock_text(style: EfText, text: impl Into<SharedString>, color: Hsla, k: f32, cx: &App) -> Div {
    ef_text(style, text, color, cx).text_size(px(style.size() * k))
}

/// Uniform map of the 1920 × 1080 design space, centred in the stage (W1).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Stage {
    ox: f32,
    oy: f32,
    s: f32,
}

impl Stage {
    fn new(w: f32, h: f32) -> Self {
        let s = (w / DESIGN_W).min(h / DESIGN_H);
        Self {
            ox: (w - DESIGN_W * s) * 0.5,
            oy: (h - DESIGN_H * s) * 0.5,
            s,
        }
    }

    /// Stage-local px of design point `p`.
    fn px(&self, p: [f32; 2]) -> [f32; 2] {
        [self.ox + p[0] * self.s, self.oy + p[1] * self.s]
    }
}

/// Stage size in a `viewport` with the shell chrome `inset` around the stage (W1). The chrome does
/// not change with the window size, so a frame at a new size maps the new stage at once.
fn stage_size(viewport: [f32; 2], inset: [f32; 2]) -> [f32; 2] {
    [0, 1].map(|i| (viewport[i] - inset[i]).max(MIN_STAGE[i]))
}

/// True when the chrome `measured` around the stage at prepaint differs from the `inset` the frame
/// was mapped with: the stage refits on the next frame.
fn refit(inset: [f32; 2], measured: [f32; 2]) -> bool {
    (0..2).any(|i| (inset[i] - measured[i]).abs() >= REFIT_PX)
}

/// Placement of one unit in design space: its deploy / retract motion (W4) under the whole-hub
/// approach (O6).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pose {
    /// In-plane rotation about the pivot, degrees.
    spin: f32,
    /// Uniform scale about the pivot.
    scale: f32,
    slide: [f32; 2],
    /// Whole-hub (x, y) scale about the pivot.
    hub: [f32; 2],
}

impl Pose {
    const REST: Self = Self {
        spin: 0.0,
        scale: 1.0,
        slide: [0.0; 2],
        hub: [1.0; 2],
    };

    /// Linear part about the pivot, row-major: spin in the foreshortened menu plane, scale, then
    /// the whole-hub scale.
    fn linear(&self) -> [f32; 4] {
        let (sin, cos) = self.spin.to_radians().sin_cos();
        let [hx, hy] = self.hub.map(|h| h * self.scale);
        [hx * cos, -hx * sin / PLANE, hy * sin * PLANE, hy * cos]
    }

    /// Design point `p`, displaced by `off` design px, under this pose.
    fn apply(&self, p: [f32; 2], off: [f32; 2]) -> [f32; 2] {
        let m = self.linear();
        let (x, y) = (p[0] - PIVOT[0], p[1] - PIVOT[1]);
        [
            PIVOT[0] + m[0] * x + m[1] * y + (self.slide[0] + off[0]) * self.hub[0],
            PIVOT[1] + m[2] * x + m[3] * y + (self.slide[1] + off[1]) * self.hub[1],
        ]
    }

    /// This pose with `off` as a map of rest stage px `stage.px(p)` to `stage.px(apply(p, off))`,
    /// so cached rest paths are posed without rebuilding them (W2 caching).
    fn on_stage(&self, stage: Stage, off: [f32; 2]) -> Affine {
        let m = self.linear();
        let c = stage.px(PIVOT);
        let d = [0, 1].map(|i| (self.slide[i] + off[i]) * self.hub[i] * stage.s);
        Affine {
            m,
            t: [
                c[0] - m[0] * c[0] - m[1] * c[1] + d[0],
                c[1] - m[2] * c[0] - m[3] * c[1] + d[1],
            ],
        }
    }
}

/// Affine map of stage-local px: row-major linear part `m`, then translation `t`.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Affine {
    m: [f32; 4],
    t: [f32; 2],
}

impl Affine {
    fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        [
            self.m[0] * p[0] + self.m[1] * p[1] + self.t[0],
            self.m[2] * p[0] + self.m[3] * p[1] + self.t[1],
        ]
    }
}

/// Inputs every chrome painter shares for one frame.
#[derive(Clone, Copy, Debug)]
struct Frame {
    stage: Stage,
    /// Deploy and retract clocks, seconds.
    s: f32,
    r: Option<f32>,
    hub: [f32; 2],
    /// Camera (yaw, pitch), degrees.
    sway: [f32; 2],
    /// Device pixels per logical pixel.
    dpr: f32,
}

impl Frame {
    /// Shift of a layer, glow or label with `sway` coefficients, rounded to device px (W5).
    fn shift(&self, k: [f32; 4]) -> [f32; 2] {
        let round = |v: f32| (v * self.stage.s * self.dpr).round() / self.dpr;
        [
            round(k[0] * self.sway[0] + k[2] * self.sway[1]),
            round(k[1] * self.sway[0] + k[3] * self.sway[1]),
        ]
    }

    /// Stage-local px of design point `p` under `pose`, displaced by `off` design px, moved `d` px.
    fn place(&self, pose: Pose, p: [f32; 2], off: [f32; 2], d: [f32; 2]) -> [f32; 2] {
        let q = self.stage.px(pose.apply(p, off));
        [q[0] + d[0], q[1] + d[1]]
    }
}

/// How a unit's layers are coloured this frame (W3).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Plain,
    /// Left and Tile keys: hover blink amount.
    Blink(f32),
    /// Top keys: hover amount, underline held hot (busy or latched), icon dimmed (busy).
    Top { t: f32, hold: f32, dim: f32 },
    /// Blade (`all` false) and Quit (`all` true): hover amount, press amount.
    Lit { t: f32, press: f32, all: bool },
}

/// Key state of one unit: colours, hover lift (design px), keyboard focus and pending mark.
#[derive(Clone, Copy, PartialEq, Debug)]
struct UnitLook {
    look: Look,
    lift: [f32; 2],
    content: [f32; 2],
    focus: bool,
    mark: bool,
}

impl UnitLook {
    const PLAIN: Self = Self {
        look: Look::Plain,
        lift: [0.0; 2],
        content: [0.0; 2],
        focus: false,
        mark: false,
    };
}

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

/// True when `COREPILOT_NO_BAKE` is set: a diagnostic switch that keeps the vector painter for
/// the chrome at rest (52-hub-line.md LD2). Read once.
fn no_bake() -> bool {
    static NO_BAKE: OnceLock<bool> = OnceLock::new();
    *NO_BAKE.get_or_init(|| std::env::var_os("COREPILOT_NO_BAKE").is_some())
}

/// Stage-local px `q` in bake px: device px from the bake's top-left corner, which is the
/// device pixel nearest to the stage's corner `origin` (window px) (LD3).
fn bake_px(q: [f32; 2], origin: [f32; 2], dpr: f32) -> [f32; 2] {
    [0, 1].map(|i| (origin[i] + q[i]) * dpr - (origin[i] * dpr).round())
}

/// Every ring of `layer` in bake px (LD3): each vertex `v` placed by `map(design(v))` in
/// stage-local px, moved `shift` px, then taken to bake px from the stage corner `origin`.
fn bake_rings(
    layer: &Layer,
    map: impl Fn([f32; 2]) -> [f32; 2],
    shift: [f32; 2],
    origin: [f32; 2],
    dpr: f32,
) -> Vec<Vec<[f32; 2]>> {
    (layer.first_ring..layer.first_ring + u32::from(layer.rings))
        .map(|r| {
            ring(r)
                .iter()
                .map(|&v| {
                    let q = map(design(v));
                    bake_px([q[0] + shift[0], q[1] + shift[1]], origin, dpr)
                })
                .collect()
        })
        .collect()
}

/// One even-odd path per layer of a unit at rest on `stage`, stage-local px; pose, lift and sway
/// are applied at paint (W2 caching).
struct UnitPaths {
    stage: Stage,
    paths: Vec<Option<Path<Pixels>>>,
}

impl UnitPaths {
    fn build(unit: &Unit, stage: Stage) -> Self {
        let paths = unit_layers(unit)
            .iter()
            .map(|layer| layer_path(layer, |p| stage.px(p)))
            .collect();
        Self { stage, paths }
    }
}

struct UnitFrame {
    unit: usize,
    paths: Arc<UnitPaths>,
    alpha: f32,
    look: UnitLook,
    /// Pose of the unit's layers with the key lift, and of its icon layers with the content
    /// lift added.
    body: Affine,
    icon: Affine,
}

/// An SVG of text outlines painted into stage-local `bounds`.
struct LabelPaint {
    svg: &'static str,
    bounds: Bounds<Pixels>,
    color: Hsla,
}

/// One canvas of the chrome: unit layers, then labels.
struct Chrome {
    ef: &'static Ef,
    frame: Frame,
    units: Vec<UnitFrame>,
    labels: Vec<LabelPaint>,
}

fn chrome_canvas(c: Chrome) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| paint_chrome(window, bounds.origin, &c, cx),
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The baked chrome, 1 : 1 on device pixels at the stage's corner (LD4).
fn bake_canvas(image: Arc<RenderImage>, size: [u32; 2]) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let dpr = window.scale_factor();
            let snap = |v: Pixels| px((f32::from(v) * dpr).round() / dpr);
            let b = Bounds::new(
                point(snap(bounds.origin.x), snap(bounds.origin.y)),
                gpui_kit::size(px(size[0] as f32 / dpr), px(size[1] as f32 / dpr)),
            );
            let _ = window.paint_image(b, b, Corners::default(), image, 0, false);
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn paint_chrome(window: &mut Window, origin: Point<Pixels>, c: &Chrome, cx: &App) {
    for u in &c.units {
        let Some(unit) = UNITS.get(u.unit) else {
            continue;
        };
        let lens = unit.name == LENS;
        for (layer, path) in unit_layers(unit).iter().zip(&u.paths.paths) {
            let (Some(path), Some(color)) = (path, layer_color(layer, lens, &u.look, u.alpha, c.ef))
            else {
                continue;
            };
            if color.a > 0.0 {
                let map = if layer.role == Role::Icon { u.icon } else { u.body };
                window.paint_path(placed(path, map, origin, c.frame.shift(layer.sway)), color);
            }
        }
    }
    for label in &c.labels {
        if label.color.a > 0.0 {
            let _ = window.paint_svg(
                Bounds::new(label.bounds.origin + origin, label.bounds.size),
                SharedString::new_static(label.svg),
                Some(label.svg.as_bytes()),
                TransformationMatrix::unit(),
                label.color,
                cx,
            );
        }
    }
}

/// Copy of the rest path `src` posed by `map`, then moved by `origin` plus `d` px. No
/// re-tessellation: the affine image of a triangulation triangulates the image.
fn placed(src: &Path<Pixels>, map: Affine, origin: Point<Pixels>, d: [f32; 2]) -> Path<Pixels> {
    let by = [f32::from(origin.x) + d[0], f32::from(origin.y) + d[1]];
    let mut out = src.clone();
    for v in &mut out.vertices {
        let q = map.apply([f32::from(v.xy_position.x), f32::from(v.xy_position.y)]);
        v.xy_position = point(px(q[0] + by[0]), px(q[1] + by[1]));
    }
    out.bounds = poly_bounds(
        out.vertices
            .iter()
            .map(|v| [f32::from(v.xy_position.x), f32::from(v.xy_position.y)]),
    );
    out
}

/// Fill colour of `layer` for its unit's `look` at opacity `alpha`, or `None` when its role is
/// hidden (W2, W3).
fn layer_color(layer: &Layer, lens: bool, look: &UnitLook, alpha: f32, ef: &Ef) -> Option<Hsla> {
    match layer.role {
        Role::Focus if !look.focus => return None,
        Role::Mark if !look.mark => return None,
        _ => {}
    }
    let normal = base_color(layer, lens, ef);
    let hot = hsla(layer.rgb_hot, layer.alpha_hot);
    let color = match look.look {
        Look::Plain => normal,
        Look::Blink(b) if matches!(layer.role, Role::Plate | Role::Icon) => {
            motion::mix(normal, hot, b)
        }
        Look::Blink(_) => normal,
        // Top keys mix the colour only; the alpha stays the layer's (W3). In the light palette the
        // icon is `ef.ink` at rest and when hot (W2 Revision C).
        Look::Top { t, dim, .. } if layer.role == Role::Icon => {
            let c = if ef.dark {
                motion::mix(normal, hot.alpha(normal.a), t)
            } else {
                ef.ink.alpha(normal.a)
            };
            c.alpha(c.a + (motion::BLINK_DIM - c.a) * dim)
        }
        Look::Top { t, hold, .. } => motion::mix(normal, hot.alpha(normal.a), t.max(hold)),
        Look::Lit { t, press, all } => {
            let press = 1.0 + (PRESSED_ALPHA - 1.0) * press;
            let lit = |c: Hsla| c.alpha((c.a * (1.0 + LIT_GAIN * t)).min(1.0) * press);
            match layer.role {
                _ if all => lit(normal),
                Role::Plate => lit(normal),
                Role::Icon => hsla(WHITE, layer.alpha),
                _ => normal,
            }
        }
    };
    Some(color.opacity(alpha))
}

/// Normal colour of `layer` with the light-mode rule applied (W2).
fn base_color(layer: &Layer, lens: bool, ef: &Ef) -> Hsla {
    if !ef.dark {
        let [r, g, b] = [16, 8, 0].map(|shift| (layer.rgb >> shift) & 0xFF);
        let grey = r == g && g == b && r > 0x7F;
        match layer.role {
            Role::Static | Role::Deco if grey && !(lens && layer.sub == Sub::Fill) => {
                return ef.ink.alpha(layer.alpha);
            }
            Role::Shadow => return hsla(LIGHT_SHADOW, layer.alpha),
            _ => {}
        }
    }
    hsla(layer.rgb, layer.alpha)
}

fn hsla(hex: u32, alpha: f32) -> Hsla {
    Hsla::from(rgb(hex)).alpha(alpha)
}

fn label_paint(
    label: &Label,
    look: UnitLook,
    pose: Pose,
    alpha: f32,
    lang: Lang,
    f: &Frame,
) -> LabelPaint {
    let (svg, b) = if lang.is_en() { label.en } else { label.zh };
    let off = [look.lift[0] + look.content[0], look.lift[1] + look.content[1]];
    let c = f.place(
        pose,
        [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5],
        off,
        f.shift(label.sway),
    );
    let (w, h) = ((b[2] - b[0]) * f.stage.s, (b[3] - b[1]) * f.stage.s);
    let color = match look.look {
        Look::Blink(t) => motion::mix(hsla(label.rgb, 1.0), hsla(label.rgb_hot, 1.0), t),
        Look::Lit { .. } => hsla(WHITE, 1.0),
        Look::Plain | Look::Top { .. } => hsla(label.rgb, 1.0),
    };
    LabelPaint {
        svg,
        bounds: Bounds::new(point(px(c[0] - w * 0.5), px(c[1] - h * 0.5)), size(px(w), px(h))),
        color: color.opacity(alpha),
    }
}

/// Pose and opacity of `unit` at deploy time `s` and retract time `r` (W4).
fn unit_pose(unit: &Unit, s: f32, r: Option<f32>, hub: [f32; 2]) -> (Pose, f32) {
    let d = &unit.deploy;
    let settle = |(t0, t1): (f32, f32)| motion::seg(s, t0, t1, E);
    let mut alpha = lerp_keys(d.alpha, s);
    if still(d) {
        alpha *= settle(STILL_FADE);
    }
    let mut scale = if d.scale == (0.0, 0.0) { 1.0 } else { settle(d.scale) };
    let mut spin = d.spin.2 * (1.0 - settle((d.spin.0, d.spin.1)));
    let away = 1.0 - settle((d.slide.0, d.slide.1));
    let mut slide = [d.slide.2 * away, d.slide.3 * away];
    if let Some(r) = r {
        let m = &unit.retract;
        let leave = |(t0, t1): (f32, f32)| motion::seg(r, t0, t1, E);
        alpha *= lerp_keys(m.alpha, r);
        if m.scale != (0.0, 0.0) {
            scale *= 1.0 - leave(m.scale);
        }
        spin += m.spin.2 * leave((m.spin.0, m.spin.1));
        let out = leave((m.slide.0, m.slide.1));
        slide = [slide[0] + m.slide.2 * out, slide[1] + m.slide.3 * out];
    }
    (
        Pose {
            spin,
            scale,
            slide,
            hub,
        },
        alpha,
    )
}

/// True when a unit has no deploy motion of its own (W4: it fades in instead).
fn still(m: &Motion) -> bool {
    m.alpha.is_empty()
        && m.slide == (0.0, 0.0, 0.0, 0.0)
        && m.scale == (0.0, 0.0)
        && m.spin == (0.0, 0.0, 0.0)
}

/// Whole-hub approach (x, y) scale at deploy time `s` (O6).
fn hub_scale(s: f32) -> [f32; 2] {
    let scale = 0.86 + 0.14 * motion::seg(s, 0.0, DEPLOY_END, E);
    let squash = 0.82
        + 0.18 * motion::seg(s, 0.40, 0.55, E)
        + 0.005 * (motion::seg(s, 0.55, 0.62, E) - motion::seg(s, 0.62, DEPLOY_END, E));
    [scale, scale * squash]
}

/// Piecewise-linear value of `(time, value)` keys, held at the ends; empty keys are 1.
fn lerp_keys(keys: &[(f32, f32)], t: f32) -> f32 {
    let (Some(&(t0, v0)), Some(&(tn, vn))) = (keys.first(), keys.last()) else {
        return 1.0;
    };
    if t <= t0 {
        return v0;
    }
    if t >= tn {
        return vn;
    }
    keys.windows(2).find(|w| t <= w[1].0).map_or(vn, |w| {
        let ((a, va), (b, vb)) = (w[0], w[1]);
        if b > a { va + (vb - va) * (t - a) / (b - a) } else { vb }
    })
}

/// Cubic Hermite through `(position, value, slope)` keys, held at the ends (W5).
fn hermite(keys: &[(f32, f32, f32)], x: f32) -> f32 {
    let (Some(&(x0, y0, _)), Some(&(xn, yn, _))) = (keys.first(), keys.last()) else {
        return 0.0;
    };
    if x <= x0 {
        return y0;
    }
    if x >= xn {
        return yn;
    }
    keys.windows(2).find(|w| x <= w[1].0).map_or(yn, |w| {
        let ((xa, ya, ma), (xb, yb, mb)) = (w[0], w[1]);
        let d = xb - xa;
        if d <= 0.0 {
            return yb;
        }
        let t = (x - xa) / d;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * ya
            + (t3 - 2.0 * t2 + t) * d * ma
            + (3.0 * t2 - 2.0 * t3) * yb
            + (t3 - t2) * d * mb
    })
}

fn ms(seconds: f32) -> u64 {
    (seconds * 1000.0).round() as u64
}

/// `next` rounded, or the target held (`prev`) while `next` stays within `step` of it.
fn deadband(prev: Option<f32>, next: Option<f32>, step: f32) -> Option<f32> {
    match (prev, next.filter(|v| v.is_finite())) {
        (Some(p), Some(n)) if (n - p).abs() < step => Some(p),
        (_, n) => n.map(f32::round),
    }
}

/// Design px of a `VERTS` entry.
fn design(v: [i16; 2]) -> [f32; 2] {
    [f32::from(v[0]) / FIXED, f32::from(v[1]) / FIXED]
}

/// Vertices of polygon `RINGS[r]`.
fn ring(r: u32) -> &'static [[i16; 2]] {
    RINGS
        .get(r as usize)
        .and_then(|&(first, n)| VERTS.get(first as usize..first as usize + usize::from(n)))
        .unwrap_or(&[])
}

fn unit_layers(unit: &Unit) -> &'static [Layer] {
    let (first, n) = (unit.layers.0 as usize, unit.layers.1 as usize);
    LAYERS.get(first..first + n).unwrap_or(&[])
}

fn unit_glows(unit: &Unit) -> &'static [Glow] {
    let (first, n) = (unit.glows.0 as usize, unit.glows.1 as usize);
    GLOWS.get(first..first + n).unwrap_or(&[])
}

/// Sway of the layer that owns the key's hit ring, else of the unit's first layer.
fn hit_sway(key: &Key) -> [f32; 4] {
    let layers = UNITS.get(key.unit).map_or(&[][..], unit_layers);
    key.hit_ring
        .and_then(|r| {
            layers
                .iter()
                .find(|l| (l.first_ring..l.first_ring + u32::from(l.rings)).contains(&r))
        })
        .or(layers.first())
        .map_or([0.0; 4], |l| l.sway)
}

/// All rings of `layer` as one even-odd fill, each vertex placed by `map` (W1).
fn layer_path(layer: &Layer, map: impl Fn([f32; 2]) -> [f32; 2]) -> Option<Path<Pixels>> {
    let mut builder = PathBuilder::fill().with_style(PathStyle::Fill(
        FillOptions::default().with_fill_rule(FillRule::EvenOdd),
    ));
    let mut points = Vec::new();
    for r in layer.first_ring..layer.first_ring + u32::from(layer.rings) {
        points.clear();
        points.extend(ring(r).iter().map(|&v| {
            let q = map(design(v));
            point(px(q[0]), px(q[1]))
        }));
        if points.len() >= 3 {
            builder.add_polygon(&points, true);
        }
    }
    builder.build().ok()
}

/// Corners of a `[x0, y0, x1, y1]` box.
fn corners(b: [f32; 4]) -> [[f32; 2]; 4] {
    [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]]
}

fn poly_bounds(poly: impl IntoIterator<Item = [f32; 2]>) -> Bounds<Pixels> {
    let mut poly = poly.into_iter();
    let Some(first) = poly.next() else {
        return Bounds::default();
    };
    let (lo, hi) = poly.fold((first, first), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
    });
    Bounds::new(
        point(px(lo[0]), px(lo[1])),
        size(px(hi[0] - lo[0]), px(hi[1] - lo[1])),
    )
}

/// Even-odd point-in-polygon.
fn inside(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let Some(&last) = poly.last() else {
        return false;
    };
    let mut odd = false;
    let mut prev = last;
    for &v in poly {
        if (v[1] > p[1]) != (prev[1] > p[1])
            && p[0] < (prev[0] - v[0]) * (p[1] - v[1]) / (prev[1] - v[1]) + v[0]
        {
            odd = !odd;
        }
        prev = v;
    }
    odd
}

/// Load of each unit on the line, module-index order, clamped to 0..=1 (L3): a busier unit works
/// faster and ships more. GPU and DISK without a reading are idle; THERMAL follows the CPU
/// temperature, or the CPU load without one (cooling follows heat).
fn line_loads(tel: &OrbitalTelemetry) -> [f32; hub_line::UNITS] {
    let cpu = if tel.cpu_pct.is_finite() { tel.cpu_pct / 100.0 } else { 0.0 };
    [
        cpu,
        tel.gpu_pct.unwrap_or(0.0) / 100.0,
        tel.disk_pct.unwrap_or(0.0) / 100.0,
        tel.cpu_temp.map_or(cpu, |t| (t - 35.0) / 50.0),
    ]
    .map(|load| load.clamp(0.0, 1.0))
}

impl Render for OrbitalHubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let rt = CorePilotGlobal::runtime(cx);

        let s = motion::clock("hub-deploy", self.deploy_seq, dur::SUMMON, window, cx);
        let r = self
            .retract
            .map(|seq| motion::clock("hub-retract", seq, dur::DISMISS, window, cx));
        // Lens content, docks and hazard chips (O6), and their retract fade (O7).
        let fade = r.map_or(1.0, |r| 1.0 - motion::seg(r, 0.0, 0.10, motion::EASE));
        // The diorama fills in while the ring builds round it (a 0.55–0.60 fade left the disc
        // empty for half the deploy, then the whole lens popped in within a few frames).
        let lens_alpha = motion::seg(s, 0.25, 0.65, motion::EASE);
        let dock_alpha = motion::seg(s, 0.55, DEPLOY_END, motion::EASE) * fade;
        let hazard_alpha = motion::flick(s, 0.617, 3) * fade;

        // Stage size (W1, Revision A "Resize"): this frame's viewport minus the chrome measured
        // around the stage at the last prepaint, so the first frame at a new window size already
        // maps the new stage. The prepaint below refits only if the chrome itself changed.
        let vp = window.viewport_size();
        let inset = self.stage_inset;
        let [stage_w, stage_h] = stage_size([f32::from(vp.width), f32::from(vp.height)], inset);
        let view_weak = cx.entity().downgrade();
        let stage_cell = Rc::clone(&self.stage_bounds);

        self.sync_telemetry();
        // Quantized primary telemetry glides (settle within dur::VALUE). Per-core cells snap on
        // RootShell's dirty tick.
        let tel = OrbitalTelemetry {
            cpu_pct: motion::glide("orb-tel-cpu", self.q_cpu_pct, window, cx).clamp(0.0, 100.0),
            mem_pct: motion::glide("orb-tel-mem", self.q_mem_pct, window, cx).clamp(0.0, 100.0),
            gpu_pct: self
                .q_gpu_pct
                .map(|v| motion::glide("orb-tel-gpu", v, window, cx).clamp(0.0, 100.0)),
            disk_pct: self
                .q_disk_pct
                .map(|v| motion::glide("orb-tel-disk", v, window, cx).clamp(0.0, 100.0)),
            cpu_temp: self
                .q_cpu_temp
                .map(|v| motion::glide("orb-tel-ctemp", v, window, cx)),
            gpu_temp: self
                .q_gpu_temp
                .map(|v| motion::glide("orb-tel-gtemp", v, window, cx)),
            cpu_power: self
                .q_cpu_power
                .map(|v| motion::glide("orb-tel-cpwr", v, window, cx)),
            per_core: Arc::clone(&self.core_loads),
        };
        let opt_enabled = rt.optimization_enabled();
        let rec_count = corepilot_core::perf_recorder::active_session_count();

        // Determine active 3D focus module (hovered wins, else hottest/most-loaded core subsystem)
        let active_prism = self.hovered_prism.unwrap_or_else(|| {
            if tel.gpu_pct.unwrap_or(0.0) > tel.cpu_pct + 15.0 {
                FocusPrism::Gpu
            } else if tel.cpu_temp.unwrap_or(0.0) >= 78.0 {
                FocusPrism::Thermal
            } else {
                FocusPrism::Cpu
            }
        });
        let active_ix = active_prism.model_index() as usize;

        // Selection travel of the 4 CAD modules (the lens view picks their sprites).
        let sel: [f32; 4] = std::array::from_fn(|idx| {
            motion::toward(("orb-mod-sel", idx), idx == active_ix, dur::SELECT, window, cx)
        });

        let cpu_temp_str: SharedString = tel
            .cpu_temp
            .map(|t| format!("{t:.0}°C"))
            .unwrap_or_else(|| "—".to_string())
            .into();
        let gpu_temp_str: SharedString = tel
            .gpu_temp
            .map(|t| format!("{t:.0}°C"))
            .unwrap_or_else(|| "—".to_string())
            .into();
        let cpu_pwr_str: SharedString = tel
            .cpu_power
            .map(|w| format!("{w:.0}W"))
            .unwrap_or_else(|| "—".to_string())
            .into();
        let gpu_pct_str: SharedString = tel
            .gpu_pct
            .map(|v| format!("{v:.0}%"))
            .unwrap_or_else(|| "—".to_string())
            .into();
        let op_status: SharedString = if rec_count > 0 {
            if lang.is_en() {
                format!(
                    "{}C/{}T · REC ACTIVE ({rec_count})",
                    self.overview.physical_cores, self.overview.logical_cpus
                )
            } else {
                format!(
                    "{}C/{}T · 性能录制中 ({rec_count})",
                    self.overview.physical_cores, self.overview.logical_cpus
                )
            }
            .into()
        } else {
            format!(
                "{}C/{}T · {}",
                self.overview.physical_cores,
                self.overview.logical_cpus,
                if opt_enabled {
                    tf(lang, "核心调度运行中", "SCHEDULER ACTIVE")
                } else {
                    tf(lang, "后台守护就绪", "DAEMON READY")
                }
            )
            .into()
        };

        // Real dynamic hazard alerts (ZERO fake alerts when nominal!): (chip id, flicker id, text,
        // tone, raised). A raised chip flickers in; a cleared one fades out over `dur::LEAVE` (G3).
        let hot = |t: Option<f32>| t.is_some_and(|t| t >= 80.0);
        let hazards: [(&'static str, &'static str, SharedString, EfTone, bool); 4] = [
            (
                "orb-haz-cpu",
                "orb-haz-cpu-in",
                format!("CPU {cpu_temp_str}").into(),
                EfTone::Danger,
                hot(tel.cpu_temp),
            ),
            (
                "orb-haz-gpu",
                "orb-haz-gpu-in",
                format!("GPU {gpu_temp_str}").into(),
                EfTone::Danger,
                hot(tel.gpu_temp),
            ),
            (
                "orb-haz-ram",
                "orb-haz-ram-in",
                format!("RAM {:.0}%", tel.mem_pct).into(),
                EfTone::Danger,
                tel.mem_pct >= 85.0,
            ),
            (
                "orb-haz-oc",
                "orb-haz-oc-in",
                tf(lang, "GPU OC 已拦截", "GPU OC BLOCKED").into(),
                EfTone::Notice,
                self.gpu_oc_blocked,
            ),
        ];
        let mut hazard_chips = Vec::with_capacity(hazards.len());
        for (id, flicker_id, text, tone, raised) in hazards {
            let leave = if raised { 0 } else { dur::LEAVE };
            let target = f32::from(u8::from(raised));
            let shown = motion::slide((ElementId::from(id), "shown"), target, leave, window, cx);
            if shown > 0.0 {
                hazard_chips.push(div().opacity(shown).child(motion::flicker(
                    div().child(EfChip::new(id, text, ChipKind::Status).tone(tone).dark(true)),
                    flicker_id,
                    3,
                    0,
                    cx,
                )));
            }
        }

        // Local chronometer clock (updated via RootShell's 1Hz dirty tick while Orbital is mounted)
        let now_local = Local::now();
        let time_str: SharedString = now_local.format("%H:%M:%S").to_string().into();
        let date_str: SharedString = now_local
            .format("%Y-%m-%d · %a")
            .to_string()
            .to_ascii_uppercase()
            .into();

        // Power plan quick-switcher state (3 modes: balanced | high | ultimate; honest fallback if "other" or loading)
        let applying = self.power_plan_applying;
        let (pwr_selected_ix, plan_label): (usize, &'static str) = match self.power_plan.as_deref()
        {
            Some("balanced") => (0, tf(lang, "平衡模式", "BALANCED")),
            Some("high") => (1, tf(lang, "高性能", "HIGH PERF")),
            Some("ultimate") => (2, tf(lang, "卓越性能", "ULTIMATE")),
            Some("other") => (PLAN_NONE, tf(lang, "自定义方案", "CUSTOM")),
            _ => (PLAN_NONE, tf(lang, "同步中…", "SYNC")),
        };
        let pwr_badge_label = if applying {
            tf(lang, "切换中…", "APPLYING")
        } else {
            plan_label
        };
        // The apply bar (R13#6) enters and fades out over `dur::LEAVE` (G3).
        let apply_shown = motion::slide(
            "orb-plan-apply-shown",
            f32::from(u8::from(applying)),
            if applying { 0 } else { dur::LEAVE },
            window,
            cx,
        );

        // The host strip shows measured load. A missing thermal probe must not
        // turn into a made-up thermal headroom estimate.
        // The gauge and caption use the same already-interpolated reading as
        // the lens, so a second spring cannot lag behind the displayed number.
        let host_load = tel.cpu_pct.is_finite().then_some(tel.cpu_pct / 100.0);

        // Stage mapping (W1), whole-hub approach (O6) and camera sway (W5).
        let hub = hub_scale(s);
        let frame = Frame {
            stage: Stage::new(stage_w, stage_h),
            s,
            r,
            hub,
            sway: self.sway_angles(window, cx),
            dpr: window.scale_factor(),
        };
        let stage = frame.stage;
        // CorePilot content rides on the lens unit's first layer (W5); docks skip the whole-hub
        // approach, lens content takes it (O6).
        let lens_shift = frame.shift(
            UNITS
                .iter()
                .find(|u| u.name == LENS)
                .and_then(|u| unit_layers(u).first())
                .map_or([0.0; 4], |l| l.sway),
        );
        let at = |p: [f32; 2]| {
            let q = stage.px(p);
            [q[0] + lens_shift[0], q[1] + lens_shift[1]]
        };
        let lens_pose = Pose { hub, ..Pose::REST };
        let lens_at = |p: [f32; 2]| at(lens_pose.apply(p, [0.0; 2]));
        let lens_rect = |tl: [f32; 2], br: [f32; 2]| {
            let (a, b) = (lens_at(tl), lens_at(br));
            Bounds::new(point(px(a[0]), px(a[1])), size(px(b[0] - a[0]), px(b[1] - a[1])))
        };

        // Chrome (W2) and key hit targets (W3).
        let (wm_svg, wm) = WORDMARK;
        let wm_at = at([wm[0], wm[1]]);
        let wordmark = LabelPaint {
            svg: wm_svg,
            bounds: Bounds::new(
                point(px(wm_at[0]), px(wm_at[1])),
                size(px((wm[2] - wm[0]) * stage.s), px((wm[3] - wm[1]) * stage.s)),
            ),
            color: ef.ink.opacity(dock_alpha),
        };
        if ef.dark {
            self.request_glows(cx);
        }
        let chrome = self.build_chrome(frame, ef, lang, wordmark, window, cx);
        let key_targets = self.key_targets(lang, stage.s, cx);

        // What the lens view draws (52-hub-line.md LC2): the diorama square, per module its lift,
        // selection, active flag and callout, the title strip, the fades and what the line needs.
        let meta = orbital_meta();
        let half = DIORAMA * 0.5;
        let diorama_rect = lens_rect(
            [DIORAMA_C[0] - half, DIORAMA_C[1] - half],
            [DIORAMA_C[0] + half, DIORAMA_C[1] + half],
        );
        let legacy = DIORAMA / LEGACY_DIORAMA;
        let mut feed = LensFeed {
            rect: diorama_rect,
            sel,
            active: std::array::from_fn(|idx| idx == active_ix),
            title: lens_at(TITLE_C),
            status: op_status,
            title_k: title_k(stage.s),
            alpha: lens_alpha,
            label_alpha: lens_alpha * fade,
            deployed: s >= DEPLOY_END,
            retracting: self.retract.is_some(),
            overlay_open: self.power_confirm_open,
            loads: line_loads(&tel),
            ..LensFeed::default()
        };
        for kind in FocusPrism::PAINTER_ORDER {
            let idx = kind.model_index() as usize;
            let Some(mod_meta) = meta.module_by_index(kind.model_index()) else {
                continue;
            };
            feed.lift[idx] = -MODULE_LIFT * legacy * stage.s * hub[1] * sel[idx];
            feed.callout_anchor[idx] = project_uv(diorama_rect, mod_meta.anchor);
            let [cdx, cdy, cw, ch] = kind.callout();
            let tl = [DIORAMA_C[0] + cdx * legacy, DIORAMA_C[1] + cdy * legacy];
            feed.callout_block[idx] = lens_rect(tl, [tl[0] + cw * legacy, tl[1] + ch * legacy]);
            feed.callout_value[idx] = match kind {
                FocusPrism::Disk => tel
                    .disk_pct
                    .map(|v| format!("{v:.0}% ACT"))
                    .unwrap_or_else(|| "—".to_string())
                    .into(),
                FocusPrism::Thermal => match (tel.cpu_temp, tel.cpu_power) {
                    (Some(_), Some(_)) => format!("{cpu_temp_str} · {cpu_pwr_str}").into(),
                    (Some(_), None) => cpu_temp_str.clone(),
                    (None, Some(_)) => cpu_pwr_str.clone(),
                    _ => "—".into(),
                },
                FocusPrism::Cpu if !tel.cpu_pct.is_finite() => "—".into(),
                FocusPrism::Cpu if tel.cpu_temp.is_none() => format!("{:.0}%", tel.cpu_pct).into(),
                FocusPrism::Cpu => format!("{:.0}% · {}", tel.cpu_pct, cpu_temp_str).into(),
                FocusPrism::Gpu if tel.gpu_pct.is_none() => gpu_temp_str.clone(),
                FocusPrism::Gpu if tel.gpu_temp.is_none() => gpu_pct_str.clone(),
                FocusPrism::Gpu => format!("{} · {}", gpu_pct_str, gpu_temp_str).into(),
            };
        }
        self.feed = feed;

        // Docks (O4, W6): text at its token size times max(s, 0.75).
        let k = stage.s.max(DOCK_TEXT_MIN);
        let rt_opt = Arc::clone(&rt);
        let hub_toggle = cx.entity();
        let hub_plan = cx.entity();
        // Clock dock (Revision A): the core-load block gives way to the clock column's widest line;
        // the tag leaves the column first when the block would not fit beside it (W9 E1).
        let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();
        let lines = [
            (EfText::Micro, CLOCK_TAG.into(), 1.0, MICRO_TAG_CHROME),
            (EfText::ChamberTitle, time_str.clone(), k, 0.0),
            (EfText::Counter, date_str.clone(), k, 0.0),
        ];
        let [tag_w, time_w, date_w] = lines.map(|(style, text, scale, chrome)| {
            text_width(&fonts, style, text, style.size() * scale, window) + chrome
        });
        let full_w = tag_w.max(time_w).max(date_w).ceil();
        let bare_w = time_w.max(date_w).ceil();
        let tag = tag_fits(tel.per_core.len(), stage.s, full_w);
        let clock_w = if tag { full_w } else { bare_w };
        let cores = core_block(tel.per_core.len(), stage.s, clock_w);
        let rec_text: SharedString = if rec_count > 0 {
            format!("REC ({rec_count})").into()
        } else if self.osd_enabled {
            "OSD LIVE · 0 REC".into()
        } else {
            "STANDBY · 0 REC".into()
        };

        let hz = at([HAZARD_ROW[0], HAZARD_ROW[1]]);
        let hazard_row = h_flex()
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w(px(2.0 * hz[0]))
            .h(px(hz[1]))
            .justify_center()
            .items_end()
            .gap(px(HAZARD_ROW[2] * stage.s))
            .opacity(hazard_alpha)
            .children(hazard_chips);

        let rec_chip = EfChip::new("orb-rec-status-pill", rec_text, ChipKind::Status)
            .tone(if rec_count > 0 {
                EfTone::Danger
            } else {
                EfTone::Ok
            })
            .dark(true)
            .on_click(|_, _, cx| {
                CorePilotGlobal::navigate(cx, NavTarget::Nexus(NexusSection::Reports));
            });
        let st = at(STATUS_ROW);
        let status_row = h_flex()
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w(px(2.0 * st[0]))
            .h(px(st[1]))
            .justify_center()
            .items_end()
            .opacity(dock_alpha)
            // Crossing into Danger flickers the chip once (G3).
            .child(if rec_count > 0 {
                motion::flicker(div().child(rec_chip), "orb-rec-on", 3, 0, cx)
            } else {
                rec_chip.into_any_element()
            });

        // The clock dock lies on the banner card, in the card's perspective, and moves with it
        // under camera sway (hub_card.rs).
        let card_shift = frame.shift(
            UNITS
                .iter()
                .find(|u| u.name == "card_tr")
                .and_then(|u| unit_layers(u).first())
                .map_or([0.0; 4], |l| l.sway),
        );
        let core_loads: Vec<f32> = tel
            .per_core
            .iter()
            .enumerate()
            .map(|(i, &load)| {
                let load = if load.is_finite() { load.clamp(0.0, 1.0) } else { 0.0 };
                motion::glide(("orb-core", i), load, window, cx).clamp(0.0, 1.0)
            })
            .collect();
        let clock_dock = hub_card::card_canvas(
            hub_card::CardDock {
                cores: core_loads,
                grid: cores,
                cell: (CELL_H, CELL_GAP),
                tag: tag.then_some(CLOCK_TAG),
                time: time_str,
                date: date_str,
                gaps: (CLOCK_COL_GAP * stage.s, CLOCK_GAP * stage.s),
                text_scale: k,
                stage_scale: stage.s,
                alpha: dock_alpha,
                shift: card_shift,
            },
            move |p| stage.px(p),
        );

        let opt_at = at([OPT_DOCK[0], OPT_DOCK[1]]);
        let opt_dock = h_flex()
            .absolute()
            .left(px(opt_at[0]))
            .top(px(opt_at[1]))
            .w(px(OPT_DOCK[2] * stage.s))
            .h(px((OPT_DOCK[3] * stage.s).max(OPT_MIN_H)))
            .px(px((OPT_PAD * stage.s).max(OPT_MIN_PAD)))
            .items_center()
            .gap(px(OPT_GAP * stage.s))
            .rounded_full()
            .bg(ef.chip_fill)
            .border_1()
            .border_color(ef.ring_line)
            .opacity(dock_alpha)
            .child(dock_text(EfText::Label, "OPTIMIZE", ef.on_dark, k, cx))
            .child(div().flex_1())
            .child(EfToggle::new("orb-opt-toggle", opt_enabled).on_change(
                move |_, window, cx| {
                    let next = !rt_opt.optimization_enabled();
                    rt_opt.set_optimization_enabled(next);
                    window.refresh();
                    hub_toggle.update(cx, |_, cx| cx.notify());
                    cx.stop_propagation();
                },
            ));

        let host_at = at([HOST_DOCK[0], HOST_DOCK[1]]);
        let host_dock = v_flex()
            .absolute()
            .left(px(host_at[0]))
            .top(px(host_at[1]))
            .w(px(HOST_DOCK[2] * stage.s))
            .gap(px(4.0))
            .opacity(dock_alpha)
            .child(
                h_flex().w_full().items_center().gap(px(6.))
                    .child(dock_text(EfText::Chip, "CPU", ef.ink_secondary, k, cx))
                    .child(div().flex_1())
                    .child(dock_text(EfText::Counter,
                        format!("{}C / {}T", self.overview.physical_cores, self.overview.logical_cpus),
                        ef.ink_secondary, k, cx)),
            )
            .child(dock_text(EfText::Section, self.cpu_short.clone(), ef.ink, k, cx)
                .text_size(px((stage.s * 19.).clamp(11., 16.))).truncate())
            .when_some(host_load, |dock, load| dock
                .child(h_flex().w_full().gap(px(5.))
                    .child(dock_text(EfText::Counter, tf(lang, "负载", "LOAD"), ef.ink_secondary, k, cx))
                    .child(div().flex_1())
                    .child(dock_text(EfText::Counter, format!("{:.0}%", load * 100.), ef.ink, k, cx)))
                .child(div().w_full().h(px(6.)).bg(ef.surface_muted)
                    .child(div().h_full().w(gpui_kit::relative(load)).bg(ef.yellow_bar))));

        let plan_at = at([PLAN_DOCK[0], PLAN_DOCK[1]]);
        let plan_dock = v_flex()
            .absolute()
            .left(px(plan_at[0]))
            .top(px(plan_at[1]))
            .w(px(PLAN_DOCK[2] * stage.s))
            .gap(px(6.0))
            .opacity(dock_alpha)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .child(dock_text(
                        EfText::LabelCjk,
                        tf(lang, "电源计划", "POWER PLAN"),
                        ef.ink_secondary,
                        k,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child({
                        let chip = EfChip::new("orb-plan-state", pwr_badge_label, ChipKind::Status);
                        // Crossing into Notice flickers the chip once (G3).
                        if applying {
                            let chip = div().child(chip.tone(EfTone::Notice));
                            motion::flicker(chip, "orb-plan-state-on", 3, 0, cx)
                        } else {
                            chip.tone(EfTone::Ok).into_any_element()
                        }
                    }),
            )
            .child(
                EfSegmented::new(
                    "orb-power-plan-seg",
                    vec![
                        tf(lang, "平衡", "BAL").into(),
                        tf(lang, "高性能", "HIGH").into(),
                        tf(lang, "卓越", "ULT").into(),
                    ],
                    pwr_selected_ix,
                )
                .width(PLAN_DOCK[2] * stage.s)
                .disabled(applying)
                .on_change(move |ix, window, cx| {
                    let target = match ix {
                        0 => "balanced",
                        1 => "high",
                        _ => "ultimate",
                    };
                    hub_plan.update(cx, |this, cx| {
                        this.switch_power_plan(target, window, cx);
                    });
                }),
            )
            .when(apply_shown > 0.0, |col| {
                let bar = div().child(
                    EfProgress::new("orb-plan-apply", 0.0, ProgressKind::Indeterminate)
                        .height(2.0),
                );
                col.child(div().opacity(apply_shown).child(motion::enter(
                    bar,
                    "orb-plan-apply-in",
                    (0.0, 8.0),
                    0,
                    cx,
                )))
            });

        // Pointer tracking: key hover over the stage; sway from moves anywhere in the window,
        // back to 0, 0 when the pointer leaves it (W5). The prepaint measures the stage.
        let sway_view = cx.entity().downgrade();
        let pointer = div()
            .id("orbital-hub-pointer")
            .absolute()
            .inset_0()
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.pointer_moved(e.position, cx);
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.pointer_left_stage(cx);
                }
            }))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        stage_cell.set(bounds);
                        let vp = window.viewport_size();
                        let measured = [
                            f32::from(vp.width - bounds.size.width),
                            f32::from(vp.height - bounds.size.height),
                        ];
                        if refit(inset, measured) {
                            cx.defer(move |cx| {
                                let _ = view_weak.update(cx, |this, cx| {
                                    if refit(this.stage_inset, measured) {
                                        this.stage_inset = measured;
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    move |_, (), window, _| {
                        let left = sway_view.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase.bubble() {
                                let _ = sway_view.update(cx, |this, cx| this.aim_pointer(e.position, cx));
                            }
                        });
                        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                            if phase.bubble() {
                                let _ = left.update(cx, |this, cx| this.pointer_left(cx));
                            }
                        });
                    },
                )
                .size_full(),
            );

        // The lens content, its labels and its click targets are the lens view's, the power
        // overlay the power view's; `stage` lays both over this view (52-hub-line.md LC1).
        EfStage::new(StageKind::Field)
            .child(pointer)
            .children(chrome)
            .children(key_targets)
            .child(hazard_row)
            .child(status_row)
            .child(clock_dock)
            .child(opt_dock)
            .child(host_dock)
            .child(plan_dock)
    }
}

/// The power overlay (O5) as a view of its own over the hub and its lens (52-hub-line.md LC1,
/// LC2): the scrim holds the bar; a scrim click closes, the bar's buttons retract then tray /
/// quit. Closing fades the overlay out over `dur::BAND_OUT`.
pub(super) struct HubPowerView {
    hub: WeakEntity<OrbitalHubView>,
    /// `power_confirm_open` as this view last drew it.
    open: bool,
    /// The hub notifies for every pointer move and every animation frame of its own; this view
    /// draws nothing but the overlay, so it follows only the flag it shows.
    _hub: Subscription,
}

impl HubPowerView {
    fn new(hub: &Entity<OrbitalHubView>, cx: &mut Context<Self>) -> Self {
        Self {
            hub: hub.downgrade(),
            open: false,
            _hub: cx.observe(hub, |this, hub, cx| {
                let open = hub.read(cx).power_confirm_open;
                if open != this.open {
                    this.open = open;
                    cx.notify();
                }
            }),
        }
    }
}

impl Render for HubPowerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().absolute().inset_0();
        let Some(power_open) = self.hub.upgrade().map(|hub| hub.read(cx).power_confirm_open)
        else {
            return root;
        };
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let power_shown = motion::slide(
            "orb-power-open",
            f32::from(u8::from(power_open)),
            if power_open { 0 } else { dur::BAND_OUT },
            window,
            cx,
        );
        if power_shown <= 0.0 {
            return root;
        }
        let scrim = EfScrim::new("orb-power-scrim").free();
        let bar = EfConfirmBar::new(
            "orb-power-confirm",
            tf(
                lang,
                "电源控制 · 选择运行驻留模式",
                "POWER CONTROL · CHOOSE RESIDENCY MODE",
            ),
        )
        .desc(tf(
            lang,
            "最小化到托盘将彻底销毁 GPUI 渲染窗口（0.0% GPU / 0.0% UI CPU），后台保留风扇控制、CPU 亲和性、OSD 与性能记录；按 [ESC] 或点击右上角返回中枢。",
            "Minimizing to tray destroys the GPUI window completely (0.0% UI GPU/CPU) while keeping fan control, affinity enforcer, OSD, and perf recorder alive. Press [ESC] to return.",
        ))
        .cancel_label(tf(
            lang,
            "最小化到托盘 (0% 占用)",
            "MINIMIZE TO TRAY (0% GPU)",
        ))
        .confirm_label(tf(lang, "完全退出守护进程", "QUIT DAEMON COMPLETELY"))
        .danger(true);
        // A closing overlay takes no clicks.
        let (scrim, bar) = if power_open {
            let (dismiss, tray, quit) = (self.hub.clone(), self.hub.clone(), self.hub.clone());
            (
                scrim.on_click(move |_, _, cx| {
                    let _ = dismiss.update(cx, |hub, cx| hub.dismiss_power_confirm(cx));
                }),
                bar.on_cancel(move |_, window, cx| {
                    let _ = tray.update(cx, |hub, cx| {
                        hub.begin_retract(RetractAction::Tray, window, cx);
                    });
                })
                .on_confirm(move |_, window, cx| {
                    let _ = quit.update(cx, |hub, cx| {
                        hub.begin_retract(RetractAction::Quit, window, cx);
                    });
                }),
            )
        } else {
            (scrim, bar)
        };
        root.opacity(power_shown).child(scrim.child(bar))
    }
}

/// The orbital chamber (52-hub-line.md LC1): the hub as a cached view, its lens view over it and
/// its power view over both, each drawn on its own, so a line frame redraws the lens only. The
/// stage clips them as the hub's `EfStage` clipped its lens and overlay.
pub(crate) fn stage(hub: &Entity<OrbitalHubView>, cx: &App) -> AnyElement {
    let view = hub.read(cx);
    let over = || StyleRefinement::default().absolute().inset_0();
    div()
        .size_full()
        .relative()
        .overflow_hidden()
        .child(AnyView::from(hub.clone()).cached(StyleRefinement::default().size_full()))
        .child(AnyView::from(view.lens.clone()).cached(over()))
        .child(AnyView::from(view.lens_labels.clone()).cached(over()))
        .child(AnyView::from(view.power.clone()).cached(over()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn orbital_hub_hit_ring_holds_its_key_centre() {
        let Some(key) = KEYS.iter().find(|k| k.id == "orb-left-cpu") else {
            panic!("orb-left-cpu missing from KEYS");
        };
        let Some(r) = key.hit_ring else {
            panic!("orb-left-cpu has no hit ring");
        };
        let poly: Vec<[f32; 2]> = ring(r).iter().map(|&v| design(v)).collect();
        let c = key
            .hit_quad
            .iter()
            .fold([0.0; 2], |a, p| [a[0] + p[0] * 0.25, a[1] + p[1] * 0.25]);
        assert!(inside(&poly, c));
        assert!(!inside(&poly, [c[0] + 400.0, c[1]]));
    }

    /// `hit_key` takes the first polygon holding the pointer: a key whose centre an earlier key's
    /// polygon covers never gets its hover.
    #[test]
    fn orbital_hub_every_key_centre_hits_that_key() {
        let polys: Vec<Vec<[f32; 2]>> = KEYS
            .iter()
            .map(|k| match k.hit_ring {
                Some(r) => ring(r).iter().map(|&v| design(v)).collect(),
                None => k.hit_quad.to_vec(),
            })
            .collect();
        for (i, k) in KEYS.iter().enumerate() {
            let c = k
                .hit_quad
                .iter()
                .fold([0.0; 2], |a, p| [a[0] + p[0] * 0.25, a[1] + p[1] * 0.25]);
            let got = polys.iter().position(|p| inside(p, c));
            assert_eq!(got, Some(i), "{} centre {c:?} hits {:?}", k.id, got.map(|j| KEYS[j].id));
        }
    }

    #[test]
    fn orbital_hub_hover_blink_is_half_way_at_50_ms() {
        assert!(close(lerp_keys(&HOVER_BLINK, 0.05), 0.5));
        assert!(close(lerp_keys(&[], 0.3), 1.0), "empty keys mean full opacity");
    }

    #[test]
    fn orbital_hub_keys_point_at_units_and_labels() {
        assert!(KEYS.iter().all(|k| k.unit < UNITS.len()));
        assert!(KEYS.iter().all(|k| k.label.is_none_or(|l| l < LABELS.len())));
        assert!(KEYS.iter().all(|k| k.hit_ring.is_none_or(|r| (r as usize) < RINGS.len())));
        assert!(KEYS.iter().all(|k| key_action(k.id).is_some()), "every key keeps a handler");
    }

    #[test]
    fn orbital_hub_units_stay_inside_their_tables() {
        for u in UNITS {
            assert!((u.layers.0 + u.layers.1) as usize <= LAYERS.len(), "{}", u.name);
            assert!((u.glows.0 + u.glows.1) as usize <= GLOWS.len(), "{}", u.name);
        }
        assert!(GLOWS.iter().all(|g| !glow_png(g.file).is_empty()), "every glow is embedded");
        assert!(GLOWS.iter().all(|g| tinted_glow(g).is_some()), "every glow decodes");
    }

    #[test]
    fn orbital_hub_layer_rings_are_within_rings() {
        for l in LAYERS {
            assert!(l.first_ring as usize + usize::from(l.rings) <= RINGS.len());
        }
    }

    #[test]
    fn orbital_hub_rings_are_within_verts() {
        for &(first, n) in RINGS {
            assert!(first as usize + usize::from(n) <= VERTS.len());
        }
    }

    #[test]
    fn orbital_hub_units_rest_at_deploy_end() {
        for u in UNITS {
            let (pose, _) = unit_pose(u, DEPLOY_END, None, [1.0; 2]);
            assert!(close(pose.spin, 0.0) && close(pose.scale, 1.0), "{}", u.name);
            assert!(close(pose.slide[0], 0.0) && close(pose.slide[1], 0.0), "{}", u.name);
        }
        for name in [LENS, "tech"] {
            assert!(UNITS.iter().any(|u| u.name == name && still(&u.deploy)), "{name}");
        }
        let hub = hub_scale(DEPLOY_END);
        assert!(close(hub[0], 1.0) && close(hub[1], 1.0));
    }

    #[test]
    fn orbital_hub_sway_curves_hold_their_ends() {
        assert!(close(hermite(&SWAY_YAW_CURVE, -1.0), -1.0));
        assert!(close(hermite(&SWAY_YAW_CURVE, 2.0), 1.0));
        assert!(close(hermite(&SWAY_YAW_CURVE, 0.0), 0.006));
        assert!(close(hermite(&SWAY_PITCH_CURVE, 1.0), 1.0));
    }

    #[test]
    fn orbital_hub_core_grid_fills_the_dock() {
        let width = CORE_BLOCK;
        assert_eq!(core_grid(0, width), (1, width));
        assert_eq!(core_grid(8, width), (8, 27.75));
        assert_eq!(core_grid(16, width).0, 16);
        assert_eq!(core_grid(32, width), (16, 11.875));
        assert_eq!(core_grid(33, width).0, 17);
        for n in [1, 6, 12, 16, 24, 32, 64] {
            let (cols, w) = core_grid(n, width);
            assert!(close(cols as f32 * w + CELL_GAP * (cols - 1) as f32, width));
        }
    }

    #[test]
    fn orbital_hub_core_block_gives_way_to_the_clock() {
        assert_eq!(core_block(32, 1.0, 120.0), Some((16, 11.875, CORE_BLOCK)));
        assert_eq!(core_block(32, 1.0, 130.0), Some((16, 11.3125, 241.0)));
        assert_eq!(core_block(0, 1.0, 130.0), None, "no cores, no block");
        // The tag stays while the narrowest block fits beside the 130 px column (W9 E1).
        assert!(tag_fits(32, 1.0, 130.0));
        assert!(tag_fits(32, 0.701, 130.0));
        assert!(tag_fits(0, 0.3, 500.0), "no cores, the tag always fits");
        // Minimum window (1060 × 680): the real 130 px column leaves too little room, so the tag
        // gives way and the block narrows so block, gap and the bare 92 px column share the box.
        let s = 1060.0 / DESIGN_W;
        assert!(!tag_fits(32, s, 130.0));
        assert!(tag_fits(32, s, 92.0));
        let Some((cols, cell, width)) = core_block(32, s, 92.0) else {
            panic!("32 cores fit beside the bare clock at the minimum window");
        };
        assert!(cols == 16 && cell >= MIN_CELL_W && width < CORE_BLOCK * s);
        assert!(width + CLOCK_GAP * s + 92.0 <= CLOCK_DOCK[2] * s + 1e-3);
        // Too little room: the cells narrow down to MIN_CELL_W; only "no cores" hides the block.
        assert!(core_block(8, s, 160.0).is_some());
        let Some((cols, cell, width)) = core_block(32, s, 160.0) else {
            panic!("32 cores keep their block beside a wide clock");
        };
        assert!(cols == 16 && close(cell, MIN_CELL_W));
        assert!(close(width, 16.0 * MIN_CELL_W + CELL_GAP * 15.0));
        assert!(core_block(32, 0.38, 0.0).is_some());
    }

    #[test]
    fn orbital_hub_title_text_scales_below_the_default_stage() {
        assert_eq!(title_k(1.0), 1.0);
        assert_eq!(title_k(0.7), 1.0);
        assert!(close(title_k(1060.0 / 1920.0), 0.7887));
        assert_eq!(title_k(0.2), DOCK_TEXT_MIN);
    }

    #[test]
    fn orbital_hub_deadband_holds_jitter() {
        assert_eq!(deadband(None, Some(41.4), 1.5), Some(41.0));
        assert_eq!(deadband(Some(41.0), Some(42.4), 1.5), Some(41.0));
        assert_eq!(deadband(Some(41.0), Some(42.6), 1.5), Some(43.0));
        assert_eq!(deadband(Some(41.0), None, 1.5), None);
        assert_eq!(deadband(Some(41.0), Some(f32::NAN), 1.5), None);
    }

    #[test]
    fn orbital_hub_stage_refits_on_resize() {
        let old = stage_size([1346.0, 853.0], SHELL_INSET);
        let new = stage_size([1060.0, 680.0], SHELL_INSET);
        assert_eq!(old, [1346.0, 789.0]);
        assert_eq!(new, [1060.0, 616.0]);
        assert!(close(Stage::new(new[0], new[1]).s, 1060.0 / DESIGN_W));
        // Any size change, even 1 px, yields another cache key: every unit path is rebuilt.
        let key = |[w, h]: [f32; 2]| Stage::new(w, h);
        assert_ne!(key(old), key(new));
        assert_ne!(key(stage_size([1347.0, 853.0], SHELL_INSET)), key(old));
        assert_ne!(key(stage_size([1346.0, 854.0], SHELL_INSET)), key(old));
        assert_eq!(key(stage_size([1346.0, 853.0], SHELL_INSET)), key(old));
        // The prepaint refits when the chrome around the stage changed, not on layout rounding.
        assert!(!refit(SHELL_INSET, [0.0, 64.57]));
        assert!(refit(SHELL_INSET, [0.0, 104.0]));
        assert_eq!(stage_size([1060.0, 680.0], [0.0, 104.0]), [1060.0, 576.0]);
        assert_eq!(stage_size([200.0, 100.0], SHELL_INSET), MIN_STAGE);
    }

    #[test]
    fn orbital_hub_posed_rest_paths_match_posed_points() {
        let stage = Stage::new(1346.0, 789.0);
        let poses = [
            Pose::REST,
            Pose {
                spin: -35.0,
                scale: 0.4,
                slide: [-26.0, 22.0],
                hub: [0.86, 0.7052],
            },
            Pose {
                spin: 80.0,
                scale: 1.0,
                slide: [0.0; 2],
                hub: [0.93, 0.9],
            },
        ];
        for pose in poses {
            for off in [[0.0; 2], [3.0, -4.5]] {
                let map = pose.on_stage(stage, off);
                for p in [PIVOT, [120.0, 80.0], [1800.0, 1000.0]] {
                    let (a, b) = (map.apply(stage.px(p)), stage.px(pose.apply(p, off)));
                    assert!((a[0] - b[0]).abs() < 1e-2 && (a[1] - b[1]).abs() < 1e-2);
                }
            }
        }
        let rest = Pose::REST.on_stage(stage, [0.0; 2]);
        assert_eq!((rest.m, rest.t), ([1.0, 0.0, 0.0, 1.0], [0.0; 2]), "rest is the identity");
    }

    #[test]
    fn orbital_hub_hover_slot_tracks_one_owner() {
        let mut slot = None;
        assert!(hover_slot(&mut slot, 3, true));
        assert!(!hover_slot(&mut slot, 3, true));
        assert!(!hover_slot(&mut slot, 5, false), "leaving another slot keeps the owner");
        assert!(hover_slot(&mut slot, 3, false));
        assert_eq!(slot, None);
    }

    #[test]
    fn orbital_hub_compact_cpu_name_strips_marketing() {
        assert_eq!(
            compact_cpu_name("AMD Ryzen 9 9950X3D 16-Core Processor").as_ref(),
            "AMD RYZEN 9 9950X3D"
        );
        assert_eq!(compact_cpu_name("   ").as_ref(), "UNKNOWN CPU");
        assert_eq!(compact_cpu_name("处理器处理器处理器处理器处理器处理器处理器处理器处理器").chars().count(), 26);
    }

    #[test]
    fn orbital_hub_top_key_icons_take_the_ink_in_light_mode() {
        let top = |t: f32, hold: f32, dim: f32| UnitLook {
            look: Look::Top { t, hold, dim },
            ..UnitLook::PLAIN
        };
        let (light, dark) = (Ef::light(), Ef::dark());
        let mut icons = 0;
        for key in KEYS.iter().filter(|k| k.kind == KeyKind::Top) {
            let Some(unit) = UNITS.get(key.unit) else {
                panic!("{} points past UNITS", key.id);
            };
            for layer in unit_layers(unit) {
                let rest = hsla(layer.rgb, layer.alpha);
                let hot = hsla(layer.rgb_hot, layer.alpha);
                // (hover, hold, dim): rest, hover, latched, busy, and both easing.
                for (t, hold, dim) in [
                    (0.0, 0.0, 0.0),
                    (0.5, 0.0, 0.0),
                    (1.0, 1.0, 0.0),
                    (0.5, 1.0, 1.0),
                    (0.2, 0.6, 0.5),
                ] {
                    let look = top(t, hold, dim);
                    let on_light = layer_color(layer, false, &look, 1.0, light);
                    let on_dark = layer_color(layer, false, &look, 1.0, dark);
                    match layer.role {
                        Role::Icon => {
                            icons += 1;
                            let a = layer.alpha + (motion::BLINK_DIM - layer.alpha) * dim;
                            assert_eq!(on_light, Some(light.ink.alpha(a)), "{} light", key.id);
                            let mixed = motion::mix(rest, hot, t);
                            assert_eq!(on_dark, Some(mixed.alpha(a)), "{} dark", key.id);
                        }
                        // The underline keeps #6C6C6C -> yellow_line, held hot while busy / latched.
                        Role::Static => {
                            let line = Some(motion::mix(rest, hot, t.max(hold)));
                            assert_eq!(layer.rgb_hot, 0xFA_E701, "{}", key.id);
                            assert_eq!((on_light, on_dark), (line, line), "{}", key.id);
                        }
                        _ => {}
                    }
                }
            }
        }
        assert_eq!(icons, 3 * 5, "one icon layer per Top key");
    }

    #[test]
    fn orbital_hub_painter_order_runs_back_to_front() {
        let meta = orbital_meta();
        let mut prev = f32::NEG_INFINITY;
        for kind in FocusPrism::PAINTER_ORDER {
            let Some(m) = meta.module_by_index(kind.model_index()) else {
                panic!("{} missing from orbital_meta.json", kind.title());
            };
            let v = m.anchor[1];
            assert!(v >= prev - 0.05, "{} paints over a unit in front of it", kind.title());
            prev = v;
        }
    }

    fn telemetry(
        cpu_pct: f32,
        gpu_pct: Option<f32>,
        disk_pct: Option<f32>,
        cpu_temp: Option<f32>,
    ) -> OrbitalTelemetry {
        OrbitalTelemetry {
            cpu_pct,
            mem_pct: 0.0,
            gpu_pct,
            disk_pct,
            cpu_temp,
            gpu_temp: None,
            cpu_power: None,
            per_core: Arc::from([]),
        }
    }

    #[test]
    fn orbital_hub_line_loads_follow_the_telemetry() {
        let [cpu, gpu, disk, thermal] =
            line_loads(&telemetry(50.0, Some(25.0), Some(100.0), Some(60.0)));
        assert!(close(cpu, 0.5) && close(gpu, 0.25) && close(disk, 1.0), "loads are pct / 100");
        assert!(close(thermal, 0.5), "THERMAL is (cpu_temp - 35) / 50");
        // No GPU or disk reading: idle; no temperature: cooling follows the CPU load.
        let [cpu, gpu, disk, thermal] = line_loads(&telemetry(40.0, None, None, None));
        assert!(close(cpu, 0.4) && gpu == 0.0 && disk == 0.0 && close(thermal, 0.4));
        // Clamped to 0..=1.
        assert_eq!(line_loads(&telemetry(100.0, None, None, Some(120.0)))[3], 1.0);
        assert_eq!(line_loads(&telemetry(100.0, None, None, Some(20.0)))[3], 0.0);
    }

    #[test]
    fn orbital_hub_units_behind_the_core_paint_first() {
        let behind = FocusPrism::PAINTER_ORDER.map(FocusPrism::behind_core);
        assert_eq!(behind, [true, true, false, false], "CPU, THERMAL, then the core, DISK, GPU");
        let meta = orbital_meta();
        for kind in FocusPrism::PAINTER_ORDER {
            let Some(belt) = meta.belt_by_index(kind.model_index()) else {
                panic!("{} has no conveyor in orbital_meta.json", kind.title());
            };
            assert_eq!(belt.back, kind.behind_core(), "{} and its conveyor", kind.title());
        }
    }

    #[test]
    fn orbital_hub_bake_px_counts_from_the_nearest_device_pixel() {
        // The stage corner sits on a device pixel.
        let [x, y] = bake_px([10.0, 20.0], [0.0, 40.0], 1.75);
        assert!(close(x, 17.5) && close(y, 35.0), "{x} {y}");
        // It does not: the bake starts at the device pixel nearest to it.
        let [x, y] = bake_px([10.0, 20.0], [0.3, 40.0], 1.75);
        assert!(close(x, 17.025) && close(y, 35.0), "{x} {y}");
    }

    #[test]
    fn orbital_hub_bake_rings_land_on_the_vector_rest_path() {
        let Some(layer) = UNITS
            .iter()
            .find_map(|u| unit_layers(u).iter().find(|l| l.rings > 0))
        else {
            panic!("no unit has a layer with a ring");
        };
        let stage = Stage::new(1346.0, 789.0);
        let (origin, dpr) = ([0.0, 40.0], 1.75);
        let f = Frame {
            stage,
            s: DEPLOY_END,
            r: None,
            hub: [1.0; 2],
            sway: [0.0; 2],
            dpr,
        };
        // As `bake_job` places a body layer of a unit at rest with no lift.
        let m = Pose::REST.on_stage(stage, UnitLook::PLAIN.lift);
        let rings = bake_rings(layer, |p| m.apply(stage.px(p)), f.shift(layer.sway), origin, dpr);
        let Some(path) = layer_path(layer, |p| stage.px(p)) else {
            panic!("the layer's rest path builds");
        };
        // Both on the device: the bake from the pixel nearest the stage corner, the vector path
        // moved by the corner and scaled by the device pixel ratio.
        let corner = origin.map(|o| (o * dpr).round());
        let baked = poly_bounds(rings.iter().flatten().map(|p| [p[0] + corner[0], p[1] + corner[1]]));
        let edges = |b: Bounds<Pixels>| {
            let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
            [x0, y0, x0 + f32::from(b.size.width), y0 + f32::from(b.size.height)]
        };
        let [px0, py0, px1, py1] = edges(path.bounds);
        let vector = [
            (px0 + origin[0]) * dpr,
            (py0 + origin[1]) * dpr,
            (px1 + origin[0]) * dpr,
            (py1 + origin[1]) * dpr,
        ];
        for (got, want) in edges(baked).into_iter().zip(vector) {
            assert!((got - want).abs() < 0.01, "bake edge {got}, vector edge {want}");
        }
    }
}
