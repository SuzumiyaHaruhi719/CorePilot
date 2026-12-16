//! Unit 02 (`// HARDWARE BAY`) — GPU engine: model hero with docked telemetry, NVML/NVAPI
//! overclock knob blocks, crash-guard banners and profile persistence.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use corepilot_core::gpu::{self, GpuOcInfo, GpuOcSettings};
use corepilot_core::gpu_guard;
use corepilot_core::nvapi_oc::{self, VfCurveSnapshot};
use corepilot_core::sensors::SensorSample;
use corepilot_core::store::{GpuProfile, GpuProfilesState};
use corepilot_core::{
    CoreEvent, CoreRuntime, GpuOcBlock, SessionState, StoreSection, sampler, ui_visibility,
};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChip, EfConfirmBar, EfEmpty, EfHazardBanner,
    EfInput, EfNumeral, EfPanel, EfPlate, EfProgress, EfReadout, EfScrim, EfSlider, EfStat,
    EfTagPair, EfText, EfToggle, EfTone, PlateSize, ProgressKind, ef_text, shape,
};
use corepilot_theme::{Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, ClickEvent, ContentMask, Context,
    Corners, CursorStyle, Div, Edges, Entity, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Path, PathBuilder, Pixels,
    Point, Render, RenderImage, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, canvas,
    div, fill, point, px, quad, size,
};

use crate::app_model::CorePilotGlobal;
use crate::model_assets::{
    ModelAssetId, ModelCacheGlobal, OrbitalAnimMeta, compute_fitted_bounds,
    compute_subrect_bounds, gpu_meta, paint_anim_cell, paint_fitted_model, project_uv,
};

/// Die temperature from which readouts turn `danger`.
const GPU_HOT_C: f32 = 85.0;
/// One knob block in the OC wing: 50 px plate + 34 px slider strip + 6 px stack gap.
const KNOB_STRIDE: f32 = 90.0;
/// Inline V/F curve preview height under the voltage-cap slider strip.
const VF_CHART_H: f32 = 104.0;
const VF_PAD_L: f32 = 38.0;
const VF_PAD_R: f32 = 10.0;
const VF_PAD_T: f32 = 16.0;
const VF_PAD_B: f32 = 18.0;
/// Body regions rise in from below after the chamber header (G2).
const ENTER_FROM: (f32, f32) = (0.0, motion::ENTER_RISE);
const ENTER_DELAY_MS: u64 = 120;
const GIB: f64 = 1_073_741_824.0;
/// Clickable hardware zones of the model, in hit-test order.
const ZONES: [&str; 4] = ["power", "die", "vram", "fans"];
/// Selection corner marks travel in from this far outside the zone (as `EfCornerBrackets`).
const SELECT_TRAVEL: f32 = 8.0;

#[derive(Clone, Copy, PartialEq)]
struct SliderBoundsCache {
    power_min: f32,
    power_max: f32,
    core_min: i32,
    core_max: i32,
    volt_cap_min: u32,
    volt_cap_max: u32,
    mem_min: i32,
    mem_max: i32,
    temp_min: u32,
    temp_max: u32,
}

impl Default for SliderBoundsCache {
    fn default() -> Self {
        Self {
            power_min: 100.0,
            power_max: 450.0,
            core_min: -500,
            core_max: 1000,
            volt_cap_min: 750,
            volt_cap_max: 1150,
            mem_min: -2000,
            mem_max: 3000,
            temp_min: 50,
            temp_max: 90,
        }
    }
}

#[derive(Default)]
struct VfChartPaths {
    bounds: Bounds<Pixels>,
    curve_gen: u64,
    core_offset_mhz: i32,
    cap_mv: Option<u32>,
    v_min: u32,
    v_max: u32,
    f_min: u32,
    f_max: u32,
    stock_stroke: Option<Path<Pixels>>,
    draft_area: Option<Path<Pixels>>,
    draft_stroke: Option<Path<Pixels>>,
    knee_pt: Option<(f32, f32)>,
}

#[derive(Clone, PartialEq, Eq)]
enum GpuBusyOp {
    ApplyDraft,
    ApplyProfile(String),
    Reset,
}

pub struct HwGpuView {
    rt: Arc<CoreRuntime>,
    active: Arc<AtomicBool>,
    sub_view: usize, // 0 = OC Controls, 1 = Profiles

    gpu_info: GpuOcInfo,
    vf_curve: VfCurveSnapshot,
    vf_points: Arc<[nvapi_oc::VfPoint]>,
    vf_curve_gen: u64,
    vf_loaded: bool,
    sensors: Arc<SensorSample>,
    last_sensors_gen: u64,
    session: SessionState,
    /// Crash-guard block and startup error as last shown: kept while their banners leave.
    guard_block: motion::Lingering<GpuOcBlock>,
    start_err: motion::Lingering<String>,
    profiles: GpuProfilesState,
    bounds_cache: SliderBoundsCache,
    seeded_from_hw: bool,

    // Per-knob enable toggles (determine which knobs are sent in GpuOcSettings)
    power_on: bool,
    core_off_on: bool,
    volt_cap_on: bool,
    volt_boost_on: bool,
    mem_off_on: bool,
    temp_on: bool,

    // Draft OC controls (applied ONLY when clicking Apply — never per-pixel drag!)
    power_limit_w: f32,
    core_offset_mhz: i32,
    voltage_limit_mv: u32,
    voltage_boost_pct: u32,
    mem_offset_mhz: i32,
    temp_limit_c: u32,
    fan_auto: bool,
    fan_speed_pct: u32,

    // Interactive V/F curve preview cache + drag state
    vf_canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    vf_dragging: bool,
    vf_paths: Rc<RefCell<VfChartPaths>>,

    // Profile Save-As + Confirmations + Feedback
    save_as_open: bool,
    profile_name_input: Entity<InputState>,
    reset_confirm_open: bool,
    delete_confirm_profile: motion::Lingering<(String, String)>,
    busy: bool,
    busy_op: Option<GpuBusyOp>,
    feedback: Option<(SharedString, bool)>,
    feedback_seq: u64,

    // Direct 3D hardware zone interaction + OC wing scroll focus
    hovered_zone: Option<&'static str>,
    selected_zone: Option<&'static str>,
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    oc_scroll: ScrollHandle,

    // Sticky hysteresis deadband caches (>=1°C, >=2W, >=2%) preventing .5 boundary jitter on glides
    q_temp_c: Cell<Option<f32>>,
    q_power_w: Cell<Option<f32>>,
    q_fan_pct: Cell<Option<f32>>,
    q_vram_pct: Cell<f32>,

    /// Rotor atlas phase (0..1 = one blade pitch), when it last moved, and the redraw of its next
    /// cell.
    rotor_phase: Cell<f32>,
    rotor_last: Cell<Option<Instant>>,
    rotor_tick: Cell<Option<Task<()>>>,

    _poll_task: Task<()>,
    /// Wakes the poller parked while the chamber is not shown (`set_active`).
    wake_poll: async_channel::Sender<()>,
    _event_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

type ShownSensors = (
    Option<f32>,
    Option<f32>,
    Option<f32>,
    (Option<u64>, Option<u64>),
    Option<String>,
);

impl HwGpuView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let sensors = sampler::sensors_snapshot();
        let last_sensors_gen = sampler::sensors_generation();
        let session = rt.session_state();
        let profiles = rt.gpu_profiles();

        let active_profile_settings = profiles
            .active_id
            .as_deref()
            .and_then(|id| profiles.profiles.iter().find(|p| p.id == id))
            .map(|p| p.settings.clone());
        let has_active_profile = active_profile_settings.is_some();
        let active_settings = active_profile_settings.unwrap_or_default();

        let power_on = if has_active_profile {
            active_settings.power_limit_w.is_some()
        } else {
            true
        };
        let core_off_on = if has_active_profile {
            active_settings.core_offset_mhz.is_some()
        } else {
            true
        };
        let volt_cap_on = if has_active_profile {
            active_settings.voltage_limit_mv.is_some()
        } else {
            false
        };
        let volt_boost_on = if has_active_profile {
            active_settings.voltage_boost_pct.is_some()
        } else {
            false
        };
        let mem_off_on = if has_active_profile {
            active_settings.mem_offset_mhz.is_some()
        } else {
            true
        };
        let temp_on = if has_active_profile {
            active_settings.temp_limit_c.is_some()
        } else {
            true
        };

        let bounds = SliderBoundsCache::default();
        let power_limit_w = active_settings
            .power_limit_w
            .map(|w| w as f32)
            .unwrap_or(300.0)
            .clamp(bounds.power_min, bounds.power_max);
        let core_offset_mhz = active_settings
            .core_offset_mhz
            .unwrap_or(0)
            .clamp(bounds.core_min, bounds.core_max);
        let voltage_limit_mv = active_settings
            .voltage_limit_mv
            .unwrap_or(950)
            .clamp(bounds.volt_cap_min, bounds.volt_cap_max);
        let voltage_boost_pct = active_settings.voltage_boost_pct.unwrap_or(0).min(100);
        let mem_offset_mhz = active_settings
            .mem_offset_mhz
            .unwrap_or(0)
            .clamp(bounds.mem_min, bounds.mem_max);
        let temp_limit_c = active_settings
            .temp_limit_c
            .unwrap_or(83)
            .clamp(bounds.temp_min, bounds.temp_max);
        let fan_auto = active_settings.fan_speed_pct.is_none();
        let fan_speed_pct = active_settings.fan_speed_pct.unwrap_or(55).clamp(20, 100);

        let profile_name_input = cx.new(|cx| InputState::new(window, cx));

        let mut base_subs = Vec::new();
        base_subs.push(cx.subscribe_in(
            &profile_name_input,
            window,
            |this, _, ev, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.save_profile_as(cx);
                }
            },
        ));

        // Async 1 Hz NVML/NVAPI snapshot poller via Tokio blocking pool (dropped on unmount).
        // Parks on the wake channel while inactive (chamber switched away); skips polling while
        // occluded/minimized.
        let active = Arc::new(AtomicBool::new(true));
        let active_poll = Arc::clone(&active);
        let (wake_poll, wake_rx) = async_channel::bounded::<()>(1);
        let rt_poll = Arc::clone(&rt);
        let poll_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                if !active_poll.load(Ordering::Relaxed) {
                    if wake_rx.recv().await.is_err() {
                        break;
                    }
                    continue;
                }
                if ui_visibility::ui_occluded() {
                    cx.background_executor()
                        .timer(Duration::from_millis(1000))
                        .await;
                    continue;
                }
                let (tx, rx) = async_channel::bounded::<GpuOcInfo>(1);
                rt_poll.spawn_bg(async move {
                    let info = gpu::gpu_oc_info().await;
                    let _ = tx.send(info).await;
                });
                let fetched = rx.recv().await.ok();

                let keep_going = this
                    .update_in(cx, |view, _, cx| {
                        let mut dirty = false;
                        if let Some(info) = fetched {
                            dirty = gpu_info_changed(&view.gpu_info, &info);
                            view.gpu_info = info;
                            if view.gpu_info.available {
                                dirty |= view.sync_hardware_slider_bounds();
                                if view.gpu_info.supports_voltage_cap && !view.vf_loaded {
                                    view.vf_loaded = true;
                                    view.refresh_vf_curve_bg(cx);
                                }
                            }
                        }
                        let sg = sampler::sensors_generation();
                        if sg != view.last_sensors_gen {
                            view.last_sensors_gen = sg;
                            let shown = view.shown_sensor_values();
                            view.sensors = sampler::sensors_snapshot();
                            dirty |= view.shown_sensor_values() != shown;
                        }
                        if dirty {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
            }
        });

        let mut rx = rt.subscribe_events();
        let event_task = cx.spawn(async move |this, cx| {
            loop {
                match rx.recv().await {
                    Ok(CoreEvent::GpuStartupStatusChanged)
                    | Ok(CoreEvent::StoreChanged(StoreSection::GpuProfiles)) => {
                        let ok = this
                            .update(cx, |view, cx| view.refresh_from_runtime(cx))
                            .is_ok();
                        if !ok {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if e.to_string().contains("closed") {
                            break;
                        }
                    }
                }
            }
        });

        Self {
            rt,
            active,
            sub_view: 0,
            gpu_info: GpuOcInfo::default(),
            vf_curve: VfCurveSnapshot::default(),
            vf_points: Arc::from([]),
            vf_curve_gen: 0,
            vf_loaded: false,
            sensors,
            last_sensors_gen,
            session,
            guard_block: motion::Lingering::new(),
            start_err: motion::Lingering::new(),
            profiles,
            bounds_cache: bounds,
            seeded_from_hw: false,
            power_on,
            core_off_on,
            volt_cap_on,
            volt_boost_on,
            mem_off_on,
            temp_on,
            power_limit_w,
            core_offset_mhz,
            voltage_limit_mv,
            voltage_boost_pct,
            mem_offset_mhz,
            temp_limit_c,
            fan_auto,
            fan_speed_pct,
            vf_canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            vf_dragging: false,
            vf_paths: Rc::new(RefCell::new(VfChartPaths::default())),
            save_as_open: false,
            profile_name_input,
            reset_confirm_open: false,
            delete_confirm_profile: motion::Lingering::new(),
            busy: false,
            busy_op: None,
            feedback: None,
            feedback_seq: 0,
            hovered_zone: None,
            selected_zone: None,
            stage_bounds: Rc::new(Cell::new(Bounds::default())),
            oc_scroll: ScrollHandle::new(),
            q_temp_c: Cell::new(None),
            q_power_w: Cell::new(None),
            q_fan_pct: Cell::new(None),
            q_vram_pct: Cell::new(-1.0),
            rotor_phase: Cell::new(0.0),
            rotor_last: Cell::new(None),
            rotor_tick: Cell::new(None),
            _poll_task: poll_task,
            wake_poll,
            _event_task: event_task,
            _subscriptions: base_subs,
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if !active {
            self.vf_dragging = false;
        }
        let prev = self.active.swap(active, Ordering::Relaxed);
        if !prev && active {
            // Full channel = a wake is already pending.
            let _ = self.wake_poll.try_send(());
            cx.notify();
        }
    }

    pub fn set_sub_view(&mut self, ix: usize, cx: &mut Context<Self>) {
        let next = ix.min(1);
        if self.sub_view != next {
            self.sub_view = next;
            cx.notify();
        }
    }

    pub fn sub_view(&self) -> usize {
        self.sub_view
    }

    fn set_feedback(&mut self, msg: impl Into<SharedString>, ok: bool) {
        self.feedback = Some((msg.into(), ok));
        self.feedback_seq = self.feedback_seq.wrapping_add(1);
    }

    /// Re-reads the crash-guard state and the profiles; re-renders only when what the page shows changed.
    fn refresh_from_runtime(&mut self, cx: &mut Context<Self>) {
        let session = self.rt.session_state();
        let profiles = self.rt.gpu_profiles();
        let changed = session.gpu_oc_block != self.session.gpu_oc_block
            || session.gpu_startup_error != self.session.gpu_startup_error
            || profiles != self.profiles;
        self.session = session;
        self.profiles = profiles;
        if changed {
            cx.notify();
        }
    }

    /// Everything the page can show from the sampler (NVML wins where it reads): equal means no re-render.
    fn shown_sensor_values(&self) -> ShownSensors {
        let name = if self.gpu_info.name.is_empty() {
            self.sensors.gpu_name.clone()
        } else {
            None
        };
        (
            self.effective_temp(),
            self.effective_power(),
            self.effective_util(),
            self.effective_vram(),
            name,
        )
    }

    fn refresh_vf_curve_bg(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::bounded::<VfCurveSnapshot>(1);
        self.rt.spawn_bg(async move {
            let vf = gpu::gpu_vf_curve().await;
            let _ = tx.send(vf).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(vf) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    let changed = view.vf_curve != vf;
                    view.vf_points = Arc::from(vf.points.as_slice());
                    view.vf_curve = vf;
                    view.vf_curve_gen = view.vf_curve_gen.wrapping_add(1);
                    if view.vf_curve.supported
                        && view.vf_curve.cap_max_mv > view.vf_curve.cap_min_mv
                    {
                        view.bounds_cache.volt_cap_min = view.vf_curve.cap_min_mv;
                        view.bounds_cache.volt_cap_max = view.vf_curve.cap_max_mv;
                        view.voltage_limit_mv = view.voltage_limit_mv.clamp(
                            view.bounds_cache.volt_cap_min,
                            view.bounds_cache.volt_cap_max,
                        );
                    }
                    if changed {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Adopts real NVML/NVAPI constraints once they arrive so slider min/max match hardware.
    /// Returns true when the drafts or the bounds changed.
    fn sync_hardware_slider_bounds(&mut self) -> bool {
        let info = &self.gpu_info;
        let next = SliderBoundsCache {
            power_min: if info.supports_power_limit && info.power_limit_max_w > info.power_limit_min_w {
                info.power_limit_min_w.round() as f32
            } else {
                self.bounds_cache.power_min
            },
            power_max: if info.supports_power_limit && info.power_limit_max_w > info.power_limit_min_w {
                info.power_limit_max_w.round() as f32
            } else {
                self.bounds_cache.power_max
            },
            core_min: if info.core_offset_max_mhz > info.core_offset_min_mhz {
                info.core_offset_min_mhz
            } else {
                self.bounds_cache.core_min
            },
            core_max: if info.core_offset_max_mhz > info.core_offset_min_mhz {
                info.core_offset_max_mhz
            } else {
                self.bounds_cache.core_max
            },
            volt_cap_min: if info.supports_voltage_cap
                && info.voltage_cap_max_mv > info.voltage_cap_min_mv
            {
                info.voltage_cap_min_mv
            } else {
                self.bounds_cache.volt_cap_min
            },
            volt_cap_max: if info.supports_voltage_cap
                && info.voltage_cap_max_mv > info.voltage_cap_min_mv
            {
                info.voltage_cap_max_mv
            } else {
                self.bounds_cache.volt_cap_max
            },
            mem_min: if info.mem_offset_max_mhz > info.mem_offset_min_mhz {
                info.mem_offset_min_mhz
            } else {
                self.bounds_cache.mem_min
            },
            mem_max: if info.mem_offset_max_mhz > info.mem_offset_min_mhz {
                info.mem_offset_max_mhz
            } else {
                self.bounds_cache.mem_max
            },
            temp_min: if info.supports_temp_limit && info.temp_limit_max_c > info.temp_limit_min_c {
                info.temp_limit_min_c
            } else {
                self.bounds_cache.temp_min
            },
            temp_max: if info.supports_temp_limit && info.temp_limit_max_c > info.temp_limit_min_c {
                info.temp_limit_max_c
            } else {
                self.bounds_cache.temp_max
            },
        };

        let seeding = !self.seeded_from_hw;
        if seeding {
            self.seeded_from_hw = true;
            if self.profiles.active_id.is_none() {
                self.power_on &= info.supports_power_limit;
                self.core_off_on &= info.supports_clock_offset;
                self.mem_off_on &= info.supports_clock_offset;
                self.temp_on &= info.supports_temp_limit;
                if let Some(cap) = info.active_voltage_cap_mv.filter(|_| info.supports_voltage_cap)
                {
                    self.volt_cap_on = true;
                    self.voltage_limit_mv = cap.clamp(next.volt_cap_min, next.volt_cap_max);
                } else {
                    self.volt_cap_on = false;
                }
                if info.supports_voltage_boost && info.voltage_boost_pct > 0 {
                    self.volt_boost_on = true;
                    self.voltage_boost_pct = info.voltage_boost_pct.min(100);
                } else {
                    self.volt_boost_on = false;
                }
                if info.supports_power_limit && info.power_limit_w > 0.0 {
                    self.power_limit_w =
                        (info.power_limit_w as f32).clamp(next.power_min, next.power_max);
                }
                if info.supports_temp_limit && info.temp_limit_c > 0 {
                    self.temp_limit_c = info.temp_limit_c.clamp(next.temp_min, next.temp_max);
                }
            }
        }

        let rebound = next != self.bounds_cache;
        if rebound {
            self.bounds_cache = next;
            self.power_limit_w = self.power_limit_w.clamp(next.power_min, next.power_max);
            self.core_offset_mhz = self.core_offset_mhz.clamp(next.core_min, next.core_max);
            self.voltage_limit_mv = self
                .voltage_limit_mv
                .clamp(next.volt_cap_min, next.volt_cap_max);
            self.mem_offset_mhz = self.mem_offset_mhz.clamp(next.mem_min, next.mem_max);
            self.temp_limit_c = self.temp_limit_c.clamp(next.temp_min, next.temp_max);
        }
        seeding || rebound
    }

    fn current_draft_settings(&self) -> GpuOcSettings {
        GpuOcSettings {
            power_limit_w: (self.power_on && self.gpu_info.supports_power_limit)
                .then_some(f64::from(self.power_limit_w)),
            core_clock_min_mhz: None,
            core_clock_max_mhz: None,
            mem_clock_min_mhz: None,
            mem_clock_max_mhz: None,
            fan_speed_pct: if self.gpu_info.supports_fan_control && !self.fan_auto {
                Some(self.fan_speed_pct.clamp(20, 100))
            } else {
                None
            },
            temp_limit_c: (self.temp_on && self.gpu_info.supports_temp_limit)
                .then_some(self.temp_limit_c),
            core_offset_mhz: (self.core_off_on && self.gpu_info.supports_clock_offset)
                .then_some(self.core_offset_mhz),
            mem_offset_mhz: (self.mem_off_on && self.gpu_info.supports_clock_offset)
                .then_some(self.mem_offset_mhz),
            voltage_limit_mv: (self.volt_cap_on && self.gpu_info.supports_voltage_cap)
                .then_some(self.voltage_limit_mv),
            voltage_boost_pct: (self.volt_boost_on && self.gpu_info.supports_voltage_boost)
                .then_some(self.voltage_boost_pct.min(100)),
        }
    }

    fn load_settings_into_draft(&mut self, settings: &GpuOcSettings, cx: &mut Context<Self>) {
        let b = self.bounds_cache;
        self.vf_dragging = false;
        self.power_on = settings.power_limit_w.is_some();
        if let Some(pw) = settings.power_limit_w {
            self.power_limit_w = (pw as f32).clamp(b.power_min, b.power_max);
        }
        self.core_off_on = settings.core_offset_mhz.is_some();
        if let Some(co) = settings.core_offset_mhz {
            self.core_offset_mhz = co.clamp(b.core_min, b.core_max);
        }
        self.volt_cap_on = settings.voltage_limit_mv.is_some();
        if let Some(vl) = settings.voltage_limit_mv {
            self.voltage_limit_mv = vl.clamp(b.volt_cap_min, b.volt_cap_max);
        }
        self.volt_boost_on = settings.voltage_boost_pct.is_some();
        if let Some(vb) = settings.voltage_boost_pct {
            self.voltage_boost_pct = vb.min(100);
        }
        self.mem_off_on = settings.mem_offset_mhz.is_some();
        if let Some(mo) = settings.mem_offset_mhz {
            self.mem_offset_mhz = mo.clamp(b.mem_min, b.mem_max);
        }
        self.temp_on = settings.temp_limit_c.is_some();
        if let Some(tl) = settings.temp_limit_c {
            self.temp_limit_c = tl.clamp(b.temp_min, b.temp_max);
        }
        match settings.fan_speed_pct {
            Some(pct) => {
                self.fan_auto = false;
                self.fan_speed_pct = pct.clamp(20, 100);
            }
            None => {
                self.fan_auto = true;
            }
        }
        cx.notify();
    }

    fn apply_settings_bg(
        &mut self,
        settings: GpuOcSettings,
        target_profile: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        if settings == GpuOcSettings::default() {
            self.set_feedback(
                tf(
                    lang,
                    "请至少启用一项显卡超频控制再应用",
                    "Enable at least one GPU OC control before applying",
                ),
                false,
            );
            cx.notify();
            return;
        }
        self.busy = true;
        self.busy_op = Some(match &target_profile {
            Some((pid, _)) => GpuBusyOp::ApplyProfile(pid.clone()),
            None => GpuBusyOp::ApplyDraft,
        });
        self.set_feedback(
            tf(lang, "正在写入 NVML / NVAPI 硬件参数...", "Applying to GPU..."),
            true,
        );
        cx.notify();

        let rt_bg = Arc::clone(&self.rt);
        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        self.rt.spawn_bg(async move {
            let res = rt_bg.gpu_apply(settings).await;
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.busy = false;
                    view.busy_op = None;
                    view.refresh_vf_curve_bg(cx);
                    match res {
                        Ok(()) => {
                            if let Some((pid, pname)) = target_profile {
                                view.rt.update_gpu_profiles(|gp| {
                                    gp.active_id = Some(pid);
                                });
                                view.profiles = view.rt.gpu_profiles();
                                view.set_feedback(
                                    format!(
                                        "{} 「{pname}」",
                                        tf(lang, "已应用超频方案", "Applied profile")
                                    ),
                                    true,
                                );
                            } else {
                                view.set_feedback(
                                    tf(lang, "超频参数已应用至显卡", "GPU OC applied"),
                                    true,
                                );
                            }
                        }
                        Err(e) => {
                            view.set_feedback(
                                format!("{}: {e}", tf(lang, "应用失败", "Apply failed")),
                                false,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn reset_gpu_bg(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.reset_confirm_open = false;
        self.busy = true;
        self.busy_op = Some(GpuBusyOp::Reset);
        cx.notify();

        let rt_bg = Arc::clone(&self.rt);
        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        self.rt.spawn_bg(async move {
            let res = rt_bg.gpu_reset().await;
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.busy = false;
                    view.busy_op = None;
                    view.refresh_vf_curve_bg(cx);
                    match res {
                        Ok(()) => {
                            view.rt.update_gpu_profiles(|gp| {
                                gp.active_id = None;
                            });
                            view.profiles = view.rt.gpu_profiles();
                            view.core_offset_mhz = 0;
                            view.mem_offset_mhz = 0;
                            view.voltage_boost_pct = 0;
                            view.fan_auto = true;
                            view.core_off_on = false;
                            view.volt_cap_on = false;
                            view.volt_boost_on = false;
                            view.vf_dragging = false;
                            view.mem_off_on = false;
                            view.temp_on = false;
                            view.power_on = view.gpu_info.supports_power_limit;
                            view.rt.clear_gpu_oc_block();
                            view.rt.clear_gpu_startup_error();
                            view.session = view.rt.session_state();
                            view.set_feedback(
                                tf(lang, "已恢复显卡出厂默认设置", "GPU restored to stock"),
                                true,
                            );
                        }
                        Err(e) => {
                            view.set_feedback(
                                format!("{}: {e}", tf(lang, "恢复默认失败", "Reset failed")),
                                false,
                            );
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn save_current_profile(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let settings = self.current_draft_settings();
        if let Some(active_id) = self.profiles.active_id.clone() {
            self.rt.update_gpu_profiles(|gp| {
                if let Some(p) = gp.profiles.iter_mut().find(|p| p.id == active_id) {
                    p.settings = settings;
                }
            });
            self.profiles = self.rt.gpu_profiles();
            self.set_feedback(
                tf(lang, "已更新当前超频方案", "Updated active GPU profile"),
                true,
            );
            cx.notify();
        } else {
            self.save_as_open = true;
            cx.notify();
        }
    }

    fn save_profile_as(&mut self, cx: &mut Context<Self>) {
        // The row stays clickable while it collapses; only an open row saves.
        if !self.save_as_open {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let name = self.profile_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let id = format!(
            "gpu-prof-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
        let settings = self.current_draft_settings();
        self.rt.update_gpu_profiles(|gp| {
            gp.profiles.push(GpuProfile {
                id: id.clone(),
                name: name.clone(),
                settings,
            });
            gp.active_id = Some(id);
        });
        self.profiles = self.rt.gpu_profiles();
        self.save_as_open = false;
        self.set_feedback(
            format!("{} 「{name}」", tf(lang, "已保存方案", "Saved profile")),
            true,
        );
        cx.notify();
    }

    fn delete_profile(&mut self, pid: String, pname: String, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.delete_confirm_profile.set(None);
        self.rt.update_gpu_profiles(|gp| {
            gp.profiles.retain(|p| p.id != pid);
            if gp.active_id.as_deref() == Some(pid.as_str()) {
                gp.active_id = None;
            }
        });
        self.profiles = self.rt.gpu_profiles();
        self.set_feedback(
            format!("{} 「{pname}」", tf(lang, "已删除方案", "Deleted profile")),
            true,
        );
        cx.notify();
    }

    fn effective_temp(&self) -> Option<f32> {
        if self.gpu_info.available && self.gpu_info.temp_valid {
            Some(self.gpu_info.temperature as f32)
        } else {
            self.sensors.gpu_temp
        }
    }

    fn effective_power(&self) -> Option<f32> {
        if self.gpu_info.available && self.gpu_info.power_valid {
            Some(self.gpu_info.power_usage_w as f32)
        } else {
            self.sensors.gpu_power
        }
    }

    fn effective_util(&self) -> Option<f32> {
        if self.gpu_info.available {
            Some(self.gpu_info.utilization_gpu as f32)
        } else {
            self.sensors.gpu_pct
        }
    }

    fn effective_vram(&self) -> (Option<u64>, Option<u64>) {
        if self.gpu_info.available && self.gpu_info.mem_total_bytes > 0 {
            (
                Some(self.gpu_info.mem_used_bytes),
                Some(self.gpu_info.mem_total_bytes),
            )
        } else {
            (self.sensors.vram_used, self.sensors.vram_total)
        }
    }

    fn select_gpu_zone(&mut self, zone: Option<&'static str>, cx: &mut Context<Self>) {
        self.selected_zone = zone;
        if let Some(z) = zone {
            self.sub_view = 0;
            let has_vf = self.vf_curve.supported && !self.vf_curve.points.is_empty();
            self.oc_scroll
                .set_offset(point(px(0.), px(zone_scroll_y(z, has_vf))));
        }
        cx.notify();
    }

    /// Moves the rotors on by the time since their last step at the fan's duty (one blade pitch per
    /// `loop_s` at 100 %; 0 % or no reading stands still) and returns the atlas cell to show. The
    /// page re-renders whole, so it redraws when the next cell is due, not every display frame.
    fn step_rotor(
        &self,
        fan_pct: Option<f32>,
        anim: &OrbitalAnimMeta,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> u32 {
        let frames = anim.frames.max(1) as f32;
        let rate = fan_pct.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0 / anim.loop_s;
        let running = rate > 0.0
            && motion::motion_on(cx)
            && self.active.load(Ordering::Relaxed)
            && (window.is_window_active() || crate::shell::hub_line::capture_running())
            && !ui_visibility::ui_occluded();
        if !running {
            self.rotor_last.set(None);
            self.rotor_tick.take();
            return (self.rotor_phase.get() * frames) as u32 % anim.frames.max(1);
        }
        let now = Instant::now();
        let dt = self.rotor_last.get().map_or(0.0, |last| {
            now.saturating_duration_since(last).as_secs_f32().min(0.25)
        });
        let phase = (self.rotor_phase.get() + dt * rate).fract();
        self.rotor_phase.set(phase);
        self.rotor_last.set(Some(now));
        let cell = (phase * frames).floor();
        let wait = (((cell + 1.0) / frames - phase) / rate).max(0.004);
        self.rotor_tick.set(Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs_f32(wait))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })));
        cell as u32 % anim.frames.max(1)
    }

    fn render_hero(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();

        let asset_id = if ef.dark {
            ModelAssetId::GpuDark
        } else {
            ModelAssetId::GpuLight
        };
        let model_img = ModelCacheGlobal::get_or_request(asset_id, window, cx);

        let raw_temp_c = self.effective_temp();
        let raw_power_w = self.effective_power();
        // G5: a failed fan query reads `—`, never 0 %.
        let raw_fan_pct = (self.gpu_info.available && self.gpu_info.supports_fan_control)
            .then_some(self.gpu_info.fan_speed_pct as f32);
        let (vram_used, vram_total) = self.effective_vram();

        // Sticky hysteresis deadband (>=1°C / >=2W / >=2%) matching OrbitalHub so idle micro-jitter
        // never causes .5 boundary flip-flopping and settles cleanly to 0 FPS at rest.
        let q_temp = update_hysteresis_opt(&self.q_temp_c, raw_temp_c, 1.0);
        let q_power = update_hysteresis_opt(&self.q_power_w, raw_power_w, 2.0);
        let q_fan = update_hysteresis_opt(&self.q_fan_pct, raw_fan_pct, 2.0);
        let raw_vram_pct = (vram_fraction(vram_used, vram_total) * 100.0).clamp(0.0, 100.0);
        let q_vram_pct = {
            let prev = self.q_vram_pct.get();
            if prev < 0.0 || (raw_vram_pct - prev).abs() >= 2.0 {
                let next = raw_vram_pct.round();
                self.q_vram_pct.set(next);
                next
            } else {
                prev
            }
        };

        let temp_c = q_temp.map(|t| motion::glide("gpu-3d-temp", t, window, cx));
        let power_w = q_power.map(|p| motion::glide("gpu-3d-pwr", p, window, cx).max(0.0));
        let fan_pct =
            q_fan.map(|f| motion::glide("gpu-3d-fan", f, window, cx).clamp(0.0, 100.0));
        let (rotor_id, rotor_anim) = if ef.dark {
            (ModelAssetId::GpuRotorDark, &gpu_meta().rotor.dark)
        } else {
            (ModelAssetId::GpuRotorLight, &gpu_meta().rotor.light)
        };
        let rotor_frame = self.step_rotor(fan_pct, rotor_anim, window, cx);
        let rotor = ModelCacheGlobal::get_or_request(rotor_id, window, cx)
            .map(|img| (img, rotor_anim, rotor_frame));
        let vram_frac =
            (motion::glide("gpu-3d-vram", q_vram_pct, window, cx) / 100.0).clamp(0.0, 1.0);

        let temp_text: SharedString = temp_c
            .map(|t| format!("{t:.0}").into())
            .unwrap_or_else(|| "—".into());
        let fan_text: SharedString = fan_pct
            .map(|f| format!("{f:.0}%").into())
            .unwrap_or_else(|| "—".into());
        let pwr_text: SharedString =
            match (power_w, self.gpu_info.available && self.gpu_info.power_limit_w > 0.0) {
                (Some(p), true) => format!("{p:.0} / {:.0}", self.gpu_info.power_limit_w).into(),
                (Some(p), false) => format!("{p:.0}").into(),
                _ => "—".into(),
            };
        let vram_text: Option<SharedString> = match (vram_used, vram_total) {
            (Some(u), Some(t)) if t > 0 => {
                Some(format!("{:.1} / {:.1}", u as f64 / GIB, t as f64 / GIB).into())
            }
            _ => None,
        };
        let gpu_name: SharedString = if !self.gpu_info.name.is_empty() {
            self.gpu_info.name.clone().into()
        } else if let Some(ref name) = self.sensors.gpu_name {
            name.clone().into()
        } else {
            tf(lang, "未检测到独立显卡", "No Dedicated GPU").into()
        };
        let driver_sub: SharedString = if !self.gpu_info.driver_version.is_empty() {
            format!("DRV {}", self.gpu_info.driver_version).into()
        } else {
            tf(lang, "无 NVML 驱动", "NO NVML").into()
        };
        let temp_tone = if temp_c.is_some_and(|t| t >= GPU_HOT_C) {
            EfTone::Danger
        } else {
            EfTone::Neutral
        };

        let zone_hint = self.hovered_zone.or(self.selected_zone).map(|z| {
            let hint = match z {
                "die" => tf(
                    lang,
                    "GPU 核心 · 点击定位核心频率与电压控制",
                    "GPU DIE · CLICK FOR CORE CLOCK & VOLTAGE",
                ),
                "fans" => tf(lang, "双涡轮散热 · 点击定位风扇控制", "TWIN ROTORS · CLICK FOR FAN CONTROL"),
                "vram" => tf(lang, "GDDR7 显存阵列 · 点击定位显存频率", "VRAM ARRAY · CLICK FOR MEM OFFSET"),
                "power" => tf(lang, "12VHPWR 供电接口 · 点击定位功耗墙", "12VHPWR HEADER · CLICK FOR POWER LIMIT"),
                _ => "",
            };
            (z, hint)
        });
        let lit = std::array::from_fn(|i| {
            let on = self.hovered_zone == Some(ZONES[i]) || self.selected_zone == Some(ZONES[i]);
            motion::toward(("gpu-zone-lit", i), on, dur::HOVER_COLOR, window, cx)
        });
        let sel = std::array::from_fn(|i| {
            let on = self.selected_zone == Some(ZONES[i]);
            motion::toward(("gpu-zone-sel", i), on, dur::SELECT, window, cx)
        });
        let holo = Holo {
            temp_c,
            fan_pct,
            vram_frac,
            selected: self.selected_zone,
            lit,
            sel,
        };
        let bounds_cell = Rc::clone(&self.stage_bounds);

        div()
            .id("gpu-3d-cad-stage")
            .relative()
            .flex_1()
            .min_h(px(270.))
            .w_full()
            .cursor(if self.hovered_zone.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::default()
            })
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let b = this.stage_bounds.get();
                let next = hit_test_gpu_zone(b, ev.position);
                if next != this.hovered_zone {
                    this.hovered_zone = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.hovered_zone.is_some() {
                    this.hovered_zone = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    let b = this.stage_bounds.get();
                    let hit = hit_test_gpu_zone(b, ev.position);
                    this.select_gpu_zone(hit, cx);
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                        bounds
                    },
                    move |bounds, _, window, _| {
                        paint_gpu_hologram(window, bounds, ef, model_img, rotor, holo);
                    },
                )
                .size_full(),
            )
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .gap(px(32.))
                    .items_end()
                    .child(hot_flicker(
                        EfNumeral::new(temp_text)
                            .label("GPU DIE")
                            .when(temp_c.is_some(), |n| n.unit("°C"))
                            .underline(true)
                            .tone(temp_tone),
                        "gpu-die-hot",
                        temp_tone,
                        cx,
                    ))
                    .child(
                        EfStat::new("BOARD PWR", pwr_text)
                            .when(power_w.is_some(), |s| s.unit("W")),
                    ),
            )
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .right_0()
                    .gap(px(32.))
                    .child(EfStat::new("FAN RPM", fan_text))
                    .child(
                        EfStat::new("VRAM", vram_text.clone().unwrap_or_else(|| "—".into()))
                            .when(vram_text.is_some(), |s| s.unit("GB")),
                    ),
            )
            .child(
                h_flex()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .gap(px(6.))
                    .items_center()
                    .child(EfTagPair::new("GPU", gpu_name))
                    .child(EfChip::new("gpu-drv", driver_sub, ChipKind::Code)),
            )
            .when_some(zone_hint, |stage, (zone, hint)| {
                stage.child(motion::flicker(
                    div()
                        .absolute()
                        .bottom(px(6.))
                        .right(px(20.))
                        .child(EfChip::new("gpu-zone", hint, ChipKind::Status)),
                    SharedString::from(format!("gpu-zone-in-{zone}")),
                    2,
                    0,
                    cx,
                ))
            })
    }

    /// VRAM cell gauge plus eight stats (strictly `—` when unavailable).
    fn render_telemetry(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let avail = self.gpu_info.available;
        let temp = self.effective_temp();
        let power = self.effective_power();
        let util = self.effective_util();
        let (vram_u, vram_t) = self.effective_vram();

        let core_clk = if avail && self.gpu_info.graphics_clock > 0 {
            format!("{}", self.gpu_info.graphics_clock)
        } else {
            "—".into()
        };
        let mem_clk = if avail && self.gpu_info.mem_clock > 0 {
            format!("{}", self.gpu_info.mem_clock)
        } else {
            "—".into()
        };
        // Temperature and VRAM glide here, outside the flicker wrapper and the `a/b` text the stat cannot parse.
        let temp_val = temp
            .map(|t| format!("{:.0}", motion::glide("gpu-stat-temp", t.round(), window, cx)))
            .unwrap_or_else(|| "—".into());
        let pwr_val = power
            .map(|p| format!("{p:.0}"))
            .unwrap_or_else(|| "—".into());
        let pwr_sub: SharedString = if avail && self.gpu_info.power_limit_w > 0.0 {
            format!("LIMIT {:.0} W", self.gpu_info.power_limit_w).into()
        } else {
            "LIMIT —".into()
        };
        let util_val = util
            .map(|u| format!("{u:.0}"))
            .unwrap_or_else(|| "—".into());
        let fan_val = if avail && self.gpu_info.supports_fan_control {
            format!("{}", self.gpu_info.fan_speed_pct)
        } else {
            "—".into()
        };
        let vram_val = match (vram_u, vram_t) {
            (Some(u), Some(t)) if t > 0 => {
                let used = motion::glide("gpu-stat-vram", (u as f64 / GIB) as f32, window, cx);
                format!("{used:.1}/{:.0}", t as f64 / GIB)
            }
            _ => "—".into(),
        };
        let vram_cells = (motion::glide(
            "gpu-vram-cells",
            vram_fraction(vram_u, vram_t) * 100.0,
            window,
            cx,
        ) / 100.0)
            .clamp(0.0, 1.0);
        let has_volt = avail && self.gpu_info.voltage_valid && self.gpu_info.core_voltage_mv > 0;
        let volt_val: SharedString = if has_volt {
            format!("{}", self.gpu_info.core_voltage_mv).into()
        } else {
            "—".into()
        };
        let volt_sub: SharedString = if !avail || !self.gpu_info.supports_clock_offset {
            "NO NVAPI".into()
        } else if let Some(cap) = self.gpu_info.active_voltage_cap_mv {
            format!("CAP {cap} mV").into()
        } else if self.gpu_info.voltage_boost_pct > 0 {
            format!("BOOST +{}%", self.gpu_info.voltage_boost_pct).into()
        } else {
            "STOCK".into()
        };
        let temp_tone = if temp.is_some_and(|t| t >= GPU_HOT_C) {
            EfTone::Danger
        } else {
            EfTone::Neutral
        };

        v_flex()
            .gap(px(12.))
            .child(
                EfProgress::new("gpu-vram", vram_cells, ProgressKind::Segmented(36))
                    .height(10.0)
                    .warn_at(0.72)
                    .danger_at(0.90),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(px(32.))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "核心频率", "CORE CLOCK"), core_clk)
                            .unit("MHz")
                            .glide("gpu-stat-core"),
                    ))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "显存频率", "MEM CLOCK"), mem_clk)
                            .unit("MHz")
                            .glide("gpu-stat-mem"),
                    ))
                    .child(stat_slot(hot_flicker(
                        EfStat::new(tf(lang, "核心温度", "GPU TEMP"), temp_val)
                            .unit("°C")
                            .tone(temp_tone),
                        "gpu-temp-hot",
                        temp_tone,
                        cx,
                    )))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "整卡功耗", "POWER DRAW"), pwr_val)
                            .unit("W")
                            .glide("gpu-stat-pwr")
                            .caption(pwr_sub),
                    )),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(px(32.))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "GPU 负载", "GPU UTIL"), util_val)
                            .unit("%")
                            .glide("gpu-stat-util"),
                    ))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "风扇转速", "FAN DUTY"), fan_val)
                            .unit("%")
                            .glide("gpu-stat-fan"),
                    ))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "显存占用", "VRAM USED"), vram_val).unit("GB"),
                    ))
                    .child(stat_slot(
                        EfStat::new(tf(lang, "核心电压", "CORE VOLT"), volt_val)
                            .when(has_volt, |s| s.unit("mV"))
                            .glide("gpu-stat-volt")
                            .caption(volt_sub),
                    )),
            )
    }

    fn render_feedback(&self) -> Option<EfHazardBanner> {
        let (msg, ok) = self.feedback.clone()?;
        Some(
            EfHazardBanner::new(("gpu-feedback", self.feedback_seq), msg).tone(if ok {
                EfTone::Ok
            } else {
                EfTone::Danger
            }),
        )
    }

    fn render_oc_wing(
        &self,
        view: &WeakEntity<Self>,
        cx: &App,
        no_nvml: Option<f32>,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let avail = self.gpu_info.available;
        let info = &self.gpu_info;
        let b = self.bounds_cache;
        let apply_draft_loading =
            self.busy && matches!(self.busy_op, Some(GpuBusyOp::ApplyDraft));
        let reset_loading = self.busy && matches!(self.busy_op, Some(GpuBusyOp::Reset));

        let power = knob_block(
            EfPlate::new("gpu-knob-power", tf(lang, "功耗墙 (Power Limit)", "POWER LIMIT"))
                .sub(format!("{:.0}W .. {:.0}W", b.power_min, b.power_max))
                .cluster(EfReadout::new(knob_readout(
                    lang,
                    info.supports_power_limit,
                    self.power_on,
                    format!("{:.0} W", self.power_limit_w),
                ))
                .on_plate(true))
                .cluster(
                    skip_toggle("gpu-knob-power-toggle", self.power_on, lang)
                        .on_change(edit(view, |this, on: bool| this.power_on = on)),
                ),
            EfSlider::new("gpu-knob-power-slider", self.power_limit_w, b.power_min, b.power_max)
                .step(1.0)
                .on_change(edit(view, |this, v: f32| this.power_limit_w = v.round()))
                .disabled(!avail || !info.supports_power_limit || !self.power_on),
            ef,
        );
        let core = knob_block(
            EfPlate::new(
                "gpu-knob-core",
                tf(lang, "核心频率偏移 (Core Offset)", "CORE OFFSET"),
            )
            .sub(format!("{:+} .. {:+} MHz", b.core_min, b.core_max))
            .cluster(EfReadout::new(knob_readout(
                lang,
                info.supports_clock_offset,
                self.core_off_on,
                format!("{:+} MHz", self.core_offset_mhz),
            ))
            .on_plate(true))
            .cluster(
                skip_toggle("gpu-knob-core-toggle", self.core_off_on, lang)
                    .on_change(edit(view, |this, on: bool| this.core_off_on = on)),
            ),
            EfSlider::new(
                "gpu-knob-core-slider",
                self.core_offset_mhz as f32,
                b.core_min as f32,
                b.core_max as f32,
            )
            .step(5.0)
            .on_change(edit(view, |this, v: f32| {
                this.core_offset_mhz = v.round() as i32;
            }))
            .disabled(!avail || !info.supports_clock_offset || !self.core_off_on),
            ef,
        );
        let preview_core_off = if self.core_off_on {
            self.core_offset_mhz
        } else {
            self.vf_curve.active_core_offset_mhz
        };
        let volt_cap_sub: SharedString = if self.volt_cap_on {
            if let Some((eff, stock)) = nvapi_oc::preview_peak_mhz(
                &self.vf_curve.points,
                preview_core_off,
                self.voltage_limit_mv,
            ) {
                if lang == Lang::Zh {
                    format!(
                        "预计峰值 ≈ {eff} MHz @ {} mV（出厂 {stock} MHz）",
                        self.voltage_limit_mv
                    )
                } else {
                    format!(
                        "Est. ~{eff} MHz @ {} mV (stock {stock} MHz)",
                        self.voltage_limit_mv
                    )
                }
                .into()
            } else {
                format!(
                    "{} .. {} mV · {}",
                    b.volt_cap_min,
                    b.volt_cap_max,
                    tf(lang, "V/F 曲线压平降压", "V/F curve undervolt cap")
                )
                .into()
            }
        } else {
            format!(
                "{} .. {} mV · {}",
                b.volt_cap_min,
                b.volt_cap_max,
                tf(lang, "V/F 曲线压平降压", "V/F curve undervolt cap")
            )
            .into()
        };
        let volt_cap_block = knob_block(
            EfPlate::new(
                "gpu-knob-volt-cap",
                tf(lang, "核心电压上限 (降压)", "VOLTAGE CAP (UV)"),
            )
            .sub(volt_cap_sub)
            .cluster(
                EfReadout::new(knob_readout(
                    lang,
                    info.supports_voltage_cap,
                    self.volt_cap_on,
                    format!("{} mV", self.voltage_limit_mv),
                ))
                .on_plate(true),
            )
            .cluster(
                skip_toggle("gpu-knob-volt-cap-toggle", self.volt_cap_on, lang).on_change(edit(
                    view,
                    |this, on: bool| {
                        this.volt_cap_on = on;
                        if !on {
                            this.vf_dragging = false;
                        }
                    },
                )),
            ),
            EfSlider::new(
                "gpu-knob-volt-cap-slider",
                self.voltage_limit_mv as f32,
                b.volt_cap_min as f32,
                b.volt_cap_max as f32,
            )
            .step(5.0)
            .on_change(edit(view, |this, v: f32| {
                this.voltage_limit_mv = ((v / 5.0).round() as u32 * 5)
                    .clamp(this.bounds_cache.volt_cap_min, this.bounds_cache.volt_cap_max);
            }))
            .disabled(!avail || !info.supports_voltage_cap || !self.volt_cap_on),
            ef,
        );
        let has_vf = self.vf_curve.supported && !self.vf_points.is_empty();
        let volt_cap = if has_vf {
            let v_min = b.volt_cap_min.saturating_sub(100).max(600);
            let v_max = b.volt_cap_max.max(1150).max(v_min + 50);
            let draft_cap = if self.volt_cap_on {
                Some(self.voltage_limit_mv)
            } else if self.core_off_on {
                None
            } else {
                self.vf_curve.active_voltage_cap_mv
            };
            let live_volt_mv =
                (avail && info.voltage_valid && info.core_voltage_mv > 0).then_some(info.core_voltage_mv);
            let live_clk_mhz = (avail && info.graphics_clock > 0).then_some(info.graphics_clock);
            let (f_min, f_max) = vf_freq_range(
                &self.vf_points,
                v_min,
                v_max,
                preview_core_off,
                live_clk_mhz,
            );
            let can_drag = avail && info.supports_voltage_cap && self.volt_cap_on;
            let vf_bounds_cell = Rc::clone(&self.vf_canvas_bounds);
            let vf_params = VfChartParams {
                points: Arc::clone(&self.vf_points),
                curve_gen: self.vf_curve_gen,
                core_offset_mhz: preview_core_off,
                cap_mv: draft_cap,
                show_cap_marker: self.volt_cap_on,
                delta_min_khz: self.vf_curve.delta_min_khz,
                delta_max_khz: self.vf_curve.delta_max_khz,
                v_min,
                v_max,
                f_min,
                f_max,
                live_volt_mv,
                live_clk_mhz,
                paths: Rc::clone(&self.vf_paths),
            };
            let chart_box = div()
                .id("gpu-vf-curve")
                .relative()
                .h(px(VF_CHART_H))
                .w_full()
                .bg(ef.band)
                .when(can_drag, |el| {
                    let down_view = view.clone();
                    let move_view = view.clone();
                    let up_view = view.clone();
                    let out_view = view.clone();
                    el.cursor(CursorStyle::PointingHand)
                        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                            down_view
                                .update(cx, |this, cx| {
                                    this.vf_dragging = true;
                                    if let Some(mv) = vf_canvas_x_to_mv(
                                        this.vf_canvas_bounds.get(),
                                        ev.position.x,
                                        this.bounds_cache.volt_cap_min,
                                        this.bounds_cache.volt_cap_max,
                                    ) {
                                        this.voltage_limit_mv = mv;
                                    }
                                    cx.notify();
                                })
                                .ok();
                        })
                        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                            move_view
                                .update(cx, |this, cx| {
                                    if !this.vf_dragging || !this.volt_cap_on {
                                        return;
                                    }
                                    if let Some(mv) = vf_canvas_x_to_mv(
                                        this.vf_canvas_bounds.get(),
                                        ev.position.x,
                                        this.bounds_cache.volt_cap_min,
                                        this.bounds_cache.volt_cap_max,
                                    ) {
                                        if this.voltage_limit_mv != mv {
                                            this.voltage_limit_mv = mv;
                                            cx.notify();
                                        }
                                    }
                                })
                                .ok();
                        })
                        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                            up_view
                                .update(cx, |this, _| {
                                    this.vf_dragging = false;
                                })
                                .ok();
                        })
                        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                            out_view
                                .update(cx, |this, _| {
                                    this.vf_dragging = false;
                                })
                                .ok();
                        })
                })
                .child(
                    canvas(
                        move |bounds, _, _| {
                            vf_bounds_cell.set(bounds);
                            bounds
                        },
                        move |bounds, _, window, _| {
                            paint_vf_curve(window, bounds, ef, &vf_params);
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    v_flex()
                        .absolute()
                        .top(px(VF_PAD_T - 4.0))
                        .bottom(px(VF_PAD_B - 4.0))
                        .left(px(4.))
                        .justify_between()
                        .children(
                            [format!("{f_max}"), format!("{f_min}")]
                                .into_iter()
                                .map(|t| ef_text(EfText::Label, t, ef.on_dark_secondary, cx)),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(VF_PAD_R))
                        .child(ef_text(EfText::Label, "V/F CURVE", ef.on_dark_secondary, cx)),
                )
                .child(
                    h_flex()
                        .absolute()
                        .bottom(px(3.))
                        .left(px(VF_PAD_L))
                        .right(px(VF_PAD_R))
                        .justify_between()
                        .children(
                            [
                                format!("{v_min}mV"),
                                format!("{}mV", (v_min + v_max) / 2),
                                format!("{v_max}mV"),
                            ]
                            .into_iter()
                            .map(|t| ef_text(EfText::Label, t, ef.on_dark_secondary, cx)),
                        ),
                );
            volt_cap_block.child(chart_box)
        } else {
            volt_cap_block
        };
        let volt_boost = knob_block(
            EfPlate::new(
                "gpu-knob-volt-boost",
                tf(lang, "核心电压增益 (加压)", "VOLTAGE BOOST"),
            )
            .sub(tf(
                lang,
                "0% .. +100% · 解锁 VBIOS 电压上限（仅极限超频用）",
                "0% .. +100% · Unlocks VBIOS max voltage ceiling",
            ))
            .cluster(
                EfReadout::new(knob_readout(
                    lang,
                    info.supports_voltage_boost,
                    self.volt_boost_on,
                    format!("+{}%", self.voltage_boost_pct),
                ))
                .on_plate(true),
            )
            .cluster(
                skip_toggle("gpu-knob-volt-boost-toggle", self.volt_boost_on, lang)
                    .on_change(edit(view, |this, on: bool| this.volt_boost_on = on)),
            ),
            EfSlider::new(
                "gpu-knob-volt-boost-slider",
                self.voltage_boost_pct as f32,
                0.0,
                100.0,
            )
            .step(1.0)
            .on_change(edit(view, |this, v: f32| {
                this.voltage_boost_pct = v.round().clamp(0.0, 100.0) as u32;
            }))
            .disabled(!avail || !info.supports_voltage_boost || !self.volt_boost_on),
            ef,
        );
        let mem = knob_block(
            EfPlate::new(
                "gpu-knob-mem",
                tf(lang, "显存频率偏移 (Mem Offset)", "MEM OFFSET"),
            )
            .sub(format!("{:+} .. {:+} MHz", b.mem_min, b.mem_max))
            .cluster(EfReadout::new(knob_readout(
                lang,
                info.supports_clock_offset,
                self.mem_off_on,
                format!("{:+} MHz", self.mem_offset_mhz),
            ))
            .on_plate(true))
            .cluster(
                skip_toggle("gpu-knob-mem-toggle", self.mem_off_on, lang)
                    .on_change(edit(view, |this, on: bool| this.mem_off_on = on)),
            ),
            EfSlider::new(
                "gpu-knob-mem-slider",
                self.mem_offset_mhz as f32,
                b.mem_min as f32,
                b.mem_max as f32,
            )
            .step(10.0)
            .on_change(edit(view, |this, v: f32| {
                this.mem_offset_mhz = v.round() as i32;
            }))
            .disabled(!avail || !info.supports_clock_offset || !self.mem_off_on),
            ef,
        );
        let temp = knob_block(
            EfPlate::new("gpu-knob-temp", tf(lang, "温度墙 (Temp Limit)", "TEMP LIMIT"))
                .sub(format!("{}°C .. {}°C", b.temp_min, b.temp_max))
                .cluster(EfReadout::new(knob_readout(
                    lang,
                    info.supports_temp_limit,
                    self.temp_on,
                    format!("{} °C", self.temp_limit_c),
                ))
                .on_plate(true))
                .cluster(
                    skip_toggle("gpu-knob-temp-toggle", self.temp_on, lang)
                        .on_change(edit(view, |this, on: bool| this.temp_on = on)),
                ),
            EfSlider::new(
                "gpu-knob-temp-slider",
                self.temp_limit_c as f32,
                b.temp_min as f32,
                b.temp_max as f32,
            )
            .step(1.0)
            .on_change(edit(view, |this, v: f32| {
                this.temp_limit_c = v.round().max(50.0) as u32;
            }))
            .disabled(!avail || !info.supports_temp_limit || !self.temp_on),
            ef,
        );
        let fan = knob_block(
            EfPlate::new("gpu-knob-fan", tf(lang, "显卡风扇控制", "GPU FAN SPEED"))
                .sub(if self.fan_auto {
                    tf(
                        lang,
                        "由显卡 BIOS 温控自动接管",
                        "Managed by GPU VBIOS auto curve",
                    )
                } else {
                    "20% .. 100% (SAFE FLOOR)"
                })
                .cluster(EfReadout::new(if self.fan_auto {
                    "AUTO".to_string()
                } else {
                    format!("{}%", self.fan_speed_pct)
                })
                .on_plate(true))
                .cluster(
                    EfToggle::new("gpu-fan-auto-toggle", !self.fan_auto)
                        .labels(tf(lang, "手动", "MAN"), tf(lang, "自动", "AUTO"))
                        .on_change(edit(view, |this, manual: bool| this.fan_auto = !manual)),
                ),
            EfSlider::new("gpu-fan-slider", self.fan_speed_pct as f32, 20.0, 100.0)
                .step(1.0)
                .on_change(edit(view, |this, v: f32| {
                    this.fan_speed_pct = v.round().clamp(20.0, 100.0) as u32;
                }))
                .disabled(!avail || !info.supports_fan_control || self.fan_auto),
            ef,
        );

        let knobs = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("gpu-oc-wing-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.oc_scroll)
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .pr(px(10.))
                            .when_some(no_nvml, |col, t| {
                                col.child(
                                    EfHazardBanner::new(
                                        "gpu-no-nvml",
                                        tf(
                                            lang,
                                            "未检测到可用 NVIDIA NVML 显卡",
                                            "No NVIDIA NVML GPU detected",
                                        ),
                                    )
                                    .desc(tf(
                                        lang,
                                        "超频滑块仅支持 NVIDIA 独立显卡；当前仍可查看 DXGI 通用遥测。",
                                        "Overclock sliders require an NVIDIA dGPU; generic DXGI telemetry stays active.",
                                    ))
                                    .tone(EfTone::Notice)
                                    .presence(t)
                                    .collapse(true),
                                )
                            })
                            .child(power)
                            .child(core)
                            .child(volt_cap)
                            .child(volt_boost)
                            .child(mem)
                            .child(temp)
                            .child(fan)
                            .children(self.render_feedback()),
                    ),
            )
            .child(Scrollbar::vertical(&self.oc_scroll));
        let footer = h_flex()
            .flex_none()
            .pt(px(12.))
            .border_t_1()
            .border_color(ef.line_soft)
            .items_center()
            .child(
                EfButton::new(
                    "gpu-reset-btn",
                    tf(lang, "恢复默认", "Reset Stock"),
                    ButtonKind::Danger,
                )
                .busy(reset_loading)
                .disabled(!avail || self.busy)
                .on_click(act(view, |this, cx| {
                    this.reset_confirm_open = true;
                    cx.notify();
                })),
            )
            .child(div().flex_1())
            .child(
                EfButton::new(
                    "gpu-apply",
                    tf(lang, "应用超频配置", "APPLY OC"),
                    ButtonKind::Primary,
                )
                .busy(apply_draft_loading)
                .disabled(!avail || self.busy)
                .on_click(act(view, |this, cx| {
                    let settings = this.current_draft_settings();
                    this.apply_settings_bg(settings, None, cx);
                })),
            );

        wing_panel(
            EfPanel::new()
                .title(tf(lang, "NVML / NVAPI 超频控制台", "GPU OVERCLOCK BAY"))
                .code(if avail { "ONLINE" } else { "NO NVIDIA" })
                .child(knobs)
                .child(footer),
        )
    }

    fn render_profiles_wing(
        &self,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let avail = self.gpu_info.available;
        let save_as_h = motion::expand("gpu-save-as", self.save_as_open, 32.0, window, cx);

        let rows = self.profiles.profiles.iter().enumerate().map(|(i, prof)| {
            let is_active = self.profiles.active_id.as_deref() == Some(prof.id.as_str());
            let is_applying_this = self.busy
                && matches!(
                    &self.busy_op,
                    Some(GpuBusyOp::ApplyProfile(id)) if id == &prof.id
                );
            let pid_apply = prof.id.clone();
            let pname_apply = prof.name.clone();
            let pname_load = prof.name.clone();
            let pid_del = prof.id.clone();
            let pname_del = prof.name.clone();
            let settings_load = prof.settings.clone();
            let settings_apply = prof.settings.clone();

            EfPlate::new(
                SharedString::from(format!("gpu-prof-{}", prof.id)),
                prof.name.clone(),
            )
            .size(PlateSize::Tall)
            .sub(summarize_gpu_settings(&prof.settings))
            .micro(if is_active { "ACTIVE" } else { "PROFILE" })
            .tone(if is_active { EfTone::Ok } else { EfTone::Neutral })
            .cluster(
                EfButton::new(
                    SharedString::from(format!("gpu-prof-del-{}", prof.id)),
                    tf(lang, "删除", "DEL"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .on_click(act(view, move |this, cx| {
                    this.delete_confirm_profile.set(Some((pid_del.clone(), pname_del.clone())));
                    cx.notify();
                })),
            )
            .cluster(
                EfButton::new(
                    SharedString::from(format!("gpu-prof-load-{}", prof.id)),
                    tf(lang, "载入滑块", "Load"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .on_click(act(view, move |this, cx| {
                    this.load_settings_into_draft(&settings_load, cx);
                    this.set_feedback(
                        format!(
                            "{} 「{pname_load}」",
                            tf(lang, "已载入滑块（未应用）", "Loaded to sliders (unapplied)")
                        ),
                        true,
                    );
                    cx.notify();
                })),
            )
            .cluster(
                EfButton::new(
                    SharedString::from(format!("gpu-prof-apply-{}", prof.id)),
                    tf(lang, "立即应用", "Apply"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(is_applying_this)
                .disabled(!avail || self.busy)
                .on_click(act(view, move |this, cx| {
                    this.load_settings_into_draft(&settings_apply, cx);
                    this.apply_settings_bg(
                        settings_apply.clone(),
                        Some((pid_apply.clone(), pname_apply.clone())),
                        cx,
                    );
                })),
            )
            .index(i)
        });

        // One column inside the panel body: the profile list keeps its 8 px stack gap.
        let body = v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(8.))
            .child(
                EfPlate::new("gpu-startup", tf(lang, "启动时自动应用", "Apply on Startup"))
                    .sub(tf(
                        lang,
                        "含崩溃守卫保护，异常重启自动拦截",
                        "Protected by crash-guard sentinel",
                    ))
                    .cluster(
                        EfToggle::new("gpu-apply-startup", self.profiles.apply_on_startup)
                            .on_change(edit(view, |this, on: bool| {
                                this.rt.update_gpu_profiles(|gp| {
                                    gp.apply_on_startup = on;
                                });
                                this.profiles = this.rt.gpu_profiles();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(
                        EfButton::new(
                            "gpu-prof-save-cur",
                            tf(lang, "保存当前", "Save Active"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(act(view, |this, cx| this.save_current_profile(cx))),
                    )
                    .child(
                        EfButton::new(
                            "gpu-prof-save-as",
                            tf(lang, "另存为", "Save As"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .selected(self.save_as_open)
                        .on_click(act(view, |this, cx| {
                            this.save_as_open = !this.save_as_open;
                            cx.notify();
                        })),
                    ),
            )
            .when(save_as_h > 0.0, |col| {
                let row = h_flex()
                    .gap(px(6.))
                    .child(
                        div().flex_1().child(
                            EfInput::new("gpu-prof-name", &self.profile_name_input)
                                .placeholder(tf(lang, "输入超频方案名称...", "Profile name...")),
                        ),
                    )
                    .child(
                        EfButton::new(
                            "gpu-prof-save-confirm",
                            tf(lang, "确定", "Save"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(act(view, |this, cx| this.save_profile_as(cx))),
                    );
                // G3: expand plus content enter.
                col.child(
                    div()
                        .flex_none()
                        .h(px(save_as_h))
                        .overflow_hidden()
                        .child(motion::enter(row, "gpu-save-as-in", ENTER_FROM, 0, cx)),
                )
            })
            .children(self.render_feedback())
            .child(
                div()
                    .id("gpu-profiles-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .gap(px(8.))
                            .pr(px(4.))
                            .when(self.profiles.profiles.is_empty(), |col| {
                                col.child(EfEmpty::new(tf(
                                    lang,
                                    "暂无已保存方案。调整参数后点击「另存为」即可创建。",
                                    "No saved GPU profiles yet. Tune sliders and click Save As.",
                                )))
                            })
                            .children(rows),
                    ),
            );

        wing_panel(
            EfPanel::new()
                .title(tf(lang, "显卡超频方案库", "GPU OC PROFILES"))
                .code(format!("{} SAVED", self.profiles.profiles.len()))
                .child(body),
        )
    }

    fn render_guard_banner(
        &self,
        block_reason: &str,
        block_detail: &str,
        cx: &mut Context<Self>,
    ) -> EfHazardBanner {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let apply_prof = self
            .profiles
            .active_id
            .as_deref()
            .and_then(|id| self.profiles.profiles.iter().find(|p| p.id == id))
            .map(|p| (p.id.clone(), p.name.clone(), p.settings.clone()));
        let detail_text = if block_detail.trim().is_empty() {
            tf(
                lang,
                "你可以选择仍然应用上次配置、恢复出厂默认或忽略本次提示。",
                "You may apply the profile anyway, reset to factory stock, or dismiss this warning.",
            )
            .to_string()
        } else {
            format!(
                "{}: {}",
                tf(lang, "系统日志事件", "System log evidence"),
                block_detail
            )
        };

        EfHazardBanner::new("gpu-guard", localize_gpu_block_reason(lang, block_reason))
            .desc(detail_text)
            .tone(EfTone::Danger)
            .when_some(apply_prof, |banner, (pid, pname, s)| {
                banner.action(
                    EfButton::new(
                        "gpu-guard-force",
                        tf(lang, "仍然应用", "Apply Anyway"),
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .busy(self.busy && matches!(self.busy_op, Some(GpuBusyOp::ApplyProfile(_))))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.guard_block.shown() {
                            return;
                        }
                        this.rt.clear_gpu_oc_block();
                        this.session = this.rt.session_state();
                        this.load_settings_into_draft(&s, cx);
                        this.apply_settings_bg(s.clone(), Some((pid.clone(), pname.clone())), cx);
                    })),
                )
            })
            .action(
                EfButton::new(
                    "gpu-guard-reset",
                    tf(lang, "恢复默认", "Reset Stock"),
                    ButtonKind::Danger,
                )
                .size(ButtonSize::Small)
                .busy(self.busy && matches!(self.busy_op, Some(GpuBusyOp::Reset)))
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.guard_block.shown() {
                        return;
                    }
                    this.reset_gpu_bg(cx);
                })),
            )
            .action(
                EfButton::new(
                    "gpu-guard-dismiss",
                    tf(lang, "忽略", "Dismiss"),
                    ButtonKind::Text,
                )
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.guard_block.shown() {
                        return;
                    }
                    this.rt.clear_gpu_oc_block();
                    this.session = this.rt.session_state();
                    cx.notify();
                })),
            )
    }
}

impl Render for HwGpuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.guard_block.set(self.session.gpu_oc_block.clone());
        self.start_err.set(self.session.gpu_startup_error.clone());
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let guard_t = motion::leaving(
            "gpu-guard-presence",
            self.guard_block.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if guard_t.is_none() && !self.guard_block.shown() {
            self.guard_block.clear();
        }
        let start_err_t = motion::leaving(
            "gpu-start-err-presence",
            self.start_err.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if start_err_t.is_none() && !self.start_err.shown() {
            self.start_err.clear();
        }
        let start_err = start_err_t.zip(self.start_err.get().cloned());
        let no_nvml = motion::leaving(
            "gpu-no-nvml-presence",
            !self.gpu_info.available,
            dur::LEAVE,
            window,
            cx,
        );
        let reset_t = motion::leaving(
            "gpu-confirm-reset-presence",
            self.reset_confirm_open,
            dur::BAND_OUT,
            window,
            cx,
        );
        let delete_t = motion::leaving(
            "gpu-confirm-del-profile-presence",
            self.delete_confirm_profile.shown(),
            dur::BAND_OUT,
            window,
            cx,
        );
        if delete_t.is_none() && !self.delete_confirm_profile.shown() {
            self.delete_confirm_profile.clear();
        }
        let delete_confirm = delete_t.zip(self.delete_confirm_profile.get().cloned());
        let guard = guard_t
            .zip(self.guard_block.get().cloned())
            .map(|(t, block)| {
                self.render_guard_banner(&block.reason, &block.detail, cx)
                    .presence(t)
                    .collapse(true)
            });
        let hero = self.render_hero(window, cx);
        let telemetry = self.render_telemetry(window, cx);
        let view = cx.weak_entity();
        let sub_view = self.sub_view;
        let this: &Self = self;
        let wing = motion::swap(
            "gpu-wing",
            sub_view as u64,
            if sub_view == 1 {
                SwapDir::Forward
            } else {
                SwapDir::Back
            },
            |key, window, cx| {
                Some(if key == 0 {
                    this.render_oc_wing(&view, cx, no_nvml)
                } else {
                    this.render_profiles_wing(&view, window, cx)
                })
            },
            window,
            cx,
        );

        div()
            .relative()
            .size_full()
            .child(
                v_flex()
                    .size_full()
                    .gap(px(10.))
                    .children(guard)
                    .when_some(start_err, |root, (t, err)| {
                        root.child(
                            EfHazardBanner::new(
                                "gpu-start-err",
                                tf(lang, "启动时应用显卡超频失败", "GPU OC Startup Apply Failed"),
                            )
                            .desc(err)
                            .tone(EfTone::Danger)
                            .presence(t)
                            .collapse(true)
                            .action(
                                EfButton::new(
                                    "gpu-err-dismiss",
                                    tf(lang, "忽略", "Dismiss"),
                                    ButtonKind::Text,
                                )
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.start_err.shown() {
                                        return;
                                    }
                                    this.rt.clear_gpu_startup_error();
                                    this.session = this.rt.session_state();
                                    cx.notify();
                                })),
                            ),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .gap(px(16.))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .gap(px(12.))
                                    .child(motion::enter_staggered(
                                        hero,
                                        "gpu-hero-in",
                                        0,
                                        ENTER_FROM,
                                        ENTER_DELAY_MS,
                                        cx,
                                    ))
                                    .child(motion::enter_staggered(
                                        telemetry,
                                        "gpu-telemetry-in",
                                        1,
                                        ENTER_FROM,
                                        ENTER_DELAY_MS,
                                        cx,
                                    )),
                            )
                            .child(motion::enter_staggered(
                                div().w(px(390.)).h_full().flex_none().child(wing),
                                "gpu-wing-in",
                                2,
                                ENTER_FROM,
                                ENTER_DELAY_MS,
                                cx,
                            )),
                    ),
            )
            // Confirm bars sit on a scrim: a click outside the bar cancels.
            .when_some(reset_t, |root, t| {
                root.child(
                    EfScrim::new("gpu-confirm-reset-scrim")
                        .free()
                        .presence(t)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reset_confirm_open = false;
                            cx.notify();
                        }))
                        .child(
                            EfConfirmBar::new(
                                "gpu-confirm-reset",
                                tf(
                                    lang,
                                    "确认恢复显卡出厂默认设置？",
                                    "Restore GPU to factory stock settings?",
                                ),
                            )
                            .presence(t)
                            .desc(tf(
                                lang,
                                "将归零核心/显存偏移、恢复默认 V/F 电压曲线与电压增益、恢复默认功耗墙与温度墙，并交回 VBIOS 自动风扇控制。",
                                "Resets core/memory offsets, stock V/F voltage curve & voltage boost to 0, restores stock power & temp limits, and hands fans back to VBIOS.",
                            ))
                            .danger(true)
                            .cancel_label(tf(lang, "取消", "Cancel"))
                            .confirm_label(tf(lang, "恢复默认", "Reset Stock"))
                            .on_cancel(cx.listener(|this, _, _, cx| {
                                this.reset_confirm_open = false;
                                cx.notify();
                            }))
                            .on_confirm(cx.listener(|this, _, _, cx| {
                                if !this.reset_confirm_open {
                                    return;
                                }
                                this.reset_gpu_bg(cx);
                            })),
                        ),
                )
            })
            .when_some(delete_confirm, |root, (t, (pid, pname))| {
                let pname_confirm = pname.clone();
                root.child(
                    EfScrim::new("gpu-confirm-del-scrim")
                        .free()
                        .presence(t)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.delete_confirm_profile.set(None);
                            cx.notify();
                        }))
                        .child(
                            EfConfirmBar::new(
                                "gpu-confirm-del-profile",
                                format!(
                                    "{} 「{pname}」？",
                                    tf(lang, "确认删除超频方案", "Delete GPU OC profile")
                                ),
                            )
                            .presence(t)
                            .desc(tf(
                                lang,
                                "此操作不可撤销（当前显卡硬件运行状态不受影响；若为当前激活方案，激活状态将清空）。",
                                "This cannot be undone (live GPU hardware state is unchanged; active profile selection will be cleared if active).",
                            ))
                            .danger(true)
                            .cancel_label(tf(lang, "取消", "Cancel"))
                            .confirm_label(tf(lang, "删除方案", "Delete"))
                            .on_cancel(cx.listener(|this, _, _, cx| {
                                this.delete_confirm_profile.set(None);
                                cx.notify();
                            }))
                            .on_confirm(cx.listener(move |this, _, _, cx| {
                                if !this.delete_confirm_profile.shown() {
                                    return;
                                }
                                this.delete_profile(pid.clone(), pname_confirm.clone(), cx);
                            })),
                        ),
                )
            })
    }
}

fn localize_gpu_block_reason(lang: Lang, reason: &str) -> &'static str {
    match reason.trim() {
        gpu_guard::REASON_DISPLAY_FAULT => tf(
            lang,
            "上次关机前检测到显卡驱动错误，已暂停启动时自动应用超频",
            "A display-driver fault was logged before the last shutdown — startup auto-apply was skipped",
        ),
        gpu_guard::REASON_UNCLEAN_SHUTDOWN => tf(
            lang,
            "检测到上次异常关机，已暂停启动时自动应用超频",
            "The last shutdown was unclean — startup auto-apply was skipped",
        ),
        gpu_guard::REASON_UNKNOWN_FAULT => tf(
            lang,
            "检测到近期系统异常，已暂停启动时自动应用超频",
            "A recent system fault was detected — startup auto-apply was skipped",
        ),
        "crash_detected" | "previous_apply_crashed" => tf(
            lang,
            "检测到上次超频应用后发生崩溃，已暂停自动应用",
            "A crash was detected after the previous OC apply — auto-apply was skipped",
        ),
        "startup_rollback" => tf(
            lang,
            "启动阶段已自动回滚显卡超频配置",
            "GPU overclock was automatically rolled back at startup",
        ),
        _ => tf(
            lang,
            "显卡超频安全守卫已暂停启动时自动应用",
            "GPU OC crash-guard skipped startup auto-apply",
        ),
    }
}

/// Shared knob block: the plate, then a 34 px `surface_alt` strip holding the slider.
fn knob_block(plate: EfPlate, slider: EfSlider, ef: &Ef) -> Div {
    v_flex().child(plate).child(
        h_flex()
            .h(px(34.))
            .px(px(12.))
            .items_center()
            .bg(ef.surface_alt)
            .child(slider.ticks(11)),
    )
}

/// Enable/skip toggle of a power, clock or temperature knob.
fn skip_toggle(id: &'static str, on: bool, lang: Lang) -> EfToggle {
    EfToggle::new(id, on).labels(tf(lang, "启用", "ON"), tf(lang, "跳过", "OFF"))
}

/// Knob readout: `—` when the GPU lacks the control, `SKIP` when toggled off, else the value.
fn knob_readout(lang: Lang, supported: bool, on: bool, value: String) -> SharedString {
    if !supported {
        "—".into()
    } else if !on {
        tf(lang, "跳过", "SKIP").into()
    } else {
        value.into()
    }
}

/// A reading that crosses into `danger` plays one 3-blink flicker (G3).
fn hot_flicker(el: impl IntoElement, id: &'static str, tone: EfTone, cx: &App) -> AnyElement {
    if tone == EfTone::Danger {
        motion::flicker(div().child(el), id, 3, 0, cx)
    } else {
        el.into_any_element()
    }
}

/// Equal-width telemetry column of a stat row.
fn stat_slot(stat: impl IntoElement) -> Div {
    div().flex_1().min_w_0().child(stat)
}

/// Full-height wing: the swap stage is not a flex column, so the filling panel gets one.
fn wing_panel(panel: EfPanel) -> AnyElement {
    v_flex().size_full().child(panel.fill()).into_any_element()
}

/// Click handler that runs `f` on the view (wings render inside `motion::swap`, without a `Context`).
fn act(
    view: &WeakEntity<HwGpuView>,
    f: impl Fn(&mut HwGpuView, &mut Context<HwGpuView>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, _, cx| {
        view.update(cx, |this, cx| f(this, cx)).ok();
    }
}

/// Value handler for toggles and sliders: applies `f` to the view and re-renders.
fn edit<T: 'static>(
    view: &WeakEntity<HwGpuView>,
    f: impl Fn(&mut HwGpuView, T) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |value, _, cx| {
        view.update(cx, |this, cx| {
            f(this, value);
            cx.notify();
        })
        .ok();
    }
}

/// True when a fresh NVML snapshot differs in anything the page shows or derives slider bounds from.
fn gpu_info_changed(old: &GpuOcInfo, new: &GpuOcInfo) -> bool {
    old.available != new.available
        || old.graphics_clock != new.graphics_clock
        || old.mem_clock != new.mem_clock
        || old.temperature != new.temperature
        || old.temp_valid != new.temp_valid
        || (old.power_usage_w - new.power_usage_w).abs() >= 1.0
        || old.power_valid != new.power_valid
        || (old.power_limit_w - new.power_limit_w).abs() >= 0.5
        || (old.core_voltage_mv as i32 - new.core_voltage_mv as i32).abs() >= 5
        || old.voltage_valid != new.voltage_valid
        || old.utilization_gpu != new.utilization_gpu
        || old.fan_speed_pct != new.fan_speed_pct
        || old.mem_used_bytes != new.mem_used_bytes
        || old.mem_total_bytes != new.mem_total_bytes
        || old.name != new.name
        || old.driver_version != new.driver_version
        || old.supports_power_limit != new.supports_power_limit
        || old.supports_clock_offset != new.supports_clock_offset
        || old.supports_voltage_cap != new.supports_voltage_cap
        || old.supports_voltage_boost != new.supports_voltage_boost
        || old.voltage_cap_min_mv != new.voltage_cap_min_mv
        || old.voltage_cap_max_mv != new.voltage_cap_max_mv
        || old.voltage_boost_pct != new.voltage_boost_pct
        || old.active_voltage_cap_mv != new.active_voltage_cap_mv
        || old.supports_temp_limit != new.supports_temp_limit
        || old.supports_fan_control != new.supports_fan_control
}

/// OC wing scroll offset that brings the zone's knob block to the top.
fn zone_scroll_y(zone: &str, has_vf_curve: bool) -> f32 {
    let vf_extra = if has_vf_curve { VF_CHART_H } else { 0.0 };
    match zone {
        "die" => -KNOB_STRIDE,
        "vram" => -(4.0 * KNOB_STRIDE + vf_extra),
        "fans" => -(6.0 * KNOB_STRIDE + vf_extra),
        _ => 0.0,
    }
}

struct VfChartParams {
    points: Arc<[nvapi_oc::VfPoint]>,
    curve_gen: u64,
    core_offset_mhz: i32,
    cap_mv: Option<u32>,
    show_cap_marker: bool,
    delta_min_khz: i32,
    delta_max_khz: i32,
    v_min: u32,
    v_max: u32,
    f_min: u32,
    f_max: u32,
    live_volt_mv: Option<u32>,
    live_clk_mhz: Option<u32>,
    paths: Rc<RefCell<VfChartPaths>>,
}

fn vf_freq_range(
    points: &[nvapi_oc::VfPoint],
    v_min: u32,
    v_max: u32,
    core_offset_mhz: i32,
    live_clk_mhz: Option<u32>,
) -> (u32, u32) {
    let in_win: Vec<&nvapi_oc::VfPoint> = points
        .iter()
        .filter(|p| p.voltage_mv >= v_min && p.voltage_mv <= v_max)
        .collect();
    let src: Vec<&nvapi_oc::VfPoint> = if in_win.len() >= 2 {
        in_win
    } else {
        points.iter().collect()
    };
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    for p in src {
        let off = (i64::from(p.base_mhz) + i64::from(core_offset_mhz)).max(0) as u32;
        lo = lo.min(p.base_mhz).min(off);
        hi = hi.max(p.base_mhz).max(off);
    }
    if let Some(clk) = live_clk_mhz.filter(|&c| c >= lo) {
        hi = hi.max(clk);
    }
    if lo == u32::MAX || hi == 0 {
        return (1200, 3200);
    }
    let f_min = (lo / 100) * 100;
    let f_max = hi.div_ceil(100) * 100;
    (f_min, f_max.max(f_min + 200))
}

fn vf_canvas_x_to_mv(
    bounds: Bounds<Pixels>,
    pos_x: Pixels,
    min_mv: u32,
    max_mv: u32,
) -> Option<u32> {
    let ox: f32 = bounds.origin.x.into();
    let w: f32 = bounds.size.width.into();
    let pw = w - VF_PAD_L - VF_PAD_R;
    if !ox.is_finite() || !pw.is_finite() || pw <= 4.0 {
        return None;
    }
    let v_min = min_mv.saturating_sub(100).max(600);
    let v_max = max_mv.max(1150).max(v_min + 50);
    let frac = ((f32::from(pos_x) - (ox + VF_PAD_L)) / pw).clamp(0.0, 1.0);
    let raw_mv = v_min as f32 + frac * (v_max - v_min) as f32;
    let snapped = (raw_mv / 5.0).round() as u32 * 5;
    Some(snapped.clamp(min_mv, max_mv))
}

struct VfPlotTransform {
    px0: f32,
    py0: f32,
    pw: f32,
    ph: f32,
    v_min: u32,
    v_max: u32,
    f_min: u32,
    f_max: u32,
}

impl VfPlotTransform {
    fn map(&self, volt_mv: u32, freq_mhz: u32) -> (f32, f32) {
        let v_span = self.v_max.saturating_sub(self.v_min).max(1) as f32;
        let f_span = self.f_max.saturating_sub(self.f_min).max(1) as f32;
        let tx = ((volt_mv as f32 - self.v_min as f32) / v_span).clamp(0.0, 1.0);
        let ty = ((freq_mhz as f32 - self.f_min as f32) / f_span).clamp(0.0, 1.0);
        (self.px0 + tx * self.pw, self.py0 + self.ph * (1.0 - ty))
    }
}

fn paint_vf_curve(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ef: &Ef,
    p: &VfChartParams,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 80.0 || h < 40.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let px0 = ox + VF_PAD_L;
    let py0 = oy + VF_PAD_T;
    let pw = (w - VF_PAD_L - VF_PAD_R).max(1.0);
    let ph = (h - VF_PAD_T - VF_PAD_B).max(1.0);
    let plot = VfPlotTransform {
        px0,
        py0,
        pw,
        ph,
        v_min: p.v_min,
        v_max: p.v_max,
        f_min: p.f_min,
        f_max: p.f_max,
    };

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for i in 0..=3 {
            let y = py0 + ph * (i as f32 / 3.0);
            window.paint_quad(fill(
                Bounds::new(point(px(px0), px(y)), size(px(pw), px(1.0))),
                ef.chart_grid,
            ));
        }
        for i in 0..=4 {
            let x = px0 + pw * (i as f32 / 4.0);
            window.paint_quad(fill(
                Bounds::new(point(px(x), px(py0)), size(px(1.0), px(ph))),
                ef.chart_grid,
            ));
        }

        let mut paths = p.paths.borrow_mut();
        let stale = paths.bounds != bounds
            || paths.curve_gen != p.curve_gen
            || paths.core_offset_mhz != p.core_offset_mhz
            || paths.cap_mv != p.cap_mv
            || paths.v_min != p.v_min
            || paths.v_max != p.v_max
            || paths.f_min != p.f_min
            || paths.f_max != p.f_max;
        if stale {
            let deltas = nvapi_oc::compute_vf_deltas(
                &p.points,
                p.core_offset_mhz,
                p.cap_mv,
                p.delta_min_khz,
                p.delta_max_khz,
            );
            let mut stock_pts = Vec::with_capacity(p.points.len());
            let mut draft_pts = Vec::with_capacity(p.points.len());
            for (pt, &(_, delta_khz)) in p.points.iter().zip(&deltas) {
                if pt.voltage_mv < p.v_min || pt.voltage_mv > p.v_max {
                    continue;
                }
                let eff_mhz =
                    ((i64::from(pt.base_mhz) * 1000 + i64::from(delta_khz)).max(0) / 1000) as u32;
                stock_pts.push(plot.map(pt.voltage_mv, pt.base_mhz));
                draft_pts.push(plot.map(pt.voltage_mv, eff_mhz));
            }

            let stock_stroke = build_stroke_path(&stock_pts, 1.0);
            let draft_stroke = build_stroke_path(&draft_pts, 2.0);
            let draft_area = build_area_path(&draft_pts, py0 + ph);
            let knee_pt = p.cap_mv.and_then(|cap| {
                nvapi_oc::preview_peak_mhz(&p.points, p.core_offset_mhz, cap)
                    .map(|(eff, _)| plot.map(cap, eff))
            });

            *paths = VfChartPaths {
                bounds,
                curve_gen: p.curve_gen,
                core_offset_mhz: p.core_offset_mhz,
                cap_mv: p.cap_mv,
                v_min: p.v_min,
                v_max: p.v_max,
                f_min: p.f_min,
                f_max: p.f_max,
                stock_stroke,
                draft_area,
                draft_stroke,
                knee_pt,
            };
        }

        if let Some(ref stock) = paths.stock_stroke {
            window.paint_path(stock.clone(), ef.on_dark_secondary);
        }
        if let Some(ref area) = paths.draft_area {
            window.paint_path(area.clone(), ef.yellow_bar.alpha(0.196));
        }
        if let Some(ref draft) = paths.draft_stroke {
            window.paint_path(draft.clone(), ef.yellow_line);
        }

        if p.show_cap_marker {
            if let Some(cap) = p.cap_mv {
                let (cap_x, _) = plot.map(cap, p.f_min);
                window.paint_quad(fill(
                    Bounds::new(point(px(cap_x - 0.5), px(py0)), size(px(1.0), px(ph))),
                    ef.notice,
                ));
                if let Some((kx, ky)) = paths.knee_pt {
                    window.paint_quad(quad(
                        Bounds::new(point(px(kx - 3.0), px(ky - 3.0)), size(px(6.0), px(6.0))),
                        Corners::default(),
                        ef.yellow,
                        Edges::all(px(1.0)),
                        ef.band,
                        BorderStyle::Solid,
                    ));
                }
            }
        }

        if let (Some(lv), Some(lf)) = (p.live_volt_mv, p.live_clk_mhz) {
            if lv >= p.v_min {
                let (lx, ly) = plot.map(lv, lf);
                shape::paint_crosshair(window, point(px(lx), px(ly)), 9.0, ef.ok);
            }
        }
    });
}

fn build_stroke_path(pts: &[(f32, f32)], width: f32) -> Option<Path<Pixels>> {
    let (&(x0, y0), rest) = pts.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let mut builder = PathBuilder::stroke(px(width));
    builder.move_to(point(px(x0), px(y0)));
    for &(x, y) in rest {
        builder.line_to(point(px(x), px(y)));
    }
    builder.build().ok()
}

fn build_area_path(pts: &[(f32, f32)], bottom_y: f32) -> Option<Path<Pixels>> {
    let (&(x0, _), rest) = pts.split_first()?;
    let &(x_last, _) = rest.last()?;
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(x0), px(bottom_y)));
    for &(x, y) in pts {
        builder.line_to(point(px(x), px(y)));
    }
    builder.line_to(point(px(x_last), px(bottom_y)));
    builder.close();
    builder.build().ok()
}

fn vram_fraction(used: Option<u64>, total: Option<u64>) -> f32 {
    match (used, total) {
        (Some(u), Some(t)) if t > 0 => (u as f32 / t as f32).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

// =============================================================================
// Blender 5.3.0 Cycles OptiX GPU CAD Stage + Sub-Pixel Registered Telemetry HUD
// =============================================================================

/// Values the hologram painter reads each frame.
#[derive(Clone, Copy)]
struct Holo {
    temp_c: Option<f32>,
    fan_pct: Option<f32>,
    vram_frac: f32,
    selected: Option<&'static str>,
    /// Per `ZONES` entry: hover/selection highlight, eased over `dur::HOVER_COLOR`.
    lit: [f32; 4],
    /// Per `ZONES` entry: selection bracket travel, eased over `dur::SELECT`.
    sel: [f32; 4],
}

/// Hitboxes of `ZONES`, in the same order.
fn zone_hitboxes() -> [[f32; 4]; 4] {
    let h = &gpu_meta().hitboxes;
    [h.power, h.die, h.vram, h.fans]
}

fn gpu_model_area(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let top_pad = (h * 0.13).clamp(28.0, 54.0);
    let bottom_pad = 14.0;
    let side_pad = (w * 0.025).clamp(8.0, 22.0);
    Bounds::new(
        point(px(ox + side_pad), px(oy + top_pad)),
        size(
            px((w - 2.0 * side_pad).max(32.0)),
            px((h - top_pad - bottom_pad).max(32.0)),
        ),
    )
}

fn hit_test_gpu_zone(bounds: Bounds<Pixels>, pos: Point<Pixels>) -> Option<&'static str> {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 64.0 || h < 64.0 {
        return None;
    }
    let meta = gpu_meta();
    let dst = compute_fitted_bounds(
        gpu_model_area(bounds),
        meta.width as f32,
        meta.height as f32,
    );
    // Test from most-specific sub-component to broadest shroud hitbox so inner zones stay clickable.
    ZONES
        .into_iter()
        .zip(zone_hitboxes())
        .find(|(_, rect)| compute_subrect_bounds(dst, *rect).contains(&pos))
        .map(|(name, _)| name)
}

/// Zone reticle: four corner marks `outset` px outside the zone.
fn paint_zone_reticle(window: &mut Window, rect: Bounds<Pixels>, color: Hsla, thick: f32, outset: f32) {
    let rw: f32 = rect.size.width.into();
    let rh: f32 = rect.size.height.into();
    if !rw.is_finite() || !rh.is_finite() || rw < 6.0 || rh < 6.0 {
        return;
    }
    let arm = (rw.min(rh) * 0.24).clamp(6.0, 18.0);
    shape::paint_corner_marks(window, rect, arm, thick, outset, color);
}

/// `a` at 0, `b` at 1: stroke widths that follow a highlight.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Point at `deg` (0 = east, clockwise on screen) of the ellipse centred on `center`.
fn ellipse_point(center: (f32, f32), radii: (f32, f32), deg: f32) -> (f32, f32) {
    let a = deg.to_radians();
    (center.0 + radii.0 * a.cos(), center.1 + radii.1 * a.sin())
}

/// Stroked ellipse arc from `degs.0` to `degs.1`, one segment per 10 degrees at most.
fn paint_ellipse_arc(
    window: &mut Window,
    center: Point<Pixels>,
    radii: (f32, f32),
    degs: (f32, f32),
    stroke: f32,
    color: Hsla,
) {
    let sweep = degs.1 - degs.0;
    let finite = radii.0.is_finite() && radii.1.is_finite() && sweep.is_finite();
    if !finite || radii.0 <= 1.0 || radii.1 <= 1.0 || sweep <= 0.0 {
        return;
    }
    let c = (f32::from(center.x), f32::from(center.y));
    let steps = (sweep / 10.0).ceil().max(1.0) as usize;
    let mut path = PathBuilder::stroke(px(stroke));
    for i in 0..=steps {
        let (x, y) = ellipse_point(c, radii, degs.0 + sweep * i as f32 / steps as f32);
        if i == 0 {
            path.move_to(point(px(x), px(y)));
        } else {
            path.line_to(point(px(x), px(y)));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Dotted leader from a hardware anchor through an elbow to its readout.
fn paint_leader(
    window: &mut Window,
    anchor: Point<Pixels>,
    elbow: Point<Pixels>,
    end: Point<Pixels>,
    color: Hsla,
) {
    shape::paint_dotted_line(window, anchor, elbow, 2.0, 4.0, color);
    shape::paint_dotted_line(window, elbow, end, 2.0, 4.0, color);
}

fn paint_gpu_hologram(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ef: &Ef,
    model_img: Option<Arc<RenderImage>>,
    rotor: Option<(Arc<RenderImage>, &OrbitalAnimMeta, u32)>,
    s: Holo,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 64.0 || h < 64.0 {
        return;
    }

    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let meta = gpu_meta();
    let model_area = gpu_model_area(bounds);

    // 1. Paint Blender 5.3.0 Cycles OptiX Flagship RTX CAD Model
    let dst = if let Some(img) = model_img {
        let dst = paint_fitted_model(window, model_area, img, meta.width as f32, meta.height as f32);
        // The rotors' current cell over the still (cell 0 is the still itself).
        if let Some((atlas, anim, frame)) = rotor {
            paint_anim_cell(window, dst, anim, frame, 0, 0.0, atlas);
        }
        dst
    } else {
        compute_fitted_bounds(model_area, meta.width as f32, meta.height as f32)
    };
    let dst_w: f32 = dst.size.width.into();

    // 2. Project exact camera-calibrated hardware anchors
    let die_pt = project_uv(dst, meta.anchors.die);
    let fan_l_pt = project_uv(dst, meta.anchors.fan_left);
    let fan_r_pt = project_uv(dst, meta.anchors.fan_right);
    let vram_pt = project_uv(dst, meta.anchors.vram);
    let pwr_pt = project_uv(dst, meta.anchors.power_header);

    let [pwr_lit, die_lit, vram_lit, fan_lit] = s.lit;

    // 3. Zone reticles, painted as quads before the paths so path batches stay whole. The selected
    //    zone's marks travel in (G3 select); a hovered zone's marks turn grey to yellow (G3 hover).
    for (i, (zone, hitbox)) in ZONES.into_iter().zip(zone_hitboxes()).enumerate() {
        let rect = compute_subrect_bounds(dst, hitbox);
        if s.selected == Some(zone) {
            let outset = SELECT_TRAVEL * (1.0 - s.sel[i]);
            paint_zone_reticle(window, rect, ef.yellow_line, 1.6, outset);
        } else if s.lit[i] > 0.0 {
            let color = motion::mix(ef.ring_line, ef.yellow_line, s.lit[i]);
            paint_zone_reticle(window, rect, color, 1.8, 0.0);
        }
    }

    // 4. Thermal ring on the GPU die: healthy `ok`, hot `danger`, no reading `ring_line`.
    let thermal = match s.temp_c {
        Some(t) if t >= GPU_HOT_C => ef.danger,
        Some(_) => ef.ok,
        None => ef.ring_line,
    };
    let temp_norm = s
        .temp_c
        .map(|t| ((t - 30.0) / 60.0).clamp(0.0, 1.0))
        .unwrap_or(0.25);
    let die_rx = (dst_w * (0.042 + temp_norm * 0.014)).clamp(14.0, 44.0);
    let die_ry = die_rx * 0.58;
    paint_ellipse_arc(
        window,
        die_pt,
        (die_rx * 0.86, die_ry * 0.86),
        (0.0, 360.0),
        lerp(1.15, 1.6, die_lit),
        thermal,
    );

    // 5. Rotor rim tracks with the fan duty arc (never obscuring the rotors themselves).
    let duty_frac = s.fan_pct.map(|p| (p / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    let rotor_rx = (dst_w * 0.118).clamp(30.0, 108.0);
    let rotor_ry = rotor_rx * 0.62;
    let track = motion::mix(ef.ring_line, ef.yellow_line, fan_lit);
    for fan_center in [fan_l_pt, fan_r_pt] {
        paint_ellipse_arc(
            window,
            fan_center,
            (rotor_rx, rotor_ry),
            (0.0, 360.0),
            lerp(0.9, 1.2, fan_lit),
            track,
        );
        if duty_frac > 0.01 {
            paint_ellipse_arc(
                window,
                fan_center,
                (rotor_rx, rotor_ry),
                (-135.0, -135.0 + duty_frac * 270.0),
                lerp(1.75, 2.4, fan_lit),
                ef.yellow_bar,
            );
        }
    }

    // 6. Dotted leaders from the die, power header, right rotor rim and VRAM to their readouts.
    let die_end = point(px(ox + 148.0), px(oy + 76.0));
    paint_leader(
        window,
        die_pt,
        point(die_end.x + px(28.0), die_end.y),
        die_end,
        motion::mix(thermal, ef.yellow_line, die_lit),
    );

    let pwr_end = point(px(ox + 266.0), px(oy + 66.0));
    paint_leader(
        window,
        pwr_pt,
        point(pwr_end.x + px(24.0), pwr_end.y),
        pwr_end,
        motion::mix(ef.ring_line, ef.yellow_line, pwr_lit),
    );

    let fan_rim = point(fan_r_pt.x + px(rotor_rx * 0.45), fan_r_pt.y - px(rotor_ry * 0.78));
    let fan_end = point(px(ox + w - 186.0), px(oy + 54.0));
    paint_leader(
        window,
        fan_rim,
        point(fan_end.x - px(20.0), fan_end.y),
        fan_end,
        track,
    );

    let vram_base = if s.vram_frac > 0.75 {
        ef.notice
    } else {
        ef.ring_line
    };
    let vram_col = motion::mix(vram_base, ef.yellow_line, vram_lit);
    let vram_end = point(px(ox + w - 92.0), px(oy + 54.0));
    paint_leader(
        window,
        vram_pt,
        point(vram_end.x - px(24.0), vram_end.y),
        vram_end,
        vram_col,
    );
}

fn summarize_gpu_settings(s: &GpuOcSettings) -> String {
    let mut parts = Vec::new();
    if let Some(p) = s.power_limit_w {
        parts.push(format!("PL {p:.0}W"));
    }
    if let Some(c) = s.core_offset_mhz {
        parts.push(format!("Core {c:+}MHz"));
    }
    if let Some(v) = s.voltage_limit_mv {
        parts.push(format!("UV {v}mV"));
    }
    if let Some(vb) = s.voltage_boost_pct {
        parts.push(format!("Volt +{vb}%"));
    }
    if let Some(m) = s.mem_offset_mhz {
        parts.push(format!("Mem {m:+}MHz"));
    }
    if let Some(t) = s.temp_limit_c {
        parts.push(format!("Tmax {t}°C"));
    }
    if let Some(f) = s.fan_speed_pct {
        parts.push(format!("Fan {f}%"));
    } else {
        parts.push("Fan Auto".into());
    }
    parts.join(" · ")
}

fn update_hysteresis_opt(cell: &Cell<Option<f32>>, raw: Option<f32>, deadband: f32) -> Option<f32> {
    let next = match (cell.get(), raw) {
        (Some(prev), Some(val)) if (val - prev).abs() < deadband => Some(prev),
        (_, Some(val)) => Some(val.round()),
        (_, None) => None,
    };
    cell.set(next);
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipse_point_follows_screen_axes() {
        let (x, y) = ellipse_point((10.0, 20.0), (5.0, 3.0), 0.0);
        assert!((x - 15.0).abs() < 1e-4 && (y - 20.0).abs() < 1e-4);
        let (x, y) = ellipse_point((10.0, 20.0), (5.0, 3.0), 90.0);
        assert!((x - 10.0).abs() < 1e-4 && (y - 23.0).abs() < 1e-4);
    }

    #[test]
    fn vram_fraction_clamps_and_handles_missing() {
        assert_eq!(vram_fraction(Some(2), Some(8)), 0.25);
        assert_eq!(vram_fraction(Some(9), Some(8)), 1.0);
        assert_eq!(vram_fraction(Some(1), Some(0)), 0.0);
        assert_eq!(vram_fraction(None, Some(8)), 0.0);
    }

    #[test]
    fn knob_readout_prefers_dash_then_skip() {
        let lang = Lang::default();
        assert_eq!(knob_readout(lang, false, true, "300 W".into()).as_ref(), "—");
        assert_eq!(
            knob_readout(lang, true, false, "300 W".into()).as_ref(),
            tf(lang, "跳过", "SKIP")
        );
        assert_eq!(knob_readout(lang, true, true, "300 W".into()).as_ref(), "300 W");
    }

    #[test]
    fn gpu_info_change_skips_power_jitter_but_sees_driver_and_caps() {
        let old = GpuOcInfo {
            available: true,
            power_usage_w: 200.0,
            core_voltage_mv: 950,
            ..GpuOcInfo::default()
        };
        let jitter = GpuOcInfo {
            power_usage_w: 200.6,
            core_voltage_mv: 952,
            ..old.clone()
        };
        assert!(!gpu_info_changed(&old, &jitter));
        let volt_step = GpuOcInfo {
            core_voltage_mv: 960,
            ..old.clone()
        };
        assert!(gpu_info_changed(&old, &volt_step));
        let driver = GpuOcInfo {
            driver_version: "566.36".into(),
            ..old.clone()
        };
        assert!(gpu_info_changed(&old, &driver));
        let fan = GpuOcInfo {
            supports_fan_control: true,
            ..old.clone()
        };
        assert!(gpu_info_changed(&old, &fan));
    }

    #[test]
    fn zone_scroll_targets_knob_blocks() {
        assert_eq!(zone_scroll_y("power", false), 0.0);
        assert_eq!(zone_scroll_y("die", false), -90.0);
        assert_eq!(zone_scroll_y("vram", false), -360.0);
        assert_eq!(zone_scroll_y("fans", false), -540.0);
        assert_eq!(zone_scroll_y("vram", true), -(360.0 + VF_CHART_H));
        assert_eq!(zone_scroll_y("fans", true), -(540.0 + VF_CHART_H));
    }

    #[test]
    fn summarize_gpu_settings_formats_voltage_fields() {
        let s = GpuOcSettings {
            power_limit_w: Some(400.0),
            core_offset_mhz: Some(180),
            voltage_limit_mv: Some(950),
            voltage_boost_pct: Some(15),
            mem_offset_mhz: Some(500),
            ..Default::default()
        };
        let sum = summarize_gpu_settings(&s);
        assert!(sum.contains("PL 400W"));
        assert!(sum.contains("Core +180MHz"));
        assert!(sum.contains("UV 950mV"));
        assert!(sum.contains("Volt +15%"));
        assert!(sum.contains("Mem +500MHz"));
    }
}
