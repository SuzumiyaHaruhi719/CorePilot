//! Unit 03 (`// HARDWARE BAY`) — thermal and fans: channel bands, the interactive drag-and-drop
//! fan curve editor, AI calibration sweep, user profiles and the 3-step closed-loop AutoTune wizard.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use corepilot_core::fan::{self, CalibProgress, CurvePoint, FanChannel, FanState};
use corepilot_core::fan_autotune::io::{AbortInfo, AutoTuneParams, AutoTuneProgress, AutoTuneResult};
use corepilot_core::fan_autotune::model::Group as TuneGroup;
use corepilot_core::fan_autotune::{self, ResynthRequest};
use corepilot_core::store::{
    FanAutotuneState, FanConfig, FanProfile, FanProfilesState, MIN_SAFE_FAN_DUTY,
    apply_tuned_curves, calibrated_curve_from_points, default_fan_curve,
};
use corepilot_core::{CoreEvent, CoreRuntime, StoreSection, ui_visibility};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChip, EfConfirmBar, EfDataBand, EfDialog,
    EfDivider, EfEmpty, EfHazardBanner, EfHue, EfInput, EfKeyValue, EfNumeral, EfPanel, EfPlate,
    EfProgress, EfReadout, EfScrim, EfSectionTitle, EfSegmented, EfSlider, EfSparkline, EfStat,
    EfTab, EfTabs, EfTagPair, EfText, EfToggle, EfTone, EfTooltip, PlateSize, ProgressKind,
    TabsKind, ef_text, shape,
};
use corepilot_theme::{EndfieldIcon, Lang, endfield_icon, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, ClickEvent, ContentMask, Context,
    Corners, CursorStyle, Div, Edges, ElementId, Entity, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Path,
    PathBuilder, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled, Subscription,
    Task, Window, canvas, div, fill, point, px, quad, size,
};

use crate::app_model::CorePilotGlobal;

const CURVE_T_MIN: f32 = 20.0;
const CURVE_T_MAX: f32 = 100.0;
const CURVE_PAD_L: f32 = 42.0;
const CURVE_PAD_R: f32 = 18.0;
const CURVE_PAD_T: f32 = 18.0;
const CURVE_PAD_B: f32 = 30.0;
const MAX_CURVE_PTS: usize = 24;
const AUTOTUNE_HIST_CAP: usize = 180;

#[derive(Clone, Copy, PartialEq, Eq)]
enum WizardStep {
    Params,
    Running,
    Result,
}

#[derive(Clone, Copy)]
struct BuiltinPreset {
    id: &'static str,
    zh: &'static str,
    en: &'static str,
    manual_pct: Option<f32>,
    pts: &'static [(f32, f32)],
}

const PRESETS: &[BuiltinPreset] = &[
    BuiltinPreset {
        id: "preset-silent",
        zh: "静音",
        en: "Silent",
        manual_pct: None,
        pts: &[
            (30.0, 22.0),
            (50.0, 28.0),
            (65.0, 42.0),
            (78.0, 62.0),
            (88.0, 85.0),
        ],
    },
    BuiltinPreset {
        id: "preset-standard",
        zh: "标准",
        en: "Standard",
        manual_pct: None,
        pts: &[
            (30.0, 30.0),
            (45.0, 38.0),
            (55.0, 50.0),
            (65.0, 65.0),
            (75.0, 85.0),
            (85.0, 100.0),
        ],
    },
    BuiltinPreset {
        id: "preset-turbo",
        zh: "性能",
        en: "Turbo",
        manual_pct: None,
        pts: &[
            (30.0, 45.0),
            (45.0, 58.0),
            (60.0, 76.0),
            (72.0, 92.0),
            (80.0, 100.0),
        ],
    },
    BuiltinPreset {
        id: "preset-full",
        zh: "满速",
        en: "100%",
        manual_pct: Some(100.0),
        pts: &[(20.0, 100.0), (100.0, 100.0)],
    },
];

/// What the page says about whether the saved fan modes are in force, worst first.
#[derive(Clone, PartialEq, Debug)]
enum FanNotice {
    /// The sensord helper is not running: no board reading, no board write.
    HelperDown,
    /// Channels (names) whose chip keeps reading another duty than the one written.
    Stuck(String),
    /// NVML refused the last GPU fan write.
    GpuWrite(String),
    /// GPU fans sit at a fixed duty (%) this session did not send.
    GpuHeld(u32),
    /// The helper runs, but the board offers no header software can drive.
    NoBoardHeaders,
    /// Channels with a saved manual / curve mode nothing has sent this session.
    Pending(usize),
}

/// GPU fans are driven through NVML and follow the GPU's own temperature: the board-wide
/// presets, reset and calibration leave them out.
fn is_gpu_fan(id: &str) -> bool {
    id.starts_with("/gpu")
}

/// A channel whose saved mode is manual or curve while the engine has sent it nothing.
fn is_pending(ch: &FanChannel, configs: &HashMap<String, FanConfig>) -> bool {
    ch.controllable
        && ch.applied.is_none()
        && configs.get(&ch.id).is_some_and(|c| c.mode != "auto")
}

fn fan_notice(
    state: &FanState,
    configs: &HashMap<String, FanConfig>,
    labels: &HashMap<String, String>,
) -> Option<FanNotice> {
    if !state.helper_running {
        return Some(FanNotice::HelperDown);
    }
    let stuck: Vec<&str> = state
        .channels
        .iter()
        .filter(|c| c.stuck)
        .map(|c| labels.get(&c.id).map_or(c.name.as_str(), String::as_str))
        .collect();
    if !stuck.is_empty() {
        return Some(FanNotice::Stuck(stuck.join(", ")));
    }
    if let Some(e) = &state.gpu_error {
        return Some(FanNotice::GpuWrite(e.clone()));
    }
    if let Some(held) = state.channels.iter().find(|c| c.held) {
        return Some(FanNotice::GpuHeld(held.pct.unwrap_or(0.0).round() as u32));
    }
    if state.available && !state.supported {
        return Some(FanNotice::NoBoardHeaders);
    }
    let pending = state.channels.iter().filter(|c| is_pending(c, configs)).count();
    (pending > 0).then_some(FanNotice::Pending(pending))
}

/// Text and warning tone of a channel row's mode chip: the saved mode when the engine has it in
/// force, what is in the way when it has not. Three characters at most: the row is narrow, and
/// the saved mode stays readable in the panel beside it.
fn mode_badge(lang: Lang, saved: &str, ch: &FanChannel) -> (&'static str, Option<EfTone>) {
    match (saved, ch.applied.as_deref()) {
        _ if ch.stuck => (tf(lang, "未响应", "STUCK"), Some(EfTone::Danger)),
        _ if ch.held => (tf(lang, "被固定", "HELD"), Some(EfTone::Notice)),
        (_, Some("failsafe")) => (tf(lang, "回退", "SAFE"), Some(EfTone::Notice)),
        ("manual" | "curve", None) => (tf(lang, "未下发", "UNSENT"), Some(EfTone::Notice)),
        // The engine hands a curve fan back while its temperature source has no reading.
        ("curve", Some("auto")) => (tf(lang, "无读数", "NO TEMP"), Some(EfTone::Notice)),
        // From here on: what the engine has in force, which for a moment after a change
        // (or after a profile without this channel was loaded) is not what is saved.
        (_, Some("curve")) => (tf(lang, "曲线", "CURVE"), None),
        (_, Some("manual")) => (tf(lang, "手动", "MAN"), None),
        // The GPU page's own manual speed holds this fan.
        _ if ch.page_held => (tf(lang, "GPU页", "GPU PG"), None),
        _ => (tf(lang, "自动", "AUTO"), None),
    }
}

pub struct HwFansView {
    rt: Arc<CoreRuntime>,
    sub_view: usize, // 0 = Curve Editor, 1 = AutoTune Wizard

    fan_state: FanState,
    profiles: FanProfilesState,
    autotune: FanAutotuneState,
    selected_id: Option<String>,
    selection_seq: u64,
    show_all_headers: bool,
    editing_secondary: bool,

    // Interactive FanCurveEditor Canvas state
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    curve_paths: Rc<RefCell<CurvePaths>>,
    dragging_pt: Option<usize>,
    hovered_pt: Option<usize>,

    // Channel rename & profile name inputs
    rename_input: Entity<InputState>,
    editing_label: bool,
    profile_name_input: Entity<InputState>,
    save_as_open: bool,

    // AI calibration, sensor re-probe, resynth & abort loading states
    calibrating: bool,
    calib_progress: Option<CalibProgress>,
    probing: bool,
    resynthing: bool,
    aborting: bool,

    // 3-Step AutoTune Wizard state
    wizard_open: bool,
    wizard_step: WizardStep,
    tune_params: AutoTuneParams,
    retarget_temp_c: f32,
    tune_progress: Option<AutoTuneProgress>,
    tune_abort: Option<AbortInfo>,
    tune_trace: Arc<[f32]>,
    tune_result: Option<AutoTuneResult>,

    // Parity panels & confirmations
    fan_last_error: Option<String>,
    last_error_shown: motion::Lingering<String>,
    dirty_shown: motion::Lingering<String>,
    notice_shown: motion::Lingering<FanNotice>,
    calib_drawer_open: bool,
    passive_log_open: bool,
    confirm_reset: bool,
    confirm_calib: bool,
    confirm_delete_profile: motion::Lingering<(String, String)>,

    feedback: Option<(SharedString, bool)>,
    feedback_seq: u64,

    // Sticky hysteresis deadband caches (>=1°C / >=2%) preventing .5 boundary jitter on glides;
    // channel meters are keyed by channel id so a filter change never inherits another row's value.
    q_ch_duties: HashMap<String, f32>,
    q_op_temp: Cell<Option<f32>>,
    q_op_duty: Cell<Option<f32>>,

    active: Arc<AtomicBool>,
    wake_poll: async_channel::Sender<()>,
    _poll_task: Task<()>,
    _event_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HwFansView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let profiles = rt.fan_profiles();
        let autotune = rt.fan_autotune();
        let fan_last_error = rt.session_state().fan_last_error;
        let mut tune_params = autotune.params.clone();
        tune_params.allow_background_load = rt.settings().tune_allow_busy;
        let retarget_temp_c = autotune
            .result
            .as_ref()
            .map(|r| r.params.target_temp_c)
            .unwrap_or(tune_params.target_temp_c)
            .clamp(60.0, 88.0);

        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let profile_name_input = cx.new(|cx| InputState::new(window, cx));

        let subs = vec![
            cx.subscribe_in(&rename_input, window, |this, _, ev, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_label_rename(cx);
                }
            }),
            cx.subscribe_in(&profile_name_input, window, |this, _, ev, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.save_profile_as(cx);
                }
            }),
        ];

        // Async 1.5s fan telemetry poller off UI thread (drops automatically on unmount).
        // Parks on the wake channel while the chamber is inactive; skips polling while occluded.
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
                        .timer(Duration::from_millis(1500))
                        .await;
                    continue;
                }
                let (tx, rx) = async_channel::bounded::<FanState>(1);
                rt_poll.spawn_bg(async move {
                    let info = fan::fan_info().await;
                    let _ = tx.send(info).await;
                });
                let fetched = rx.recv().await.ok();

                let keep_going = this
                    .update_in(cx, |view, _, cx| {
                        let mut dirty = false;
                        let next_err = view.rt.session_state().fan_last_error;
                        if view.fan_last_error != next_err {
                            view.fan_last_error = next_err;
                            dirty = true;
                        }
                        if let Some(state) = fetched {
                            if fan_state_changed(&view.fan_state, &state) {
                                view.ingest_fan_state(state);
                                dirty = true;
                            }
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
                    .timer(Duration::from_millis(1500))
                    .await;
            }
        });

        // CoreEvent listener for FanCalibProgress, FanAutotuneProgress/Aborted, and StoreChanged.
        let mut rx = rt.subscribe_events();
        let event_task = cx.spawn(async move |this, cx| {
            loop {
                match rx.recv().await {
                    Ok(CoreEvent::FanCalibProgress(p)) => {
                        // AutoTune's calibration phase publishes the same event; only the
                        // sweep this view started (calibrating already set) shows progress.
                        let ok = this
                            .update(cx, |view, cx| {
                                if view.calibrating {
                                    view.calib_progress = Some(p);
                                    cx.notify();
                                }
                            })
                            .is_ok();
                        if !ok {
                            break;
                        }
                    }
                    Ok(CoreEvent::FanAutotuneProgress(p)) => {
                        let ok = this
                            .update(cx, |view, cx| {
                                if let Some(t) = p.cpu_temp.filter(|t| t.is_finite()) {
                                    view.tune_trace = push_capped(&view.tune_trace, t);
                                }
                                view.tune_progress = Some(p);
                                cx.notify();
                            })
                            .is_ok();
                        if !ok {
                            break;
                        }
                    }
                    Ok(CoreEvent::FanAutotuneAborted(info)) => {
                        let ok = this
                            .update(cx, |view, cx| {
                                view.aborting = false;
                                view.tune_abort = Some(info);
                                view.wizard_step = WizardStep::Params;
                                cx.notify();
                            })
                            .is_ok();
                        if !ok {
                            break;
                        }
                    }
                    Ok(CoreEvent::StoreChanged(
                        section @ (StoreSection::FanProfiles | StoreSection::FanAutotune),
                    )) => {
                        let ok = this
                            .update(cx, |view, cx| {
                                let profiles = view.rt.fan_profiles();
                                let fan_last_error = view.rt.session_state().fan_last_error;
                                // FanAutotuneState has no PartialEq: its section always repaints.
                                let mut dirty = matches!(section, StoreSection::FanAutotune);
                                if dirty {
                                    view.autotune = view.rt.fan_autotune();
                                }
                                if view.profiles != profiles {
                                    view.profiles = profiles;
                                    dirty = true;
                                }
                                if view.fan_last_error != fan_last_error {
                                    view.fan_last_error = fan_last_error;
                                    dirty = true;
                                }
                                if dirty {
                                    cx.notify();
                                }
                            })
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
            sub_view: 0,
            // Until the first reading arrives the helper counts as running: its absence is
            // something the poll finds out, not the page's opening state.
            fan_state: FanState {
                helper_running: true,
                ..FanState::default()
            },
            profiles,
            autotune,
            selected_id: None,
            selection_seq: 0,
            show_all_headers: false,
            editing_secondary: false,
            canvas_bounds: Rc::new(Cell::new(Bounds::default())),
            curve_paths: Rc::default(),
            dragging_pt: None,
            hovered_pt: None,
            rename_input,
            editing_label: false,
            profile_name_input,
            save_as_open: false,
            calibrating: false,
            calib_progress: None,
            probing: false,
            resynthing: false,
            aborting: false,
            wizard_open: false,
            wizard_step: WizardStep::Params,
            tune_params,
            retarget_temp_c,
            tune_progress: None,
            tune_abort: None,
            tune_trace: Arc::from([]),
            tune_result: None,
            fan_last_error,
            last_error_shown: motion::Lingering::new(),
            dirty_shown: motion::Lingering::new(),
            notice_shown: motion::Lingering::new(),
            calib_drawer_open: false,
            passive_log_open: false,
            confirm_reset: false,
            confirm_calib: false,
            confirm_delete_profile: motion::Lingering::new(),
            feedback: None,
            feedback_seq: 0,
            q_ch_duties: HashMap::new(),
            q_op_temp: Cell::new(None),
            q_op_duty: Cell::new(None),
            active,
            wake_poll,
            _poll_task: poll_task,
            _event_task: event_task,
            _subscriptions: subs,
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        let prev = self.active.swap(active, Ordering::Relaxed);
        if !prev && active {
            // Full channel = a wake is already pending.
            let _ = self.wake_poll.try_send(());
            cx.notify();
        }
    }

    pub fn set_sub_view(&mut self, ix: usize, cx: &mut Context<Self>) {
        let next = ix.min(1);
        self.sub_view = next;
        if next == 1 {
            self.open_autotune_wizard(cx);
        } else {
            self.wizard_open = false;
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

    fn ingest_fan_state(&mut self, state: FanState) {
        // Track headers that ever spun >= 150 RPM so "仅活动" filter hides disconnected headers.
        let mut newly_spun: Vec<String> = Vec::new();
        for ch in &state.channels {
            if ch.rpm.is_some_and(|r| r >= 150.0)
                && !self.profiles.spun_fans.iter().any(|s| s == &ch.id)
            {
                newly_spun.push(ch.id.clone());
            }
        }
        if !newly_spun.is_empty() {
            self.rt.update_fan_profiles(false, |fp| {
                for id in newly_spun {
                    if !fp.spun_fans.contains(&id) {
                        fp.spun_fans.push(id);
                    }
                }
            });
            self.profiles = self.rt.fan_profiles();
        }

        // Seed default group assignments for AutoTune wizard if empty.
        if self.tune_params.groups.is_empty() && !state.channels.is_empty() {
            let mut seeded_cpu = false;
            for ch in &state.channels {
                if !ch.controllable || ch.id.starts_with("/gpu") {
                    continue;
                }
                let active = ch.rpm.is_some_and(|r| r >= 150.0)
                    || self.profiles.spun_fans.iter().any(|s| s == &ch.id);
                if !active {
                    continue;
                }
                let lower = ch.name.to_lowercase();
                let is_cpu = lower.contains("cpu") || lower.contains("pump") || !seeded_cpu;
                if is_cpu {
                    seeded_cpu = true;
                    self.tune_params.groups.insert(ch.id.clone(), TuneGroup::Cpu);
                } else {
                    self.tune_params
                        .groups
                        .insert(ch.id.clone(), TuneGroup::Case);
                }
            }
        }

        self.fan_state = state;

        // Auto-select first visible controllable channel if none chosen yet.
        let still_present = self
            .selected_id
            .as_deref()
            .is_some_and(|id| self.fan_state.channels.iter().any(|c| c.id == id));
        if !still_present {
            let next = self.visible_channels().first().map(|c| c.id.clone());
            if next != self.selected_id {
                self.selection_seq = self.selection_seq.wrapping_add(1);
            }
            self.selected_id = next;
            self.clear_missing_secondary();
        }
        self.requantize_duties();
    }

    /// Sticky >=2% hysteresis deadband per channel so minor PWM jitter settles cleanly to 0 FPS.
    fn requantize_duties(&mut self) {
        let channels = &self.fan_state.channels;
        self.q_ch_duties
            .retain(|id, _| channels.iter().any(|c| &c.id == id && c.pct.is_some()));
        for ch in channels {
            let Some(pct) = ch.pct else {
                continue;
            };
            let clamped = pct.clamp(0.0, 100.0);
            match self.q_ch_duties.get_mut(&ch.id) {
                Some(q) if (clamped - *q).abs() < 2.0 => {}
                Some(q) => *q = clamped.round(),
                None => {
                    self.q_ch_duties.insert(ch.id.clone(), clamped.round());
                }
            }
        }
    }

    fn visible_channels(&self) -> Vec<&FanChannel> {
        let out: Vec<&FanChannel> = self
            .fan_state
            .channels
            .iter()
            .filter(|ch| {
                self.show_all_headers
                    || ch.rpm.is_some_and(|r| r >= 150.0)
                    || self.profiles.spun_fans.iter().any(|s| s == &ch.id)
                    || self.profiles.configs.contains_key(&ch.id)
            })
            .collect();
        if out.is_empty() {
            self.fan_state.channels.iter().collect()
        } else {
            out
        }
    }

    fn selected_channel(&self) -> Option<&FanChannel> {
        self.selected_id
            .as_deref()
            .and_then(|id| self.fan_state.channels.iter().find(|c| c.id == id))
            .or_else(|| self.fan_state.channels.first())
    }

    fn selected_config(&self) -> FanConfig {
        let Some(id) = self.selected_id.as_deref() else {
            return FanConfig::default();
        };
        let mut cfg = self
            .profiles
            .configs
            .get(id)
            .cloned()
            .unwrap_or_default();
        if cfg.temp_source_id.is_none() {
            cfg.temp_source_id = self.default_temp_id_for(id);
        }
        if cfg.curve.len() < 2 {
            cfg.curve = default_fan_curve();
        }
        cfg
    }

    /// Temperature a new curve on `id` follows: the GPU's own for a GPU fan, the CPU's otherwise.
    fn default_temp_id_for(&self, id: &str) -> Option<String> {
        if is_gpu_fan(id) {
            self.default_gpu_temp_id().or_else(|| self.default_cpu_temp_id())
        } else {
            self.default_cpu_temp_id()
        }
    }

    /// Hands GPU fans something else left at a fixed duty back to the driver's curve.
    fn release_gpu_fans(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        self.rt.spawn_bg(async move {
            let _ = tx.send(fan::gpu_fans_release().await).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    match res {
                        Ok(()) => view.set_feedback(
                            tf(lang, "显卡风扇已交还驱动自动曲线", "GPU fans released to the driver curve"),
                            true,
                        ),
                        Err(e) => view.set_feedback(
                            format!("{}: {e}", tf(lang, "交还失败", "Release failed")),
                            false,
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Sends the saved configuration to the fans now (the banner's and the action row's button).
    fn apply_now(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.rt.resend_fan_configs();
        self.fan_last_error = self.rt.session_state().fan_last_error;
        match &self.fan_last_error {
            None => self.set_feedback(tf(lang, "已下发当前配置", "Configuration sent to the fans"), true),
            Some(e) => self.set_feedback(format!("{}: {e}", tf(lang, "下发失败", "Send failed")), false),
        }
        cx.notify();
    }

    fn default_cpu_temp_id(&self) -> Option<String> {
        for pat in ["tctl", "tdie", "cpu package", "package", "cpu"] {
            if let Some(t) = self
                .fan_state
                .temps
                .iter()
                .find(|t| t.name.to_lowercase().contains(pat))
            {
                return Some(t.id.clone());
            }
        }
        self.fan_state.temps.first().map(|t| t.id.clone())
    }

    fn default_gpu_temp_id(&self) -> Option<String> {
        for pat in ["gpu core", "gpu"] {
            if let Some(t) = self
                .fan_state
                .temps
                .iter()
                .find(|t| t.name.to_lowercase().contains(pat))
            {
                return Some(t.id.clone());
            }
        }
        None
    }

    /// Leaves GPU-assist editing when the selected channel has no secondary curve.
    fn clear_missing_secondary(&mut self) {
        if self.editing_secondary
            && self.selected_config().curve2.as_deref().unwrap_or(&[]).is_empty()
        {
            self.editing_secondary = false;
        }
    }

    fn select_channel(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected_id.as_deref() != Some(id.as_str()) {
            self.selection_seq = self.selection_seq.wrapping_add(1);
        }
        self.selected_id = Some(id);
        self.editing_label = false;
        self.dragging_pt = None;
        self.clear_missing_secondary();
        cx.notify();
    }

    fn mutate_selected_config(
        &mut self,
        push_to_engine: bool,
        f: impl FnOnce(&mut FanConfig),
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected_id.clone() else {
            return;
        };
        let default_src = self.default_temp_id_for(&id);
        let entry = self
            .profiles
            .configs
            .entry(id.clone())
            .or_insert_with(|| {
                FanConfig {
                    temp_source_id: default_src.clone(),
                    ..Default::default()
                }
            });
        f(entry);
        let updated = entry.clone();
        if push_to_engine {
            self.rt.update_fan_profiles(true, |fp| {
                fp.configs.insert(id, updated);
            });
            self.profiles = self.rt.fan_profiles();
        }
        cx.notify();
    }

    fn commit_label_rename(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id.clone() else {
            self.editing_label = false;
            return;
        };
        let label = self.rename_input.read(cx).value().trim().to_string();
        self.rt.update_fan_profiles(false, |fp| {
            if label.is_empty() {
                fp.labels.remove(&id);
            } else {
                fp.labels.insert(id, label);
            }
        });
        self.profiles = self.rt.fan_profiles();
        self.editing_label = false;
        cx.notify();
    }

    fn apply_preset(&mut self, preset: &BuiltinPreset, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let custom_curve = self.profiles.preset_curves.get(preset.id).cloned();
        let pts: Vec<CurvePoint> = custom_curve.unwrap_or_else(|| {
            preset
                .pts
                .iter()
                .map(|&(temp_c, duty)| CurvePoint { temp_c, duty })
                .collect()
        });
        let default_src = self.default_cpu_temp_id();
        // Apply preset across all active/visible controllable channels (matching reference parity),
        // falling back to the selected channel if none reported controllable yet.
        let mut target_ids: Vec<String> = self
            .visible_channels()
            .into_iter()
            .filter(|c| c.controllable && !is_gpu_fan(&c.id))
            .map(|c| c.id.clone())
            .collect();
        if target_ids.is_empty() {
            if let Some(sel) = self.selected_id.clone().filter(|id| !is_gpu_fan(id)) {
                target_ids.push(sel);
            }
        }
        let preset_id = preset.id.to_string();
        self.rt.update_fan_profiles(true, |fp| {
            for id in &target_ids {
                let entry = fp.configs.entry(id.clone()).or_default();
                if let Some(manual) = preset.manual_pct {
                    entry.mode = "manual".into();
                    entry.manual_pct = manual;
                } else {
                    entry.mode = "curve".into();
                    entry.curve = pts.clone();
                }
                if entry.temp_source_id.is_none() {
                    entry.temp_source_id = default_src.clone();
                }
            }
            fp.active_profile_id = Some(preset_id);
        });
        self.profiles = self.rt.fan_profiles();
        self.clear_missing_secondary();
        self.set_feedback(
            format!(
                "{} 「{}」",
                tf(lang, "已应用预设方案", "Applied preset"),
                tf(lang, preset.zh, preset.en)
            ),
            true,
        );
        cx.notify();
    }

    fn save_custom_preset_curve(&mut self, preset_id: &str, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let curve = self.selected_config().curve;
        let pid = preset_id.to_string();
        self.rt.update_fan_profiles(false, |fp| {
            fp.preset_curves.insert(pid, curve);
        });
        self.profiles = self.rt.fan_profiles();
        self.set_feedback(
            tf(
                lang,
                "已保存当前曲线至该内置预设",
                "Saved current curve to built-in preset",
            ),
            true,
        );
        cx.notify();
    }

    fn reset_custom_preset_curve(&mut self, preset_id: &str, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let pid = preset_id.to_string();
        self.rt.update_fan_profiles(false, |fp| {
            fp.preset_curves.remove(&pid);
        });
        self.profiles = self.rt.fan_profiles();
        if let Some(preset) = PRESETS.iter().find(|p| p.id == preset_id).copied() {
            self.apply_preset(&preset, cx);
        }
        self.set_feedback(
            tf(lang, "已恢复预设内置默认曲线", "Restored built-in preset curve"),
            true,
        );
        cx.notify();
    }

    fn reset_default_curve(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let default_src = self.default_cpu_temp_id();
        let mut target_ids: Vec<String> = self
            .fan_state
            .channels
            .iter()
            .filter(|c| c.controllable)
            .map(|c| c.id.clone())
            .collect();
        if target_ids.is_empty() {
            if let Some(sel) = self.selected_id.clone() {
                target_ids.push(sel);
            }
        }
        let gpu_src = self.default_gpu_temp_id();
        self.rt.update_fan_profiles(true, |fp| {
            for id in target_ids {
                let gpu = is_gpu_fan(&id);
                let c = fp.configs.entry(id).or_default();
                if gpu && c.temp_source_id.is_none() {
                    c.temp_source_id = gpu_src.clone();
                }
                c.mode = "auto".into();
                c.curve = default_fan_curve();
                c.min_duty = 20.0;
                c.spin_up_pct = 100.0;
                c.spin_down_pct = 100.0;
                if c.temp_source_id.is_none() {
                    c.temp_source_id = default_src.clone();
                }
            }
            fp.active_profile_id = None;
        });
        self.profiles = self.rt.fan_profiles();
        self.clear_missing_secondary();
        self.set_feedback(
            tf(lang, "已重置所有风扇为默认自动策略", "Reset all fans to stock auto defaults"),
            true,
        );
        cx.notify();
    }

    fn save_current_profile(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        if let Some(active_id) = self.profiles.active_profile_id.clone() {
            self.rt.update_fan_profiles(false, |fp| {
                let snapshot = fp.configs.clone();
                if let Some(p) = fp.profiles.iter_mut().find(|p| p.id == active_id) {
                    p.configs = snapshot;
                }
            });
            self.profiles = self.rt.fan_profiles();
            self.set_feedback(tf(lang, "已保存当前风控方案", "Saved active fan profile"), true);
            cx.notify();
        } else {
            self.save_as_open = true;
            cx.notify();
        }
    }

    fn save_profile_as(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let name = self.profile_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let id = format!(
            "fan-prof-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
        self.rt.update_fan_profiles(false, |fp| {
            let configs = fp.configs.clone();
            fp.profiles.push(FanProfile {
                id: id.clone(),
                name: name.clone(),
                configs,
            });
            fp.active_profile_id = Some(id);
        });
        self.profiles = self.rt.fan_profiles();
        self.save_as_open = false;
        self.set_feedback(format!("{} 「{name}」", tf(lang, "已另存方案", "Saved profile")), true);
        cx.notify();
    }

    fn load_profile(&mut self, pid: String, cx: &mut Context<Self>) {
        let Some(prof) = self
            .profiles
            .profiles
            .iter()
            .find(|p| p.id == pid)
            .cloned()
        else {
            return;
        };
        self.rt.update_fan_profiles(true, |fp| {
            fp.configs = prof.configs;
            fp.active_profile_id = Some(pid);
        });
        self.profiles = self.rt.fan_profiles();
        self.clear_missing_secondary();
        cx.notify();
    }

    fn delete_profile(&mut self, pid: String, cx: &mut Context<Self>) {
        self.rt.update_fan_profiles(false, |fp| {
            fp.profiles.retain(|p| p.id != pid);
            if fp.active_profile_id.as_deref() == Some(pid.as_str()) {
                fp.active_profile_id = None;
            }
        });
        self.profiles = self.rt.fan_profiles();
        cx.notify();
    }

    fn reprobe_sensors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.probing {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.probing = true;
        self.set_feedback(
            tf(
                lang,
                "正在重新探测主板传感器与风控通道...",
                "Re-probing motherboard sensors & fan headers...",
            ),
            true,
        );
        cx.notify();

        let rt = Arc::clone(&self.rt);
        cx.spawn_in(window, async move |this, cx| {
            let fetch_once = |rt: &Arc<CoreRuntime>| {
                let (tx, rx) = async_channel::bounded::<FanState>(1);
                rt.spawn_bg(async move {
                    let info = fan::fan_info().await;
                    let _ = tx.send(info).await;
                });
                rx
            };

            let mut state = fetch_once(&rt).recv().await.ok();
            if state.as_ref().is_some_and(|s| s.channels.is_empty()) {
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                state = fetch_once(&rt).recv().await.ok();
            }

            if let Some(state) = state {
                if !state.channels.is_empty() {
                    let rt_push = Arc::clone(&rt);
                    rt.spawn_bg(async move {
                        rt_push.push_fan_configs_now();
                    });
                }
                let _ = this.update_in(cx, |view, _, cx| {
                    view.probing = false;
                    let ch_count = state.channels.len();
                    view.ingest_fan_state(state);
                    if ch_count > 0 {
                        view.set_feedback(
                            format!(
                                "{} ({ch_count} {})",
                                tf(lang, "已探测到主板风控通道", "Detected fan headers"),
                                tf(lang, "通道", "CH")
                            ),
                            true,
                        );
                    } else {
                        view.set_feedback(
                            tf(
                                lang,
                                "仍未检测到主板风控通道，请确认已以管理员身份运行且 sensord 服务正常",
                                "No fan headers detected — verify Administrator elevation & sensord",
                            ),
                            false,
                        );
                    }
                    cx.notify();
                });
            } else {
                let _ = this.update(cx, |view, cx| {
                    view.probing = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_ai_calibration(&mut self, cx: &mut Context<Self>) {
        if self.calibrating {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.calibrating = true;
        self.calib_progress = None;
        self.set_feedback(
            tf(lang, "正在执行 AI 风扇特性扫频校准...", "Running AI PWM↔RPM sweep..."),
            true,
        );
        cx.notify();

        // The sweep result is applied in the background task itself, so it lands even if
        // this view is gone by the time the sweep finishes.
        let rt = Arc::clone(&self.rt);
        let default_src = self.default_cpu_temp_id();
        let (tx, rx) = async_channel::bounded(1);
        self.rt.spawn_bg(async move {
            let res = fan::fan_calibrate(Vec::new())
                .await
                .map_err(|e| e.to_string())
                .map(|calibs| {
                    let mut applied_n = 0usize;
                    rt.update_fan_profiles(true, |fp| {
                        for cal in calibs.iter().filter(|c| !c.disconnected) {
                            let entry = fp.configs.entry(cal.control_id.clone()).or_default();
                            entry.mode = "curve".into();
                            entry.curve = calibrated_curve_from_points(cal, cal.min_start_duty);
                            entry.min_duty = cal.min_start_duty.max(MIN_SAFE_FAN_DUTY);
                            if entry.temp_source_id.is_none() {
                                entry.temp_source_id = default_src.clone();
                            }
                            applied_n += 1;
                        }
                    });
                    rt.update_fan_autotune(|at| at.calibrations = calibs);
                    applied_n
                });
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.calibrating = false;
                    view.calib_progress = None;
                    match res {
                        Ok(applied_n) => {
                            view.profiles = view.rt.fan_profiles();
                            view.autotune = view.rt.fan_autotune();
                            view.set_feedback(
                                format!(
                                    "{} ({applied_n} {})",
                                    tf(lang, "AI 校准完成并生成曲线", "Calibration complete"),
                                    tf(lang, "通道", "ch")
                                ),
                                true,
                            );
                        }
                        Err(e) => view.set_feedback(
                            format!("{}: {e}", tf(lang, "校准失败", "Calibration failed")),
                            false,
                        ),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // =========================================================================
    // AutoTune Wizard Operations
    // =========================================================================

    fn open_autotune_wizard(&mut self, cx: &mut Context<Self>) {
        self.wizard_open = true;
        self.sub_view = 1;
        if self.wizard_step != WizardStep::Running {
            self.wizard_step = WizardStep::Params;
            self.tune_abort = None;
        }
        cx.notify();
    }

    fn close_wizard(&mut self, cx: &mut Context<Self>) {
        self.wizard_open = false;
        self.sub_view = 0;
        cx.notify();
    }

    fn start_autotune(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let mut params = self.tune_params.clone();
        if let Some(ref prev) = self.autotune.result {
            if !prev.calibrations.is_empty() {
                params.reuse_calibration = Some(prev.calibrations.clone());
            }
        }
        if let Err(err) = params.sanitized() {
            self.set_feedback(
                format!("{}: {err}", tf(lang, "参数校验失败", "Invalid params")),
                false,
            );
            cx.notify();
            return;
        }

        self.aborting = false;
        self.wizard_step = WizardStep::Running;
        self.tune_progress = None;
        self.tune_abort = None;
        self.tune_trace = Arc::from([]);
        cx.notify();

        let rt_bg = Arc::clone(&self.rt);
        let (tx, rx) = async_channel::bounded(1);
        self.rt.spawn_bg(async move {
            let res = rt_bg
                .fan_autotune_start(params)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| match res {
                    Ok(result) => {
                        view.aborting = false;
                        view.retarget_temp_c = result.params.target_temp_c.clamp(60.0, 88.0);
                        view.tune_result = Some(result);
                        view.wizard_step = WizardStep::Result;
                        cx.notify();
                    }
                    Err(e) => {
                        view.aborting = false;
                        view.wizard_step = WizardStep::Params;
                        view.set_feedback(
                            format!("{}: {e}", tf(lang, "自动调优中止", "AutoTune stopped")),
                            false,
                        );
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn resynth_from_result(
        &mut self,
        base: AutoTuneResult,
        relax_ceil_100: bool,
        new_target_temp_c: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        if self.resynthing {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.resynthing = true;
        cx.notify();

        let mut params = base.params.clone();
        if relax_ceil_100 {
            params.noise_ceil_pct = 100.0;
        }
        if let Some(target_c) = new_target_temp_c {
            params.target_temp_c = target_c.clamp(60.0, 88.0);
        }
        let req = ResynthRequest {
            params: params.clone(),
            model: base.model,
            model_gpu: base.model_gpu,
            calibrations: base.calibrations.clone(),
            p_design: base.p_design,
            p_design_gpu: base.p_design_gpu,
        };
        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded(1);
        self.rt.spawn_bg(async move {
            let res = handle
                .spawn_blocking(move || {
                    fan_autotune::fan_autotune_resynth(req).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.resynthing = false;
                    match res {
                        Ok(resp) => {
                            let mut updated = base;
                            updated.params = params;
                            updated.curves = resp.curves;
                            updated.w_points = resp.w_points;
                            updated.gpu_w_points = resp.gpu_w_points;
                            updated.effective_target = resp.effective_target;
                            updated.effective_target_gpu = resp.effective_target_gpu;
                            updated.warnings = resp.warnings;
                            if view.wizard_open {
                                view.tune_result = Some(updated);
                            } else {
                                view.apply_autotune_result(updated, cx);
                            }
                            view.set_feedback(
                                tf(
                                    lang,
                                    "已按新参数重算热力曲线",
                                    "Re-synthesized curves from model",
                                ),
                                true,
                            );
                            cx.notify();
                        }
                        Err(e) => {
                            view.set_feedback(
                                format!("{}: {e}", tf(lang, "重算失败", "Resynth failed")),
                                false,
                            );
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn apply_autotune_result(&mut self, res: AutoTuneResult, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let cpu_src = res.cpu_source_id.clone();
        let gpu_src = res.gpu_source_id.clone();
        let curves = res.curves.clone();
        self.rt.update_fan_profiles(true, |fp| {
            apply_tuned_curves(fp, &curves, cpu_src.as_deref(), gpu_src.as_deref());
        });
        self.rt.update_fan_autotune(|at| {
            at.params = res.params.clone();
            at.result = Some(res);
            at.passive_paused = false;
        });
        self.profiles = self.rt.fan_profiles();
        self.autotune = self.rt.fan_autotune();
        self.wizard_open = false;
        self.sub_view = 0;
        self.set_feedback(
            tf(lang, "已应用闭环智能调优曲线", "Applied closed-loop AutoTune curves"),
            true,
        );
        cx.notify();
    }

    // =========================================================================
    // Interactive FanCurveEditor Pointer Math
    // =========================================================================

    /// Stored config of the selected channel, borrowed (no defaults filled in).
    fn stored_config(&self) -> Option<&FanConfig> {
        self.profiles.configs.get(self.selected_id.as_deref()?)
    }

    fn selected_min_duty(&self) -> f32 {
        self.stored_config()
            .map_or_else(|| FanConfig::default().min_duty, |c| c.min_duty)
    }

    fn active_curve_points(&self) -> Vec<CurvePoint> {
        let stored = self.stored_config().map_or(&[][..], |c| {
            if self.editing_secondary {
                c.curve2.as_deref().unwrap_or(&[])
            } else {
                &c.curve
            }
        });
        let mut pts = if stored.len() < 2 {
            default_fan_curve()
        } else {
            stored.to_vec()
        };
        pts.sort_by(|a, b| a.temp_c.total_cmp(&b.temp_c));
        pts
    }

    fn set_active_curve_points(
        &mut self,
        mut pts: Vec<CurvePoint>,
        push_to_engine: bool,
        cx: &mut Context<Self>,
    ) {
        pts.sort_by(|a, b| a.temp_c.total_cmp(&b.temp_c));
        let secondary = self.editing_secondary;
        self.mutate_selected_config(
            push_to_engine,
            |c| {
                c.mode = "curve".into();
                if secondary {
                    c.curve2 = Some(pts);
                } else {
                    c.curve = pts;
                }
            },
            cx,
        );
    }

    fn plot_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let b = self.canvas_bounds.get();
        let ox: f32 = b.origin.x.into();
        let oy: f32 = b.origin.y.into();
        let w: f32 = b.size.width.into();
        let h: f32 = b.size.height.into();
        let pw = w - CURVE_PAD_L - CURVE_PAD_R;
        let ph = h - CURVE_PAD_T - CURVE_PAD_B;
        if !pw.is_finite() || !ph.is_finite() || pw < 24.0 || ph < 24.0 {
            return None;
        }
        Some((ox + CURVE_PAD_L, oy + CURVE_PAD_T, pw, ph))
    }

    fn hit_test_point(&self, pos: Point<Pixels>, pts: &[CurvePoint]) -> Option<usize> {
        let (px0, py0, pw, ph) = self.plot_rect()?;
        let mx: f32 = pos.x.into();
        let my: f32 = pos.y.into();
        let mut best: Option<(usize, f32)> = None;
        for (i, pt) in pts.iter().enumerate() {
            let (cx, cy) = curve_pt_to_screen(pt, px0, py0, pw, ph);
            let dist = ((mx - cx).powi(2) + (my - cy).powi(2)).sqrt();
            if dist <= 13.0 && best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((i, dist));
            }
        }
        best.map(|(i, _)| i)
    }

    fn screen_to_curve_pt(&self, pos: Point<Pixels>, min_duty: f32) -> Option<CurvePoint> {
        let (px0, py0, pw, ph) = self.plot_rect()?;
        let mx: f32 = pos.x.into();
        let my: f32 = pos.y.into();
        let t_norm = ((mx - px0) / pw).clamp(0.0, 1.0);
        let d_norm = (1.0 - (my - py0) / ph).clamp(0.0, 1.0);
        let temp_c = (CURVE_T_MIN + t_norm * (CURVE_T_MAX - CURVE_T_MIN)).round();
        let duty = (d_norm * 100.0).round().clamp(min_duty.clamp(0.0, 100.0), 100.0);
        Some(CurvePoint { temp_c, duty })
    }

    fn on_curve_mouse_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let mut pts = self.active_curve_points();
        let hit = self.hit_test_point(ev.position, &pts);

        match ev.button {
            MouseButton::Right => {
                if let Some(ix) = hit {
                    if pts.len() > 2 {
                        pts.remove(ix);
                        self.dragging_pt = None;
                        self.hovered_pt = None;
                        self.set_active_curve_points(pts, true, cx);
                    }
                }
            }
            MouseButton::Left => {
                if let Some(ix) = hit {
                    if ev.click_count >= 2 && pts.len() > 2 {
                        pts.remove(ix);
                        self.dragging_pt = None;
                        self.hovered_pt = None;
                        self.set_active_curve_points(pts, true, cx);
                    } else {
                        self.dragging_pt = Some(ix);
                        self.hovered_pt = Some(ix);
                        cx.notify();
                    }
                } else if ev.click_count >= 2 && pts.len() < MAX_CURVE_PTS {
                    if let Some(new_pt) =
                        self.screen_to_curve_pt(ev.position, self.selected_min_duty())
                    {
                        pts.push(new_pt);
                        self.set_active_curve_points(pts, true, cx);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_curve_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let mut pts = self.active_curve_points();
        if let Some(ix) = self.dragging_pt {
            if ev.pressed_button == Some(MouseButton::Left) && ix < pts.len() {
                if let Some(mut next_pt) =
                    self.screen_to_curve_pt(ev.position, self.selected_min_duty())
                {
                    // Keep temperature strictly ordered between neighbors so dragged index never jumps!
                    let t_lo = if ix > 0 {
                        (pts[ix - 1].temp_c + 1.0).min(CURVE_T_MAX)
                    } else {
                        CURVE_T_MIN
                    };
                    let t_hi = if ix + 1 < pts.len() {
                        (pts[ix + 1].temp_c - 1.0).max(CURVE_T_MIN)
                    } else {
                        CURVE_T_MAX
                    };
                    next_pt.temp_c = next_pt.temp_c.clamp(t_lo, t_hi);
                    // Sub-degree / sub-percent moves land on the same rounded point: no re-render.
                    if next_pt == pts[ix] {
                        return;
                    }
                    pts[ix] = next_pt;
                    // Live visual preview during drag — commit to fan_set_config on mouse-up!
                    self.set_active_curve_points(pts, false, cx);
                }
                return;
            } else {
                // Button released outside
                self.dragging_pt = None;
                self.set_active_curve_points(pts, true, cx);
                return;
            }
        }

        let hit = self.hit_test_point(ev.position, &pts);
        if hit != self.hovered_pt {
            self.hovered_pt = hit;
            cx.notify();
        }
    }

    fn on_curve_mouse_up(&mut self, _ev: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.dragging_pt.take().is_some() {
            let pts = self.active_curve_points();
            self.set_active_curve_points(pts, true, cx);
        }
    }

    // =========================================================================
    // Slider bindings
    // =========================================================================

    /// Selected-channel config slider: previews on change, pushes to the engine on release.
    fn config_slider(
        id: &'static str,
        value: f32,
        (min, max, step): (f32, f32, f32),
        floor: f32,
        apply: fn(&mut FanConfig, f32),
        cx: &Context<Self>,
    ) -> EfSlider {
        let set = |push: bool| {
            by_value(cx.listener(move |this: &mut Self, v: &f32, _, cx| {
                let v = v.round().clamp(floor, max);
                this.mutate_selected_config(push, |c| apply(c, v), cx);
            }))
        };
        EfSlider::new(id, value, min, max)
            .step(step)
            .on_change(set(false))
            .on_commit(set(true))
    }

    /// Wizard parameter slider writing into `tune_params`.
    fn tune_slider(
        id: &'static str,
        value: f32,
        (min, max, step): (f32, f32, f32),
        apply: fn(&mut AutoTuneParams, f32),
        cx: &Context<Self>,
    ) -> EfSlider {
        EfSlider::new(id, value, min, max)
            .step(step)
            .on_change(by_value(cx.listener(move |this: &mut Self, v: &f32, _, cx| {
                apply(&mut this.tune_params, v.round().clamp(min, max));
                cx.notify();
            })))
    }

    fn retarget_slider(id: &'static str, value: f32, cx: &Context<Self>) -> EfSlider {
        EfSlider::new(id, value, 60.0, 88.0)
            .step(1.0)
            .on_change(by_value(cx.listener(|this: &mut Self, v: &f32, _, cx| {
                this.retarget_temp_c = v.round().clamp(60.0, 88.0);
                cx.notify();
            })))
    }

    // =========================================================================
    // Render Sections
    // =========================================================================

    fn render_action_row(&self, lang: Lang, cx: &Context<Self>) -> Div {
        let ef = Ef::of(cx);
        let active_curve_preset = self.profiles.active_profile_id.as_deref().and_then(|id| {
            PRESETS
                .iter()
                .find(|p| p.id == id && p.manual_pct.is_none())
                .map(|p| p.id)
        });

        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.))
            .items_center()
            .child(
                EfButton::new(
                    "fan-open-autotune",
                    tf(lang, "智能调优 AutoTune", "SMART AUTOTUNE"),
                    ButtonKind::Primary,
                )
                .icon(EndfieldIcon::Bolt)
                .busy(self.wizard_step == WizardStep::Running)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.open_autotune_wizard(cx);
                })),
            )
            .child(
                EfButton::new(
                    "fan-ai-calib",
                    if self.calibrating {
                        tf(lang, "校准中...", "Calibrating...")
                    } else {
                        tf(lang, "AI 智能校准", "AI Calibrate")
                    },
                    ButtonKind::Secondary,
                )
                .disabled(!self.fan_state.supported)
                .busy(self.calibrating)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.confirm_calib = true;
                    cx.notify();
                })),
            )
            .child(
                EfButton::new(
                    "fan-reprobe-top",
                    if self.probing {
                        tf(lang, "探测中...", "Probing...")
                    } else {
                        tf(lang, "重新探测传感器", "Re-probe")
                    },
                    ButtonKind::Secondary,
                )
                .busy(self.probing)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.reprobe_sensors(window, cx);
                })),
            )
            .child(
                EfButton::new("fan-reset-curve", tf(lang, "重置默认", "Reset All"), ButtonKind::Text)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_reset = true;
                        cx.notify();
                    })),
            )
            .child(EfDivider::new().vertical().length(20.0))
            .child({
                let active = self.profiles.active_profile_id.as_deref();
                let selected = PRESETS.iter().position(|p| Some(p.id) == active);
                let items = PRESETS
                    .iter()
                    .map(|p| {
                        let name = tf(lang, p.zh, p.en);
                        EfTab::new(if self.profiles.preset_curves.contains_key(p.id) {
                            SharedString::from(format!("{name} · {}", tf(lang, "已自定义", "Custom")))
                        } else {
                            SharedString::from(name)
                        })
                    })
                    .collect();
                EfTabs::new("fan-preset", TabsKind::Capsule, items, selected.unwrap_or(0))
                    .when(selected.is_none(), EfTabs::none_selected)
                    .on_select(by_value(cx.listener(|this, ix: &usize, _, cx| {
                        if let Some(preset) = PRESETS.get(*ix) {
                            this.apply_preset(preset, cx);
                        }
                    })))
            })
            .when_some(active_curve_preset, |row, preset_id| {
                let is_customized = self.profiles.preset_curves.contains_key(preset_id);
                row.child(
                    EfButton::new(
                        "fan-preset-save-custom",
                        tf(lang, "覆盖预设曲线", "Save Preset"),
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.save_custom_preset_curve(preset_id, cx);
                    })),
                )
                .when(is_customized, |row| {
                    row.child(
                        EfButton::new(
                            "fan-preset-reset-custom",
                            tf(lang, "恢复内置曲线", "Restore Built-in"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.reset_custom_preset_curve(preset_id, cx);
                        })),
                    )
                })
            })
            .child(div().flex_1())
            .child(
                EfChip::new(
                    "fan-toggle-all",
                    if self.show_all_headers {
                        tf(lang, "显示全部", "All Headers")
                    } else {
                        tf(lang, "仅活动风扇", "Active Only")
                    },
                    ChipKind::Filter,
                )
                .selected(self.show_all_headers)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.show_all_headers = !this.show_all_headers;
                    cx.notify();
                })),
            )
            .child(
                EfButton::new("fan-apply-now", tf(lang, "立即应用", "Apply Now"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_now(cx))),
            )
            .child(
                div()
                    .id("fan-boot-apply-label")
                    .tooltip(corepilot_theme::ef::tooltip(tf(
                        lang,
                        "开启后，CorePilot 每次启动都会自动下发这里保存的风扇配置；关闭时风扇保持 BIOS 曲线，直到你点「立即应用」或改动设置。",
                        "When on, CorePilot sends the saved fan configuration at every start. When off, the fans stay on the BIOS curve until you press Apply Now or change a setting.",
                    )))
                    .child(ef_text(
                        EfText::LabelCjk,
                        tf(lang, "启动时自动下发", "APPLY AT START"),
                        ef.ink_secondary,
                        cx,
                    )),
            )
            .child(
                EfToggle::new("fan-boot-apply", self.profiles.apply_on_startup).on_change(by_value(
                    cx.listener(|this, on: &bool, _, cx| {
                        let on = *on;
                        this.rt.update_fan_profiles(false, |fp| {
                            fp.apply_on_startup = on;
                        });
                        this.profiles = this.rt.fan_profiles();
                        cx.notify();
                    }),
                )),
            )
    }

    fn render_notice(&self, lang: Lang, notice: &FanNotice, cx: &Context<Self>) -> EfHazardBanner {
        // Secondary, all of them: the page's one yellow primary action is AutoTune (MASTER).
        let apply = |label: &'static str| {
            EfButton::new("fan-notice-apply", label, ButtonKind::Secondary)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_now(cx)))
        };
        match notice {
            FanNotice::HelperDown => EfHazardBanner::new(
                "fan-notice",
                tf(lang, "传感助手未运行", "SENSOR HELPER NOT RUNNING"),
            )
            .desc(tf(
                lang,
                "读不到主板风扇，也无法下发转速。确认 sensord.exe 与 CorePilot 在同一目录，且未被安全软件拦截。",
                "Board fans cannot be read or driven. Check that sensord.exe sits beside CorePilot and is not blocked by security software.",
            ))
            .tone(EfTone::Danger)
            .action(
                EfButton::new(
                    "fan-notice-reprobe",
                    tf(lang, "重新探测", "Re-probe"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(self.probing)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.reprobe_sensors(window, cx);
                })),
            ),
            FanNotice::Stuck(names) => EfHazardBanner::new(
                "fan-notice",
                tf(lang, "风扇没有跟随设定", "FANS NOT FOLLOWING"),
            )
            .desc(format!(
                "{names}: {}",
                tf(
                    lang,
                    "转速已写入，但主板读回的是别的值。通常是 Armoury Crate / FanXpert 等软件在改写，或 BIOS 锁定了该通道。关掉它们后点「重新下发」。",
                    "the duty was written, but the board reads back another value. Usually Armoury Crate / FanXpert or a similar tool rewrites it, or the BIOS locks the header. Close them, then press Send Again.",
                )
            ))
            .tone(EfTone::Danger)
            .action(apply(tf(lang, "重新下发", "Send Again"))),
            FanNotice::GpuWrite(err) => EfHazardBanner::new(
                "fan-notice",
                tf(lang, "显卡风扇写入失败", "GPU FAN WRITE FAILED"),
            )
            .desc(err.clone())
            .tone(EfTone::Danger)
            .action(apply(tf(lang, "重新下发", "Send Again"))),
            FanNotice::GpuHeld(pct) => EfHazardBanner::new(
                "fan-notice",
                format!("{} {pct}%", tf(lang, "显卡风扇被固定在", "GPU FANS HELD AT")),
            )
            .desc(tf(
                lang,
                "这个转速不是本次运行下发的：多半是上次退出时没有交还，或其他超频软件设置的。它不会随温度变化，直到交还给驱动。",
                "This duty was not sent in this session: most likely an earlier exit never handed the fans back, or another tuning tool set it. It does not follow temperature until released to the driver.",
            ))
            .tone(EfTone::Notice)
            .action(
                EfButton::new(
                    "fan-notice-release",
                    tf(lang, "交还驱动自动", "Release to Auto"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.release_gpu_fans(cx))),
            ),
            FanNotice::NoBoardHeaders => EfHazardBanner::new(
                "fan-notice",
                tf(lang, "主板未提供可控风扇通道", "NO CONTROLLABLE BOARD HEADERS"),
            )
            .desc(tf(
                lang,
                "传感助手在运行，但这块主板的风扇控制芯片没有开放软件控制。",
                "The sensor helper runs, but this board's fan controller exposes nothing software can drive.",
            ))
            .tone(EfTone::Notice),
            FanNotice::Pending(count) => EfHazardBanner::new(
                "fan-notice",
                tf(lang, "当前配置尚未下发", "CONFIGURATION NOT SENT YET"),
            )
            .desc(format!(
                "{count} {}",
                tf(
                    lang,
                    "个通道显示的是保存的设置，风扇此刻仍由 BIOS / 驱动控制。点「立即应用」下发；打开「启动时自动下发」后每次启动都会自动生效。",
                    "channel(s) show saved settings while the BIOS / driver still runs the fans. Press Apply Now to send them; turn on Apply At Start to have it happen at every launch.",
                )
            ))
            .tone(EfTone::Notice)
            .action(apply(tf(lang, "立即应用", "Apply Now"))),
        }
    }

    fn render_calib_progress(&self, lang: Lang, cx: &Context<Self>) -> Option<AnyElement> {
        let ef = Ef::of(cx);
        let p = self.calib_progress.as_ref()?;
        let frac =
            ((p.fan_index as f32 + p.duty / 100.0) / p.fan_total.max(1) as f32).clamp(0.0, 1.0);
        let rpm_s = p
            .rpm
            .map(|r| format!("{r:.0} RPM"))
            .unwrap_or_else(|| "— RPM".into());
        Some(motion::enter(
            h_flex()
                .w_full()
                .gap(px(12.))
                .child(ef_text(
                    EfText::Caption,
                    format!(
                        "{} [{}/{}] {} · {:.0}% → {rpm_s}",
                        tf(lang, "AI 风扇校准", "AI CALIB"),
                        p.fan_index + 1,
                        p.fan_total,
                        p.name,
                        p.duty
                    ),
                    ef.ink_body,
                    cx,
                ))
                .child(div().flex_1().child(EfProgress::new("fan-calib", frac, ProgressKind::Bar)))
                .child(EfReadout::new(format!("{:.0}%", frac * 100.0))),
            "fan-calib-progress",
            (0.0, 8.0),
            0,
            cx,
        ))
    }

    fn render_profiles_row(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let ef = Ef::of(cx);
        // 304 = input 200 + gap 8 + an upper bound of 96 for the OK button.
        let save_as_w = motion::expand("fan-save-as", self.save_as_open, 304.0, window, cx);

        let mut profiles: Vec<AnyElement> = Vec::with_capacity(self.profiles.profiles.len());
        for prof in &self.profiles.profiles {
            let active = self.profiles.active_profile_id.as_deref() == Some(prof.id.as_str());
            let del_id = ElementId::Name(format!("fan-prof-del-{}", prof.id).into());
            let (hover, hovered) = motion::hover_state(del_id.clone(), window, cx);
            let hover_t = motion::toward(
                ElementId::Name(format!("fan-prof-del-t-{}", prof.id).into()),
                hovered,
                dur::HOVER_COLOR,
                window,
                cx,
            );
            let pid_load = prof.id.clone();
            let pid_del = prof.id.clone();
            let pname_del = prof.name.clone();
            // G3 insert list item: a new profile chip enters from (0, 8).
            profiles.push(motion::enter(
                h_flex()
                    .gap(px(2.))
                    .child(
                        EfChip::new(
                            ElementId::Name(format!("fan-prof-{}", prof.id).into()),
                            prof.name.clone(),
                            ChipKind::Filter,
                        )
                        .selected(active)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.load_profile(pid_load.clone(), cx);
                        })),
                    )
                    .child(
                        div()
                            .id(del_id)
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_hover(move |h, _, cx| {
                                hover.update(cx, |v, cx| {
                                    if *v != *h {
                                        *v = *h;
                                        cx.notify();
                                    }
                                })
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.confirm_delete_profile
                                    .set(Some((pid_del.clone(), pname_del.clone())));
                                cx.notify();
                            }))
                            .child(endfield_icon(
                                EndfieldIcon::Close,
                                10.0,
                                motion::mix(ef.ink_muted, ef.danger, hover_t),
                            )),
                    ),
                ElementId::Name(format!("fan-prof-in-{}", prof.id).into()),
                (0.0, 8.0),
                0,
                cx,
            ));
        }

        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.))
            .items_center()
            .child(ef_text(EfText::LabelCjk, tf(lang, "方案:", "PROFILES:"), ef.ink_secondary, cx))
            .children(profiles)
            .child(
                EfButton::new("fan-prof-save", tf(lang, "保存", "Save"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.save_current_profile(cx);
                    })),
            )
            .child(
                EfButton::new("fan-prof-save-as", tf(lang, "另存为", "Save As"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .selected(self.save_as_open)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.save_as_open = !this.save_as_open;
                        cx.notify();
                    })),
            )
            .when(save_as_w > 0.0, |row| {
                // G3: expand plus content enter.
                row.child(
                    div().max_w(px(save_as_w)).overflow_hidden().child(motion::enter(
                        h_flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(
                                EfInput::new("fan-prof-name", &self.profile_name_input)
                                    .placeholder(tf(lang, "输入风控方案名称...", "Profile name..."))
                                    .width(200.0),
                            )
                            .child(
                                EfButton::new("fan-prof-ok", tf(lang, "确定", "OK"), ButtonKind::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.save_profile_as(cx);
                                    })),
                            ),
                        "fan-save-as-in",
                        (0.0, 8.0),
                        0,
                        cx,
                    )),
                )
            })
    }

    /// Last smart tune strip, retarget, calibration data and passive learning toggles.
    fn render_tune_row(&self, lang: Lang, cx: &Context<Self>) -> Option<Div> {
        let ef = Ef::of(cx);
        let result = self.autotune.result.as_ref();
        if result.is_none() && self.autotune.calibrations.is_empty() {
            return None;
        }
        let row = h_flex().w_full().flex_wrap().gap(px(8.)).items_center();
        let Some(res) = result else {
            let cnt = self.autotune.calibrations.len();
            return Some(
                row.child(
                    EfChip::new(
                        "fan-calib-drawer-standalone",
                        format!("{} ({cnt})", tf(lang, "校准数据", "Calib Data")),
                        ChipKind::Filter,
                    )
                    .selected(self.calib_drawer_open)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.calib_drawer_open = !this.calib_drawer_open;
                        cx.notify();
                    })),
                ),
            );
        };
        let paused = self.autotune.passive_paused;
        let passive_on = self.autotune.passive_enabled;
        let calib_cnt = res.calibrations.len();
        let log_cnt = self.autotune.passive_log.len();
        let caption = format!(
            "{} {:.1}°C · {:.0}W{}",
            tf(lang, "实测验证", "TUNED"),
            res.validation.t_v,
            res.p_design,
            fmt_finished_at(res.finished_at_ms)
        );
        Some(
            row.child(ef_text(EfText::Caption, caption, ef.ink_body, cx))
                .child(Self::retarget_slider("fan-retarget-strip", self.retarget_temp_c, cx).width(160.0))
                .child(
                    EfButton::new(
                        "fan-resynth-strip",
                        format!("{} {:.0}°C", tf(lang, "重算目标", "Retarget"), self.retarget_temp_c),
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .busy(self.resynthing)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        let target = this.retarget_temp_c;
                        if let Some(res) = this.autotune.result.clone() {
                            this.resynth_from_result(res, false, Some(target), cx);
                        }
                    })),
                )
                .child(
                    EfChip::new(
                        "fan-calib-drawer-btn",
                        format!("{} ({calib_cnt})", tf(lang, "校准数据", "Calib")),
                        ChipKind::Filter,
                    )
                    .selected(self.calib_drawer_open)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.calib_drawer_open = !this.calib_drawer_open;
                        cx.notify();
                    })),
                )
                .child(
                    EfChip::new(
                        "fan-passive-toggle",
                        if paused {
                            tf(lang, "被动学习(已暂停)", "Passive (Paused)")
                        } else if passive_on {
                            tf(lang, "被动学习: 开", "Passive: ON")
                        } else {
                            tf(lang, "被动学习: 关", "Passive: OFF")
                        },
                        ChipKind::Filter,
                    )
                    .selected(passive_on && !paused)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.rt.update_fan_autotune(|at| {
                            if at.passive_paused {
                                at.passive_paused = false;
                                at.passive_enabled = true;
                            } else {
                                at.passive_enabled = !at.passive_enabled;
                            }
                        });
                        this.autotune = this.rt.fan_autotune();
                        cx.notify();
                    })),
                )
                .child(
                    EfChip::new(
                        "fan-passive-log-btn",
                        format!("{} ({log_cnt})", tf(lang, "学习记录", "Log")),
                        ChipKind::Filter,
                    )
                    .selected(self.passive_log_open)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.passive_log_open = !this.passive_log_open;
                        cx.notify();
                    })),
                ),
        )
    }

    /// Calibration-data and passive-log drawers, each expanding under the tune row.
    fn render_drawers(
        &self,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Option<AnyElement>; 2] {
        let ef = Ef::of(cx);
        let calibs = self
            .autotune
            .result
            .as_ref()
            .map(|r| &r.calibrations)
            .filter(|c| !c.is_empty())
            .unwrap_or(&self.autotune.calibrations);
        // One 22 px tag per line plus the 6 gap bounds the wrapped height from above.
        let calib_h = motion::expand(
            "fan-calib-drawer",
            self.calib_drawer_open,
            calibs.len() as f32 * 28.0,
            window,
            cx,
        );
        let logs = &self.autotune.passive_log;
        let log_rows = logs.len().clamp(1, 6);
        let log_h = motion::expand(
            "fan-passive-log-drawer",
            self.passive_log_open,
            log_rows as f32 * 28.0,
            window,
            cx,
        );

        let calib_drawer = (calib_h > 0.0).then(|| {
            drawer(
                calib_h,
                motion::enter(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(calibs.iter().map(|c| {
                            let max_rpm = c.points.iter().map(|p| p.rpm).fold(0.0_f32, f32::max);
                            EfTagPair::new(
                                c.name.clone(),
                                if c.disconnected {
                                    tf(lang, "未连接", "OFFLINE").to_string()
                                } else {
                                    format!("MIN {:.0}% · MAX {:.0} RPM", c.min_start_duty, max_rpm)
                                },
                            )
                        })),
                    "fan-calib-drawer-in",
                    (0.0, 8.0),
                    0,
                    cx,
                ),
            )
        });
        let log_drawer = (log_h > 0.0).then(|| {
            drawer(
                log_h,
                motion::enter(
                    v_flex()
                        .w_full()
                        .when(logs.is_empty(), |col| {
                            col.child(ef_text(
                                EfText::Caption,
                                tf(
                                    lang,
                                    "尚无被动漂移修正记录（高负载运行时自动监测并微调）",
                                    "No passive drift adjustments logged yet",
                                ),
                                ef.ink_secondary,
                                cx,
                            ))
                        })
                        .children(logs.iter().rev().take(6).map(|entry| {
                            EfKeyValue::new(
                                format!(
                                    "{} · Δ {:+.1}°C (residual {:+.1}°C)",
                                    entry.axis.to_uppercase(),
                                    entry.delta_c,
                                    entry.median_residual_c
                                ),
                                fmt_finished_at(entry.at_ms.max(0.0) as u64),
                            )
                        })),
                    "fan-passive-log-drawer-in",
                    (0.0, 8.0),
                    0,
                    cx,
                ),
            )
        });
        [calib_drawer, log_drawer]
    }

    fn render_channels(
        &self,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let channels = self.visible_channels();

        let mut bands: Vec<AnyElement> = Vec::with_capacity(channels.len());
        for (ix, ch) in channels.iter().enumerate() {
            let meter = self.q_ch_duties.get(&ch.id).map(|q| q / 100.0);
            let display_name = self
                .profiles
                .labels
                .get(&ch.id)
                .cloned()
                .unwrap_or_else(|| ch.name.clone());
            let saved_mode = self.profiles.configs.get(&ch.id).map_or("auto", |c| c.mode.as_str());
            let (mode_badge, badge_tone) = mode_badge(lang, saved_mode, ch);
            let rpm_s = ch
                .rpm
                .filter(|r| r.is_finite())
                .map(|r| {
                    let id = ElementId::Name(format!("fan-ch-rpm-{}", ch.id).into());
                    format!("{:.0} RPM", motion::glide(id, r, window, cx))
                })
                .unwrap_or_else(|| "— RPM".into());

            let pct_s = ch
                .pct
                .filter(|p| p.is_finite())
                .map(|p| {
                    let id = ElementId::Name(format!("fan-ch-pct-{}", ch.id).into());
                    format!("{:.0}%", motion::glide(id, p, window, cx))
                })
                .unwrap_or_else(|| "—".into());
            let ch_id = ch.id.clone();
            let band = EfDataBand::new(ElementId::Name(format!("fan-ch-{}", ch.id).into()), display_name)
                .bar(ef.data)
                .secondary(rpm_s)
                .value(pct_s)
                .trailing(EfChip::new(
                    ElementId::Name(format!("fan-ch-mode-{}", ch.id).into()),
                    mode_badge,
                    ChipKind::Code,
                ))
                .selected(self.selected_id.as_deref() == Some(ch.id.as_str()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_channel(ch_id.clone(), cx);
                }))
                .index(ix);
            let band = match badge_tone {
                Some(tone) => band.status(tone),
                None => band,
            };
            bands.push(match meter {
                Some(fraction) => band.meter(fraction).into_any_element(),
                None => band.into_any_element(),
            });
        }

        let panel = EfPanel::new()
            .title(tf(lang, "风扇通道", "FAN CHANNELS"))
            .code(format!("{} CH", channels.len()));
        let panel = if channels.is_empty() {
            // Say which of the three it is: no helper, no data yet, or a board with nothing to drive.
            let (title, desc) = if !self.fan_state.helper_running {
                (
                    tf(lang, "传感助手未运行", "Sensor Helper Not Running"),
                    tf(
                        lang,
                        "读取和控制主板风扇都靠 sensord.exe：确认它与 CorePilot 在同一目录、未被安全软件拦截，并以管理员身份运行。",
                        "Board fans are read and driven through sensord.exe: check that it sits beside CorePilot, is not blocked by security software, and that CorePilot runs as Administrator.",
                    ),
                )
            } else if !self.fan_state.available {
                (
                    tf(lang, "正在读取风扇通道", "Reading Fan Channels"),
                    tf(lang, "传感助手已启动，等待第一组读数。", "The sensor helper is up; waiting for its first reading."),
                )
            } else {
                (
                    tf(lang, "主板未提供可控风扇通道", "No Controllable Fan Headers"),
                    tf(
                        lang,
                        "传感助手在运行，但这块主板的风扇控制芯片没有开放软件控制。",
                        "The sensor helper runs, but this board's fan controller exposes nothing software can drive.",
                    ),
                )
            };
            panel.child(
                EfEmpty::new(title)
                .desc(desc)
                .action(
                    EfButton::new(
                        "fan-reprobe-sensors",
                        if self.probing {
                            tf(lang, "正在探测...", "Probing...")
                        } else {
                            tf(lang, "重新探测传感器", "Re-probe Sensors")
                        },
                        ButtonKind::Secondary,
                    )
                    .busy(self.probing)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.reprobe_sensors(window, cx);
                    })),
                ),
            )
        } else {
            // G3 remove = parent swap: a filter change replaces the whole list.
            let list = Cell::new(Some(v_flex().children(bands).into_any_element()));
            let list_key = u64::from(self.show_all_headers);
            panel.child(motion::swap(
                "fan-ch-list",
                list_key,
                SwapDir::None,
                move |key, _, _| if key == list_key { list.take() } else { None },
                window,
                cx,
            ))
        };

        div()
            .id("fan-channels-scroll")
            // 380: a row keeps about 95 px for the name beside the status dot, RPM, duty and chip.
            .w(px(380.))
            .h_full()
            .flex_none()
            .overflow_y_scrollbar()
            .child(panel)
    }

    fn render_curve_panel(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> EfPanel {
        let ef = Ef::of(cx);
        let cfg = self.selected_config();
        let ch = self.selected_channel();
        let ch_title: SharedString = ch
            .map(|c| {
                self.profiles
                    .labels
                    .get(&c.id)
                    .cloned()
                    .unwrap_or_else(|| c.name.clone())
                    .into()
            })
            .unwrap_or_else(|| tf(lang, "未选择通道", "NO CHANNEL").into());

        let has_curve2 = cfg.curve2.as_deref().is_some_and(|c| c.len() >= 2);
        let pts = self.active_curve_points();
        let active_src_id = if self.editing_secondary {
            cfg.temp_source_id2.as_deref()
        } else {
            cfg.temp_source_id.as_deref()
        };
        let raw_live_temp = active_src_id.and_then(|sid| {
            self.fan_state
                .temps
                .iter()
                .find(|t| t.id == sid)
                .and_then(|t| t.c)
        });
        let raw_live_duty = raw_live_temp.map(|t| eval_curve(&pts, t).clamp(cfg.min_duty, 100.0));
        let op_readout: SharedString = match (raw_live_temp, raw_live_duty) {
            (Some(t), Some(d)) => format!("{t:.1}°C → {d:.0}%").into(),
            _ => "—°C → —%".into(),
        };
        // Glided operating point with sticky hysteresis deadband (>=1°C / >=2% -> 0 FPS when steady).
        let q_live_temp = update_fan_hysteresis_opt(
            &self.q_op_temp,
            raw_live_temp.map(|t| t.clamp(CURVE_T_MIN, CURVE_T_MAX)),
            1.0,
        );
        let q_live_duty = update_fan_hysteresis_opt(
            &self.q_op_duty,
            raw_live_duty.map(|d| d.clamp(0.0, 100.0)),
            2.0,
        );
        let live_temp = q_live_temp.map(|t| motion::glide("fan-op-temp", t, window, cx));
        let live_duty = q_live_duty.map(|d| motion::glide("fan-op-duty", d, window, cx));
        let rename_w = motion::expand("fan-rename", self.editing_label, 180.0, window, cx);
        // Keyed by channel so a newly selected channel lands at rest instead of animating.
        let sel_key = ch.map_or("", |c| c.id.as_str());
        let manual_h = motion::expand(
            ElementId::Name(format!("fan-manual-{sel_key}").into()),
            cfg.mode == "manual",
            84.0,
            window,
            cx,
        );

        let hero_rpm: SharedString = ch
            .and_then(|c| c.rpm)
            .filter(|r| r.is_finite())
            .map(|r| {
                let shown = motion::glide(
                    ElementId::Name(format!("fan-hero-rpm-{sel_key}").into()),
                    r,
                    window,
                    cx,
                );
                format!("{shown:.0}")
            })
            .unwrap_or_else(|| "—".into())
            .into();
        let hero_pct: SharedString = ch
            .and_then(|c| c.pct)
            .filter(|p| p.is_finite())
            .map(|p| {
                let shown = motion::glide(
                    ElementId::Name(format!("fan-hero-pct-{sel_key}").into()),
                    p,
                    window,
                    cx,
                );
                format!("{shown:.0}%")
            })
            .unwrap_or_else(|| "—".into())
            .into();
        let mode_ix = match cfg.mode.as_str() {
            "manual" => 1,
            "curve" => 2,
            _ => 0,
        };

        let bounds_cell = Rc::clone(&self.canvas_bounds);
        let curve_paths = Rc::clone(&self.curve_paths);
        let pts_paint = pts.clone();
        let min_duty = cfg.min_duty;
        let hovered = self.hovered_pt;
        let dragging = self.dragging_pt;
        let is_sec = self.editing_secondary;
        // MASTER 6.2 hover: the node fill eases plate -> yellow over HOVER_COLOR.
        let node_t: Vec<f32> = (0..pts.len())
            .map(|i| {
                let on = dragging == Some(i) || hovered == Some(i);
                motion::toward(ElementId::from(("fan-node", i)), on, dur::HOVER_COLOR, window, cx)
            })
            .collect();

        let hero = h_flex()
            .w_full()
            .gap(px(32.))
            .items_end()
            .child(EfNumeral::new(hero_rpm).label("ACTIVE FAN SPEED").unit("RPM"))
            .child(EfStat::new("PWM DUTY", hero_pct))
            .child(EfStat::new(
                "TARGET",
                ch.and_then(|c| c.target)
                    .map_or_else(|| "—".to_string(), |t| format!("{t:.0}%")),
            ))
            .child(div().flex_1())
            .child(ef_text(
                EfText::Caption,
                tf(
                    lang,
                    "拖拽节点调整 · 双击空白新增 · 右键/双击节点删除",
                    "Drag point · Double-click empty to add · Right/Double-click to remove",
                ),
                ef.ink_secondary,
                cx,
            ));

        // A GPU fan's own source IS the GPU: a "GPU assist" curve on top of it means nothing.
        let offer_gpu_assist =
            !has_curve2 && self.default_gpu_temp_id().is_some() && !ch.is_some_and(|c| is_gpu_fan(&c.id));
        let mode_row = h_flex()
            .w_full()
            // Wraps: at the default window width the row no longer fits beside the 380 px list.
            .flex_wrap()
            .gap(px(8.))
            .child(
                EfSegmented::new(
                    "fan-mode-seg",
                    vec![
                        tf(lang, "自动 Auto", "Auto").into(),
                        tf(lang, "手动 Manual", "Manual").into(),
                        tf(lang, "曲线 Curve", "Curve").into(),
                    ],
                    mode_ix,
                )
                .on_change(by_value(cx.listener(|this, ix: &usize, _, cx| {
                    let next = match *ix {
                        1 => "manual",
                        2 => "curve",
                        _ => "auto",
                    };
                    this.mutate_selected_config(true, |c| c.mode = next.into(), cx);
                })))
                // Picking the mode that is already set sends the channel's config again: the
                // way to take a fan back after the board or another tool reclaimed it.
                .on_reselect(by_value(cx.listener(|this, _: &usize, _, cx| {
                    this.mutate_selected_config(true, |_| {}, cx);
                }))),
            )
            .when(has_curve2, |row| {
                row.child(
                    EfSegmented::new(
                        "fan-curve-src-seg",
                        vec![
                            tf(lang, "CPU 主源", "CPU Primary").into(),
                            tf(lang, "GPU 辅助", "GPU Assist").into(),
                        ],
                        if self.editing_secondary { 1 } else { 0 },
                    )
                    .on_change(by_value(cx.listener(|this, ix: &usize, _, cx| {
                        this.editing_secondary = *ix == 1;
                        cx.notify();
                    }))),
                )
            })
            .when(offer_gpu_assist, |row| {
                row.child(
                    EfButton::new(
                        "fan-enable-curve2",
                        tf(lang, "+ GPU 辅助曲线", "+ GPU Assist"),
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        let gpu_src = this.default_gpu_temp_id();
                        this.mutate_selected_config(
                            true,
                            |c| {
                                c.temp_source_id2 = gpu_src;
                                c.curve2 = Some(vec![
                                    CurvePoint { temp_c: 40.0, duty: 25.0 },
                                    CurvePoint { temp_c: 65.0, duty: 55.0 },
                                    CurvePoint { temp_c: 80.0, duty: 90.0 },
                                ]);
                            },
                            cx,
                        );
                        this.editing_secondary = true;
                        cx.notify();
                    })),
                )
            })
            .child(div().flex_1())
            .when(rename_w > 0.0, |row| {
                // G3: expand plus content enter.
                row.child(
                    div().w(px(rename_w)).overflow_hidden().child(motion::enter(
                        div().child(
                            EfInput::new("fan-ch-rename-input", &self.rename_input)
                                .placeholder(tf(lang, "风扇自定义名称", "Custom fan label"))
                                .width(180.0),
                        ),
                        "fan-rename-in",
                        (0.0, 8.0),
                        0,
                        cx,
                    )),
                )
            })
            .child(
                EfButton::new(
                    "fan-ch-rename",
                    if self.editing_label {
                        tf(lang, "保存名称", "Save")
                    } else {
                        tf(lang, "重命名", "Rename")
                    },
                    ButtonKind::Text,
                )
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    if this.editing_label {
                        this.commit_label_rename(cx);
                    } else {
                        let cur = this
                            .selected_channel()
                            .map(|c| {
                                this.profiles
                                    .labels
                                    .get(&c.id)
                                    .cloned()
                                    .unwrap_or_else(|| c.name.clone())
                            })
                            .unwrap_or_default();
                        this.rename_input.update(cx, |i, cx| {
                            i.set_value(cur, window, cx);
                        });
                        this.editing_label = true;
                        cx.notify();
                    }
                })),
            );

        // Interactive FanCurveEditor Canvas (real drag, double-click add/remove, right-click remove!)
        let canvas_box = div()
            .id("fan-curve-canvas-box")
            .relative()
            .flex_1()
            .min_h(px(220.))
            .w_full()
            .bg(ef.band)
            .cursor(if dragging.is_some() {
                CursorStyle::ClosedHand
            } else if hovered.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::Crosshair
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.on_curve_mouse_down(ev, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.on_curve_mouse_down(ev, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                this.on_curve_mouse_move(ev, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                    this.on_curve_mouse_up(ev, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| {
                    this.on_curve_mouse_up(ev, cx);
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                        bounds
                    },
                    move |bounds, _, window, _| {
                        paint_fan_curve_editor(
                            window,
                            bounds,
                            ef,
                            &CurvePaintParams {
                                paths: &curve_paths,
                                pts: &pts_paint,
                                min_duty,
                                live_temp,
                                live_duty,
                                node_t: &node_t,
                                is_secondary: is_sec,
                            },
                        );
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when_some(hovered.and_then(|i| pts.get(i)), |box_el, pt| {
                box_el.child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .right(px(12.))
                        .child(EfTooltip::new(format!("{:.0}°C → {:.0}%", pt.temp_c, pt.duty))),
                )
            })
            .child(
                h_flex()
                    .absolute()
                    .bottom(px(5.))
                    .left(px(CURVE_PAD_L))
                    .right(px(CURVE_PAD_R))
                    .justify_between()
                    .children(
                        ["20°C", "40°C", "60°C", "80°C", "100°C"]
                            .map(|t| ef_text(EfText::Label, t, ef.on_dark_secondary, cx)),
                    ),
            )
            .child(
                v_flex()
                    .absolute()
                    .top(px(CURVE_PAD_T - 4.0))
                    .bottom(px(CURVE_PAD_B - 4.0))
                    .left(px(6.))
                    .justify_between()
                    .children(
                        ["100%", "75%", "50%", "25%", "0%"]
                            .map(|t| ef_text(EfText::Label, t, ef.on_dark_secondary, cx)),
                    ),
            );

        let source_row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .child(ef_text(EfText::LabelCjk, tf(lang, "温度源:", "TEMP SRC:"), ef.ink_secondary, cx))
            .children(self.fan_state.temps.iter().map(|src| {
                let sid = src.id.clone();
                let secondary = self.editing_secondary;
                let lbl = match src.c {
                    Some(c) => format!("{} {:.0}°C", short_sensor_name(&src.name), c),
                    None => short_sensor_name(&src.name),
                };
                EfChip::new(
                    ElementId::Name(format!("fan-src-{}", src.id).into()),
                    lbl,
                    ChipKind::Filter,
                )
                .selected(active_src_id == Some(src.id.as_str()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.mutate_selected_config(
                        true,
                        |c| {
                            if secondary {
                                c.temp_source_id2 = Some(sid.clone());
                            } else {
                                c.temp_source_id = Some(sid.clone());
                            }
                        },
                        cx,
                    );
                }))
            }));

        let response_row = h_flex()
            .w_full()
            .gap(px(8.))
            .child(equal_col(knob_block(
                ef,
                EfPlate::new("fan-min-duty-knob", tf(lang, "最低转速下限", "MIN DUTY FLOOR"))
                    .cluster(EfReadout::new(format!("{:.0}%", cfg.min_duty)).on_plate(true)),
                Self::config_slider(
                    "fan-min-duty-slider",
                    cfg.min_duty,
                    (0.0, 60.0, 1.0),
                    0.0,
                    |c: &mut FanConfig, v: f32| c.min_duty = v,
                    cx,
                ),
            )))
            .child(equal_col(knob_block(
                ef,
                EfPlate::new("fan-spin-up-knob", tf(lang, "加速响应", "SPIN-UP RATE"))
                    .cluster(EfReadout::new(format!("{:.0}%", cfg.spin_up_pct)).on_plate(true)),
                Self::config_slider(
                    "fan-spin-up-slider",
                    cfg.spin_up_pct,
                    (0.0, 100.0, 5.0),
                    0.0,
                    |c: &mut FanConfig, v: f32| c.spin_up_pct = v,
                    cx,
                ),
            )))
            .child(equal_col(knob_block(
                ef,
                EfPlate::new("fan-spin-down-knob", tf(lang, "减速响应", "SPIN-DOWN RATE"))
                    .cluster(EfReadout::new(format!("{:.0}%", cfg.spin_down_pct)).on_plate(true)),
                Self::config_slider(
                    "fan-spin-down-slider",
                    cfg.spin_down_pct,
                    (0.0, 100.0, 5.0),
                    0.0,
                    |c: &mut FanConfig, v: f32| c.spin_down_pct = v,
                    cx,
                ),
            )));

        EfPanel::new().title(ch_title).code(op_readout).child(
            v_flex()
                .gap(px(10.))
                .child(hero)
                .child(mode_row)
                .when(manual_h > 0.0, |col| {
                    // G3: expand plus content enter.
                    col.child(drawer(
                        manual_h,
                        motion::enter(
                            knob_block(
                                ef,
                                EfPlate::new("fan-manual-knob", tf(lang, "固定占空比", "FIXED DUTY"))
                                    .cluster(
                                        EfReadout::new(format!("{:.0}%", cfg.manual_pct))
                                            .on_plate(true),
                                    ),
                                Self::config_slider(
                                    "fan-manual-slider",
                                    cfg.manual_pct,
                                    (20.0, 100.0, 1.0),
                                    MIN_SAFE_FAN_DUTY,
                                    |c: &mut FanConfig, v: f32| c.manual_pct = v,
                                    cx,
                                ),
                            ),
                            "fan-manual-in",
                            (0.0, 8.0),
                            0,
                            cx,
                        ),
                    ))
                })
                .child(canvas_box)
                .child(source_row)
                .child(response_row)
                .when_some(self.feedback.clone(), |col, (msg, ok)| {
                    col.child(
                        EfHazardBanner::new(
                            ElementId::Name(format!("fan-feedback-{}", self.feedback_seq).into()),
                            msg,
                        )
                        .tone(if ok { EfTone::Ok } else { EfTone::Danger }),
                    )
                }),
        )
    }

    /// 3-Step Closed-Loop AutoTune Wizard dialog.
    fn render_wizard(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> EfDialog {
        let step_tag = match self.wizard_step {
            WizardStep::Params => "STEP 01 / 03 · PARAMS",
            WizardStep::Running => "STEP 02 / 03 · RUNNING",
            WizardStep::Result => "STEP 03 / 03 · RESULT",
        };
        let step_key = self.wizard_step as u64;
        let body = match self.wizard_step {
            WizardStep::Params => self.render_wizard_params(lang, cx),
            WizardStep::Running => self.render_wizard_running(lang, cx),
            WizardStep::Result => self.render_wizard_result(lang, cx),
        };
        let body = Cell::new(Some(body.into_any_element()));
        let body = motion::swap(
            "fan-wizard-step",
            step_key,
            SwapDir::Forward,
            move |key, _, _| if key == step_key { body.take() } else { None },
            window,
            cx,
        );
        let close = || {
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.close_wizard(cx);
            })
        };
        let dialog = EfDialog::new(
            "fan-wizard",
            tf(lang, "闭环热力学风扇智能调优向导", "CLOSED-LOOP FAN AUTOTUNE WIZARD"),
        )
        .code(step_tag)
        .width(740.0)
        .body(body);

        match self.wizard_step {
            WizardStep::Params => dialog
                .footer(
                    EfButton::new("wiz-close-1", tf(lang, "取消", "Cancel"), ButtonKind::Light)
                        .on_click(close()),
                )
                .footer(
                    EfButton::new(
                        "wiz-start-btn",
                        tf(lang, "启动闭环热力调优", "START AUTOTUNE"),
                        ButtonKind::Primary,
                    )
                    .icon(EndfieldIcon::Play)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if !this.wizard_open {
                            return;
                        }
                        this.start_autotune(cx);
                    })),
                ),
            WizardStep::Running => dialog.footer(
                EfButton::new(
                    "wiz-abort-btn",
                    if self.aborting {
                        tf(lang, "正在中止...", "Aborting...")
                    } else {
                        tf(lang, "中止并恢复原风控", "Abort & Restore")
                    },
                    ButtonKind::Danger,
                )
                .busy(self.aborting)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !this.wizard_open {
                        return;
                    }
                    this.aborting = true;
                    fan_autotune::fan_autotune_abort();
                    this.set_feedback(
                        tf(
                            lang,
                            "已发送中止信号，等待安全心跳退出...",
                            "Abort requested...",
                        ),
                        false,
                    );
                    cx.notify();
                })),
            ),
            // Result is only ever entered with `tune_result` set.
            WizardStep::Result => dialog
                .footer(
                    EfButton::new("wiz-res-close", tf(lang, "关闭", "Close"), ButtonKind::Light)
                        .on_click(close()),
                )
                .footer(
                    EfButton::new(
                        "wiz-res-relax",
                        tf(lang, "放宽到 100% 重算", "Relax to 100% & Resynth"),
                        ButtonKind::Secondary,
                    )
                    .busy(self.resynthing)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if !this.wizard_open {
                            return;
                        }
                        if let Some(res) = this.tune_result.clone() {
                            this.resynth_from_result(res, true, None, cx);
                        }
                    })),
                )
                .footer(
                    EfButton::new(
                        "wiz-res-apply",
                        tf(lang, "应用调优结果", "APPLY RESULT"),
                        ButtonKind::Primary,
                    )
                    .icon(EndfieldIcon::Check)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if !this.wizard_open {
                            return;
                        }
                        if let Some(res) = this.tune_result.clone() {
                            this.apply_autotune_result(res, cx);
                        }
                    })),
                ),
        }
    }

    fn render_wizard_params(&self, lang: Lang, cx: &Context<Self>) -> Div {
        let ef = Ef::of(cx);
        let p = &self.tune_params;
        let controllable = self
            .fan_state
            .channels
            .iter()
            .filter(|c| c.controllable && !c.id.starts_with("/gpu"));

        let knob = |id: &'static str, label: &'static str, value: String, slider: EfSlider| {
            equal_col(knob_block(
                ef,
                EfPlate::new(id, label).cluster(EfReadout::new(value).on_plate(true)),
                slider,
            ))
        };

        v_flex()
            .gap(px(12.))
            .when_some(self.tune_abort.clone(), |col, ab| {
                col.child(
                    EfHazardBanner::new(
                        "fan-wiz-abort",
                        format!(
                            "{} [{}]",
                            tf(lang, "上次调优已中止", "Previous AutoTune Aborted"),
                            ab.phase
                        ),
                    )
                    .desc(if lang.is_zh() { ab.reason_zh } else { ab.reason_en })
                    .tone(EfTone::Notice),
                )
            })
            // 4 Thermal & Acoustic Constraint knob blocks in a 2×2 grid
            .child(
                v_flex()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(knob(
                                "wiz-cpu-target",
                                tf(lang, "CPU 目标温度", "CPU TARGET TEMP"),
                                format!("{:.0}°C", p.target_temp_c),
                                Self::tune_slider(
                                    "wiz-cpu-target-slider",
                                    p.target_temp_c,
                                    (60.0, 88.0, 1.0),
                                    |p: &mut AutoTuneParams, v: f32| p.target_temp_c = v,
                                    cx,
                                ),
                            ))
                            .child(knob(
                                "wiz-gpu-target",
                                tf(lang, "GPU 目标温度", "GPU TARGET TEMP"),
                                format!("{:.0}°C", p.target_gpu_temp_c),
                                Self::tune_slider(
                                    "wiz-gpu-target-slider",
                                    p.target_gpu_temp_c,
                                    (60.0, 87.0, 1.0),
                                    |p: &mut AutoTuneParams, v: f32| p.target_gpu_temp_c = v,
                                    cx,
                                ),
                            )),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(knob(
                                "wiz-quiet-floor",
                                tf(lang, "静音风量下限", "QUIET FLOOR"),
                                format!("{:.0}%", p.quiet_floor_pct),
                                Self::tune_slider(
                                    "wiz-quiet-floor-slider",
                                    p.quiet_floor_pct,
                                    (0.0, 60.0, 5.0),
                                    |p: &mut AutoTuneParams, v: f32| {
                                        p.quiet_floor_pct = v;
                                        if p.noise_ceil_pct < v + 15.0 {
                                            p.noise_ceil_pct = (v + 15.0).min(100.0);
                                        }
                                    },
                                    cx,
                                ),
                            ))
                            .child(knob(
                                "wiz-noise-ceil",
                                tf(lang, "噪音风量上限", "NOISE CEILING"),
                                format!("{:.0}%", p.noise_ceil_pct),
                                Self::tune_slider(
                                    "wiz-noise-ceil-slider",
                                    p.noise_ceil_pct,
                                    (40.0, 100.0, 5.0),
                                    |p: &mut AutoTuneParams, v: f32| p.noise_ceil_pct = v,
                                    cx,
                                ),
                            )),
                    ),
            )
            // Per-fan group assignment (CPU组 / 机箱组 / 不参与)
            .child(EfSectionTitle::new(tf(
                lang,
                "通道热力分组分配（至少需选 1 个 CPU 组风扇）",
                "FAN GROUP ASSIGNMENT (AT LEAST 1 CPU FAN REQUIRED)",
            )))
            .child(
                div()
                    .id("fan-wizard-groups-scroll")
                    .max_h(px(210.))
                    .overflow_y_scrollbar()
                    .child(v_flex().gap(px(6.)).children(controllable.map(|ch| {
                        let grp_ix = match self.tune_params.groups.get(&ch.id).copied() {
                            Some(TuneGroup::Cpu) => 0,
                            Some(TuneGroup::Case) => 1,
                            None => 2,
                        };
                        let name = self
                            .profiles
                            .labels
                            .get(&ch.id)
                            .cloned()
                            .unwrap_or_else(|| ch.name.clone());
                        let rpm_s = ch
                            .rpm
                            .map(|r| format!("{r:.0} RPM"))
                            .unwrap_or_else(|| "—".into());
                        let ch_id_grp = ch.id.clone();
                        EfPlate::new(ElementId::Name(format!("wiz-grp-row-{}", ch.id).into()), name)
                            .size(PlateSize::Compact)
                            .sub(rpm_s)
                            .cluster(
                                EfSegmented::new(
                                    ElementId::Name(format!("wiz-grp-{}", ch.id).into()),
                                    vec![
                                        tf(lang, "CPU组", "CPU").into(),
                                        tf(lang, "机箱组", "Case").into(),
                                        tf(lang, "不参与", "Skip").into(),
                                    ],
                                    grp_ix,
                                )
                                .on_change(by_value(cx.listener(
                                    move |this, ix: &usize, _, cx| {
                                        let id = ch_id_grp.clone();
                                        match *ix {
                                            0 => {
                                                this.tune_params.groups.insert(id, TuneGroup::Cpu);
                                            }
                                            1 => {
                                                this.tune_params.groups.insert(id, TuneGroup::Case);
                                            }
                                            _ => {
                                                this.tune_params.groups.remove(&id);
                                            }
                                        }
                                        cx.notify();
                                    },
                                ))),
                            )
                    }))),
            )
            // Per-run "Allow background load" toggle (parity)
            .child(
                EfPlate::new(
                    "wiz-allow-busy",
                    tf(lang, "允许后台负载时继续调优", "Allow Background Load During AutoTune"),
                )
                .sub(tf(
                    lang,
                    "若后台仍有浏览器或下载进程占用 CPU，可开启此项跳过空闲预检",
                    "Skip strict idle precheck if background apps are active",
                ))
                .cluster(
                    EfToggle::new("wiz-allow-busy-toggle", self.tune_params.allow_background_load)
                        .on_change(by_value(cx.listener(|this, on: &bool, _, cx| {
                            let on = *on;
                            this.tune_params.allow_background_load = on;
                            this.rt.update_settings(|s| s.tune_allow_busy = on);
                            cx.notify();
                        }))),
                ),
            )
    }

    fn render_wizard_running(&self, lang: Lang, cx: &Context<Self>) -> Div {
        let ef = Ef::of(cx);
        let p = self.tune_progress.as_ref();
        let phase_label = p
            .map(|x| autotune_phase_label(&x.phase, lang))
            .unwrap_or_else(|| tf(lang, "初始化预检...", "Initializing..."));
        // G3: no known step count → the bounded sweep, never a made-up fraction.
        let progress = match p.filter(|x| x.step_total > 0) {
            Some(x) => EfProgress::new(
                "wiz-progress",
                (x.step as f32 / x.step_total as f32).clamp(0.0, 1.0),
                ProgressKind::Bar,
            ),
            None => EfProgress::new("wiz-progress", 0.0, ProgressKind::Indeterminate),
        };
        let eta_suffix = p
            .and_then(|x| x.eta_s)
            .map(|s| format!(" · ETA {}", fmt_eta_s(s)))
            .unwrap_or_default();
        let step_str: SharedString = p
            .map(|x| {
                if x.step_total > 0 {
                    format!("{} / {}{eta_suffix}", x.step, x.step_total).into()
                } else {
                    format!("{}{eta_suffix}", x.phase).into()
                }
            })
            .unwrap_or_else(|| "—".into());
        let note_str = p.and_then(|x| x.note.clone()).filter(|n| !n.trim().is_empty());
        let reading = |v: Option<f32>, decimals: usize| {
            v.map(|v| format!("{v:.decimals$}")).unwrap_or_else(|| "—".into())
        };

        v_flex()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .child(ef_text(EfText::Section, phase_label, ef.ink, cx))
                    .child(div().flex_1())
                    .child(EfReadout::new(step_str)),
            )
            .when_some(note_str, |col, note| {
                col.child(ef_text(EfText::Caption, note, ef.ink_secondary, cx))
            })
            .child(progress)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(32.))
                    .child(equal_col(
                        EfStat::new("CPU TEMP", reading(p.and_then(|x| x.cpu_temp), 1))
                            .unit("°C")
                            .glide("wiz-cpu-temp"),
                    ))
                    .child(equal_col(
                        EfStat::new("CPU PWR", reading(p.and_then(|x| x.cpu_power), 0))
                            .unit("W")
                            .glide("wiz-cpu-power"),
                    ))
                    .child(equal_col(
                        EfStat::new("GPU TEMP", reading(p.and_then(|x| x.gpu_temp), 1))
                            .unit("°C")
                            .glide("wiz-gpu-temp"),
                    ))
                    .child(equal_col(
                        EfStat::new("GPU PWR", reading(p.and_then(|x| x.gpu_power), 0))
                            .unit("W")
                            .glide("wiz-gpu-power"),
                    )),
            )
            .child(EfSectionTitle::new(tf(
                lang,
                "实时温度曲线 (CPU °C)",
                "LIVE THERMAL TRACE (CPU °C)",
            )))
            .child(
                div().w_full().h(px(110.)).bg(ef.band).child(
                    EfSparkline::new("wiz-trace", self.tune_trace.clone(), EfHue::Temp)
                        .range(25.0, 95.0)
                        .size(0.0, 110.0)
                        .fill_width()
                        .reference(self.tune_params.target_temp_c),
                ),
            )
    }

    fn render_wizard_result(&self, lang: Lang, cx: &Context<Self>) -> Div {
        let ef = Ef::of(cx);
        let Some(res) = self.tune_result.as_ref() else {
            return v_flex().child(ef_text(EfText::Body, "—", ef.ink, cx));
        };
        let coupling = res
            .gpu_cpu_coupling_c
            .map(|c| format!("+{c:.1}"))
            .unwrap_or_else(|| "—".into());

        v_flex()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(32.))
                    .child(equal_col(
                        EfStat::new(
                            tf(lang, "实测稳态温度", "VALIDATED TEMP"),
                            format!("{:.1}", res.validation.t_v),
                        )
                        .unit("°C")
                        .caption(format!("TARGET {:.0}°C", res.effective_target)),
                    ))
                    .child(equal_col(
                        EfStat::new(tf(lang, "设计满载功耗", "DESIGN POWER"), format!("{:.0}", res.p_design))
                            .unit("W"),
                    ))
                    .child(equal_col(
                        EfStat::new(tf(lang, "GPU→CPU 耦合", "GPU→CPU COUPLING"), coupling).unit("°C"),
                    ))
                    .child(equal_col(
                        EfStat::new("MODEL RMSE", format!("{:.2}", res.model.rmse)).unit("°C"),
                    )),
            )
            // Retarget target temp without re-running the thermal sweep
            .child(knob_block(
                ef,
                EfPlate::new("wiz-res-retarget-knob", tf(lang, "免重测调整目标温度", "RETARGET CPU TEMP"))
                    .cluster(EfReadout::new(format!("{:.0}°C", self.retarget_temp_c)).on_plate(true)),
                Self::retarget_slider("wiz-res-retarget-slider", self.retarget_temp_c, cx),
            ))
            .child(
                h_flex().w_full().justify_end().child(
                    EfButton::new("wiz-res-retarget", tf(lang, "按新目标重算", "Resynth"), ButtonKind::Secondary)
                        .size(ButtonSize::Small)
                        .busy(self.resynthing)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let target = this.retarget_temp_c;
                            if let Some(res) = this.tune_result.clone() {
                                this.resynth_from_result(res, false, Some(target), cx);
                            }
                        })),
                ),
            )
            // Keyed by kind: a resynth that yields a different warning enters it fresh.
            .children(res.warnings.iter().enumerate().map(|(i, w)| {
                EfHazardBanner::new(
                    ElementId::Name(format!("fan-wiz-warn-{i}-{}", w.kind).into()),
                    w.kind.clone(),
                )
                    .desc(if lang.is_zh() {
                        w.message_zh.clone()
                    } else {
                        w.message_en.clone()
                    })
                    .tone(EfTone::Notice)
            }))
    }
}

impl Render for HwFansView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_error_shown.set(self.fan_last_error.clone());
        self.dirty_shown.set(
            (!self.fan_state.dirty_headers.is_empty())
                .then(|| self.fan_state.dirty_headers.join(", ")),
        );
        self.notice_shown.set(fan_notice(
            &self.fan_state,
            &self.profiles.configs,
            &self.profiles.labels,
        ));
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let notice_t = motion::leaving(
            "fan-notice-presence",
            self.notice_shown.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if notice_t.is_none() && !self.notice_shown.shown() {
            self.notice_shown.clear();
        }
        let notice = notice_t.zip(self.notice_shown.get().cloned());
        let last_error_t = motion::leaving(
            "fan-last-error-presence",
            self.last_error_shown.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if last_error_t.is_none() && !self.last_error_shown.shown() {
            self.last_error_shown.clear();
        }
        let last_error = last_error_t.zip(self.last_error_shown.get().cloned());
        let dirty_t = motion::leaving(
            "fan-dirty-headers-presence",
            self.dirty_shown.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if dirty_t.is_none() && !self.dirty_shown.shown() {
            self.dirty_shown.clear();
        }
        let dirty = dirty_t.zip(self.dirty_shown.get().cloned());
        let wizard_t = motion::leaving(
            "fan-wizard-presence",
            self.wizard_open,
            dur::LEAVE,
            window,
            cx,
        );
        let reset_t = motion::leaving(
            "fan-confirm-reset-presence",
            self.confirm_reset,
            dur::BAND_OUT,
            window,
            cx,
        );
        let calib_t = motion::leaving(
            "fan-confirm-calib-presence",
            self.confirm_calib,
            dur::BAND_OUT,
            window,
            cx,
        );
        let delete_t = motion::leaving(
            "fan-confirm-del-prof-presence",
            self.confirm_delete_profile.shown(),
            dur::BAND_OUT,
            window,
            cx,
        );
        if delete_t.is_none() && !self.confirm_delete_profile.shown() {
            self.confirm_delete_profile.clear();
        }
        let delete_confirm = delete_t.zip(self.confirm_delete_profile.get().cloned());
        let action_row = self.render_action_row(lang, cx);
        let calib_progress = self.render_calib_progress(lang, cx);
        let profiles_row = self.render_profiles_row(lang, window, cx);
        let tune_row = self.render_tune_row(lang, cx);
        let drawers = self.render_drawers(lang, window, cx);
        let channels = self.render_channels(lang, window, cx);

        let stage_key = self.selection_seq;
        let stage = div()
            .id("fan-curve-scroll")
            .size_full()
            .overflow_y_scrollbar()
            .child(self.render_curve_panel(lang, window, cx))
            .into_any_element();
        let stage = Cell::new(Some(stage));
        let curve_stage = motion::swap(
            "fan-ch-stage",
            stage_key,
            SwapDir::Up,
            move |key, _, _| if key == stage_key { stage.take() } else { None },
            window,
            cx,
        );
        let wizard = wizard_t.map(|t| self.render_wizard(lang, window, cx).presence(t));

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .size_full()
                    .gap(px(10.))
                    // Whether the saved modes are in force, and the button that puts them there.
                    .when_some(notice, |col, (t, notice)| {
                        col.child(self.render_notice(lang, &notice, cx).presence(t).collapse(true))
                    })
                    // Fan engine push error banner (parity: fan_last_error)
                    .when_some(last_error, |col, (t, err)| {
                        col.child(
                            EfHazardBanner::new(
                                "fan-last-error",
                                tf(lang, "主板风控下发异常", "FAN CONTROLLER WRITE ERROR"),
                            )
                            .desc(err)
                            .tone(EfTone::Danger)
                            .presence(t)
                            .collapse(true),
                        )
                    })
                    // Dirty headers failsafe warning (parity: fan.rs dirty_headers)
                    .when_some(dirty, |col, (t, joined)| {
                        col.child(
                            EfHazardBanner::new(
                                "fan-dirty-headers",
                                tf(lang, "部分风控通道处于安全回退状态", "FAN HEADERS IN FAILSAFE MODE"),
                            )
                            .desc(format!(
                                "{}: {joined}",
                                tf(
                                    lang,
                                    "传感器服务异常中断后以下通道已切换至安全曲线，建议重新探测传感器",
                                    "Headers reverted to failsafe curve after sensor service interruption; re-probe recommended",
                                )
                            ))
                            .tone(EfTone::Notice)
                            .presence(t)
                            .collapse(true),
                        )
                    })
                    .child(action_row)
                    .children(calib_progress)
                    .child(profiles_row)
                    .children(tune_row)
                    .children(drawers.into_iter().flatten())
                    .child(
                        h_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .items_stretch()
                            .gap(px(12.))
                            .child(channels)
                            .child(div().flex_1().min_w_0().h_full().child(curve_stage)),
                    ),
            )
            .children(wizard)
            .when_some(reset_t, |root, t| {
                root.child(EfScrim::new("fan-confirm-reset-scrim").presence(t).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.confirm_reset = false;
                        cx.notify();
                    },
                )))
                .child(
                    EfConfirmBar::new(
                        "fan-confirm-reset",
                        tf(
                            lang,
                            "确认将所有主板风控通道恢复为默认自动策略？",
                            "Reset all fan channels to stock auto defaults?",
                        ),
                    )
                    .presence(t)
                    .desc(tf(
                        lang,
                        "所有通道的自定义曲线与固定转速将恢复默认自动模式，已保存的方案不受影响。",
                        "Custom curves and manual speeds will be cleared back to auto; saved profiles remain intact.",
                    ))
                    .danger(true)
                    .cancel_label(tf(lang, "取消", "Cancel"))
                    .confirm_label(tf(lang, "确认重置", "Reset All"))
                    .on_cancel(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_reset = false;
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if !this.confirm_reset {
                            return;
                        }
                        this.confirm_reset = false;
                        this.reset_default_curve(cx);
                    })),
                )
            })
            .when_some(calib_t, |root, t| {
                root.child(EfScrim::new("fan-confirm-calib-scrim").presence(t).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.confirm_calib = false;
                        cx.notify();
                    },
                )))
                .child(
                    EfConfirmBar::new(
                        "fan-confirm-calib",
                        tf(
                            lang,
                            "确认启动 AI 风扇特性扫频校准？",
                            "Start AI PWM↔RPM Fan Calibration Sweep?",
                        ),
                    )
                    .presence(t)
                    .desc(tf(
                        lang,
                        "校准期间风扇将依次升速与降速以测量启停阈值与转速曲线，耗时约 25–40 秒。",
                        "Fans will sweep up and down across PWM duty steps for ~25–40s to measure start/stop thresholds.",
                    ))
                    .cancel_label(tf(lang, "取消", "Cancel"))
                    .confirm_label(tf(lang, "开始校准", "Start Sweep"))
                    .on_cancel(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_calib = false;
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if !this.confirm_calib {
                            return;
                        }
                        this.confirm_calib = false;
                        this.start_ai_calibration(cx);
                    })),
                )
            })
            .when_some(delete_confirm, |root, (t, (pid, pname))| {
                root.child(EfScrim::new("fan-confirm-del-prof-scrim").presence(t).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.confirm_delete_profile.set(None);
                        cx.notify();
                    },
                )))
                .child(
                    EfConfirmBar::new(
                        "fan-confirm-del-prof",
                        format!(
                            "{} 「{pname}」？",
                            tf(lang, "确认删除风控方案", "Delete fan profile")
                        ),
                    )
                    .presence(t)
                    .danger(true)
                    .cancel_label(tf(lang, "取消", "Cancel"))
                    .confirm_label(tf(lang, "确认删除", "Delete"))
                    .on_cancel(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.confirm_delete_profile.set(None);
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.confirm_delete_profile.shown() {
                            return;
                        }
                        this.confirm_delete_profile.set(None);
                        this.delete_profile(pid.clone(), cx);
                    })),
                )
            })
    }
}

// =============================================================================
// Layout helpers
// =============================================================================

/// Adapts a `cx.listener` taking `&T` to the by-value callbacks of ef controls.
fn by_value<T: 'static>(
    f: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    move |value, window, cx| f(&value, window, cx)
}

/// Knob block (`10-hardware.md`): the plate over a 34 px `surface_alt` strip holding the slider.
fn knob_block(ef: &Ef, plate: EfPlate, slider: EfSlider) -> Div {
    v_flex().child(plate).child(
        h_flex()
            .h(px(34.))
            .px(px(12.))
            .bg(ef.surface_alt)
            .child(slider.ticks(11)),
    )
}

/// One of several equal-width columns in a row.
fn equal_col(el: impl IntoElement) -> Div {
    div().flex_1().min_w_0().child(el)
}

/// Expand/collapse clip at the animated height `h`.
fn drawer(h: f32, content: AnyElement) -> AnyElement {
    div()
        .w_full()
        .max_h(px(h))
        .overflow_hidden()
        .child(content)
        .into_any_element()
}

// =============================================================================
// Interactive FanCurveEditor Canvas Painter
// =============================================================================

/// Curve area and stroke paths, rebuilt only when the points, the curve kind or the canvas
/// bounds change (MASTER §7: no geometry rebuild on frames painted for other animations).
#[derive(Default)]
struct CurvePaths {
    pts: Vec<CurvePoint>,
    is_secondary: bool,
    bounds: Bounds<Pixels>,
    area: Option<Path<Pixels>>,
    stroke: Option<Path<Pixels>>,
}

struct CurvePaintParams<'a> {
    paths: &'a RefCell<CurvePaths>,
    pts: &'a [CurvePoint],
    min_duty: f32,
    live_temp: Option<f32>,
    live_duty: Option<f32>,
    /// Per-node highlight amount (0 = plate, 1 = yellow), hovered or dragged.
    node_t: &'a [f32],
    is_secondary: bool,
}

fn paint_fan_curve_editor(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ef: &Ef,
    params: &CurvePaintParams<'_>,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 80.0 || h < 60.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let px0 = ox + CURVE_PAD_L;
    let py0 = oy + CURVE_PAD_T;
    let pw = (w - CURVE_PAD_L - CURVE_PAD_R).max(1.0);
    let ph = (h - CURVE_PAD_T - CURVE_PAD_B).max(1.0);

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // 1. Plot grid (20..100°C × 0..100%)
        for tick in 0..=4 {
            let frac = tick as f32 / 4.0;
            let y = py0 + ph * (1.0 - frac);
            window.paint_quad(fill(
                Bounds::new(point(px(px0), px(y)), size(px(pw), px(1.0))),
                ef.chart_grid,
            ));
            let x = px0 + pw * frac;
            window.paint_quad(fill(
                Bounds::new(point(px(x), px(py0)), size(px(1.0), px(ph))),
                ef.chart_grid,
            ));
        }

        // 2. Minimum-duty zone: notice fill under notice hatch
        let floor_clamped = params.min_duty.clamp(0.0, 100.0);
        if floor_clamped > 0.5 {
            let floor_h = (floor_clamped / 100.0) * ph;
            let floor_bounds = Bounds::new(
                point(px(px0), px(py0 + ph - floor_h)),
                size(px(pw), px(floor_h)),
            );
            window.paint_quad(fill(floor_bounds, ef.notice.alpha(0.102)));
            shape::paint_hatch(window, floor_bounds, ef.notice.alpha(0.392));
        }

        // 3. Curve area (primary only) + 2 px polyline with flat tails to 20°C and 100°C
        let mut paths = params.paths.borrow_mut();
        if paths.pts != params.pts || paths.is_secondary != params.is_secondary || paths.bounds != bounds
        {
            let line = curve_polyline(params.pts, px0, py0, pw, ph);
            let mut area = None;
            let mut stroke = None;
            if let (Some(&(first_x, first_y)), Some(&(last_x, _))) = (line.first(), line.last()) {
                if !params.is_secondary {
                    let bottom_y = py0 + ph;
                    let mut builder = PathBuilder::fill();
                    builder.move_to(point(px(first_x), px(bottom_y)));
                    for &(x, y) in &line {
                        builder.line_to(point(px(x), px(y)));
                    }
                    builder.line_to(point(px(last_x), px(bottom_y)));
                    builder.close();
                    area = builder.build().ok();
                }
                let mut builder = PathBuilder::stroke(px(2.0));
                builder.move_to(point(px(first_x), px(first_y)));
                for &(x, y) in &line[1..] {
                    builder.line_to(point(px(x), px(y)));
                }
                stroke = builder.build().ok();
            }
            *paths = CurvePaths {
                pts: params.pts.to_vec(),
                is_secondary: params.is_secondary,
                bounds,
                area,
                stroke,
            };
        }
        if let Some(path) = paths.area.clone() {
            window.paint_path(path, ef.yellow_bar.alpha(0.196));
        }
        if let Some(path) = paths.stroke.clone() {
            window.paint_path(path, if params.is_secondary { ef.data } else { ef.yellow_line });
        }

        // 4. Live operating point
        if let (Some(t), Some(d)) = (params.live_temp, params.live_duty) {
            let (x, y) = curve_pt_to_screen(&CurvePoint { temp_c: t, duty: d }, px0, py0, pw, ph);
            shape::paint_crosshair(window, point(px(x), px(y)), 11.0, ef.ok);
        }

        // 5. Draggable control nodes: 8 px squares with a 1 px band ring
        for (i, pt) in params.pts.iter().enumerate() {
            let (sx, sy) = curve_pt_to_screen(pt, px0, py0, pw, ph);
            let t = params.node_t.get(i).copied().unwrap_or(0.0);
            window.paint_quad(quad(
                Bounds::new(point(px(sx - 4.0), px(sy - 4.0)), size(px(8.0), px(8.0))),
                Corners::default(),
                motion::mix(ef.plate, ef.yellow, t),
                Edges::all(px(1.0)),
                ef.band,
                BorderStyle::Solid,
            ));
        }
    });
}

fn curve_pt_to_screen(pt: &CurvePoint, px0: f32, py0: f32, pw: f32, ph: f32) -> (f32, f32) {
    let t = ((pt.temp_c - CURVE_T_MIN) / (CURVE_T_MAX - CURVE_T_MIN)).clamp(0.0, 1.0);
    let d = (pt.duty / 100.0).clamp(0.0, 1.0);
    (px0 + t * pw, py0 + (1.0 - d) * ph)
}

/// Screen polyline of a curve with flat tails extended to the plot's left and right edges,
/// matching engine clamping; empty for fewer than 2 points.
fn curve_polyline(pts: &[CurvePoint], px0: f32, py0: f32, pw: f32, ph: f32) -> Vec<(f32, f32)> {
    if pts.len() < 2 {
        return Vec::new();
    }
    let first_y = curve_pt_to_screen(&pts[0], px0, py0, pw, ph).1;
    let last_y = curve_pt_to_screen(&pts[pts.len() - 1], px0, py0, pw, ph).1;
    let mut out = Vec::with_capacity(pts.len() + 2);
    out.push((px0, first_y));
    out.extend(pts.iter().map(|pt| curve_pt_to_screen(pt, px0, py0, pw, ph)));
    out.push((px0 + pw, last_y));
    out
}

fn eval_curve(curve: &[CurvePoint], temp: f32) -> f32 {
    if curve.is_empty() {
        return 0.0;
    }
    if temp <= curve[0].temp_c {
        return curve[0].duty;
    }
    let last = curve[curve.len() - 1].clone();
    if temp >= last.temp_c {
        return last.duty;
    }
    for w in curve.windows(2) {
        if temp >= w[0].temp_c && temp <= w[1].temp_c {
            let span = w[1].temp_c - w[0].temp_c;
            if span <= f32::EPSILON {
                return w[1].duty;
            }
            let frac = (temp - w[0].temp_c) / span;
            return w[0].duty + frac * (w[1].duty - w[0].duty);
        }
    }
    last.duty
}

fn short_sensor_name(name: &str) -> String {
    let trimmed = name
        .replace("Temperature", "")
        .replace("Core (Tctl/Tdie)", "CPU Tctl")
        .trim()
        .to_string();
    if trimmed.chars().count() > 14 {
        // Cut names say so: "CCDs Average (" read as a different sensor.
        trimmed.chars().take(13).chain(['…']).collect()
    } else {
        trimmed
    }
}

fn fmt_eta_s(secs: u32) -> String {
    if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn fmt_finished_at(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let secs = (ms / 1000) as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|dt| {
            let local: chrono::DateTime<chrono::Local> = dt.into();
            format!(" · {}", local.format("%m-%d %H:%M"))
        })
        .unwrap_or_default()
}

/// `trace` plus `t` as a new shared buffer, keeping the newest `AUTOTUNE_HIST_CAP` samples.
fn push_capped(trace: &[f32], t: f32) -> Arc<[f32]> {
    let skip = (trace.len() + 1).saturating_sub(AUTOTUNE_HIST_CAP);
    trace[skip..].iter().copied().chain(std::iter::once(t)).collect()
}

fn update_fan_hysteresis_opt(
    cell: &Cell<Option<f32>>,
    raw: Option<f32>,
    deadband: f32,
) -> Option<f32> {
    let next = match (cell.get(), raw) {
        (Some(prev), Some(val)) if (val - prev).abs() < deadband => Some(prev),
        (_, Some(val)) => Some(val.round()),
        (_, None) => None,
    };
    cell.set(next);
    next
}

fn fan_state_changed(old: &FanState, new: &FanState) -> bool {
    if old.supported != new.supported
        || old.available != new.available
        || old.helper_running != new.helper_running
        || old.gpu_error != new.gpu_error
        || old.dirty_headers != new.dirty_headers
        || old.channels.len() != new.channels.len()
        || old.temps.len() != new.temps.len()
    {
        return true;
    }
    for (a, b) in old.channels.iter().zip(new.channels.iter()) {
        if a.id != b.id
            || a.name != b.name
            || a.controllable != b.controllable
            || a.applied != b.applied
            || a.target != b.target
            || a.stuck != b.stuck
            || a.held != b.held
            || a.page_held != b.page_held
            || a.pct.map(|v| v.round() as i32) != b.pct.map(|v| v.round() as i32)
            || a.rpm.map(|v| (v / 25.0).round() as i32) != b.rpm.map(|v| (v / 25.0).round() as i32)
        {
            return true;
        }
    }
    for (a, b) in old.temps.iter().zip(new.temps.iter()) {
        if a.id != b.id
            || a.name != b.name
            || a.c.map(|v| (v * 2.0).round() as i32) != b.c.map(|v| (v * 2.0).round() as i32)
        {
            return true;
        }
    }
    false
}

fn autotune_phase_label(phase: &str, lang: Lang) -> &'static str {
    match phase {
        "precheck" => tf(lang, "阶段 0/6 · 系统空闲与传感器预检", "PHASE 0 · PRECHECK"),
        "fanCalib" => tf(lang, "阶段 1/6 · 风扇 PWM↔RPM 特性扫频", "PHASE 1 · FAN CALIBRATION"),
        "baseline" => tf(lang, "阶段 2/6 · 空载热力基线稳态测量", "PHASE 2 · IDLE BASELINE"),
        "gridSweep" => tf(lang, "阶段 3/6 · CPU 满载多点风量网格扫描", "PHASE 3 · CPU GRID SWEEP"),
        "gpuSweep" => tf(lang, "阶段 3b/6 · GPU 耦合风道辅助扫描", "PHASE 3B · GPU ASSIST SWEEP"),
        "fit" => tf(lang, "阶段 4/6 · 非线性热阻模型拟合", "PHASE 4 · MODEL FIT"),
        "synthesize" => tf(lang, "阶段 5/6 · 最安静等温曲线合成", "PHASE 5 · CURVE SYNTHESIS"),
        "validate" => tf(lang, "阶段 6/6 · 闭环满载验证与收敛", "PHASE 6 · CLOSED-LOOP VALIDATION"),
        "combinedValidate" => tf(lang, "阶段 6b/6 · CPU+GPU 双烤联合验证", "PHASE 6B · COMBINED VALIDATION"),
        "done" => tf(lang, "调优完成", "COMPLETE"),
        _ => tf(lang, "调优运行中...", "RUNNING..."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(temp_c: f32, duty: f32) -> CurvePoint {
        CurvePoint { temp_c, duty }
    }

    #[test]
    fn curve_polyline_extends_flat_tails_to_plot_edges() {
        let line = curve_polyline(&[pt(40.0, 25.0), pt(80.0, 75.0)], 0.0, 0.0, 80.0, 100.0);
        assert_eq!(line, vec![(0.0, 75.0), (20.0, 75.0), (60.0, 25.0), (80.0, 25.0)]);
    }

    #[test]
    fn curve_polyline_is_empty_below_two_points() {
        assert!(curve_polyline(&[], 0.0, 0.0, 80.0, 100.0).is_empty());
        assert!(curve_polyline(&[pt(40.0, 25.0)], 0.0, 0.0, 80.0, 100.0).is_empty());
    }

    #[test]
    fn push_capped_keeps_the_newest_samples() {
        let mut trace: Arc<[f32]> = Arc::from([]);
        for i in 0..AUTOTUNE_HIST_CAP + 20 {
            trace = push_capped(&trace, i as f32);
        }
        assert_eq!(trace.len(), AUTOTUNE_HIST_CAP);
        assert_eq!(trace.first().copied(), Some(20.0));
        assert_eq!(trace.last().copied(), Some((AUTOTUNE_HIST_CAP + 19) as f32));
    }

    fn channel(id: &str, applied: Option<&str>) -> FanChannel {
        FanChannel {
            id: id.into(),
            name: id.into(),
            controllable: true,
            applied: applied.map(str::to_string),
            ..Default::default()
        }
    }

    fn saved(mode: &str) -> FanConfig {
        FanConfig {
            mode: mode.into(),
            ..Default::default()
        }
    }

    // The field failure: every header saved as "manual 100 %", nothing sent since launch, and
    // the page showing "手动" as if it were in force.
    #[test]
    fn a_saved_mode_nothing_sent_is_reported_as_pending() {
        let configs = HashMap::from([
            ("a".to_string(), saved("manual")),
            ("b".to_string(), saved("curve")),
            ("c".to_string(), saved("auto")),
        ]);
        let mut state = FanState {
            available: true,
            supported: true,
            helper_running: true,
            channels: vec![channel("a", None), channel("b", None), channel("c", None)],
            ..Default::default()
        };
        let labels = HashMap::new();
        assert_eq!(fan_notice(&state, &configs, &labels), Some(FanNotice::Pending(2)));

        // Sent: nothing left to say.
        state.channels = vec![
            channel("a", Some("manual")),
            channel("b", Some("curve")),
            channel("c", Some("auto")),
        ];
        assert_eq!(fan_notice(&state, &configs, &labels), None);

        // A header that does not take its duty outranks the rest, and is named by its label.
        state.channels[0].stuck = true;
        let labels = HashMap::from([("a".to_string(), "前进风".to_string())]);
        assert_eq!(
            fan_notice(&state, &configs, &labels),
            Some(FanNotice::Stuck("前进风".into()))
        );

        // No helper: nothing else can be known.
        state.helper_running = false;
        assert_eq!(fan_notice(&state, &configs, &labels), Some(FanNotice::HelperDown));
    }

    #[test]
    fn the_mode_chip_says_when_the_saved_mode_is_not_in_force() {
        let zh = Lang::Zh;
        let badge = |saved: &str, applied: Option<&str>| mode_badge(zh, saved, &channel("a", applied));
        assert_eq!(badge("manual", Some("manual")), ("手动", None));
        assert_eq!(badge("curve", Some("curve")), ("曲线", None));
        assert_eq!(badge("auto", None), ("自动", None));
        assert_eq!(badge("manual", None), ("未下发", Some(EfTone::Notice)));
        assert_eq!(badge("curve", None), ("未下发", Some(EfTone::Notice)));
        assert_eq!(badge("curve", Some("auto")), ("无读数", Some(EfTone::Notice)));
        assert_eq!(badge("curve", Some("failsafe")), ("回退", Some(EfTone::Notice)));
        // Saved "auto" (a profile without this channel was loaded) while the engine still
        // holds the old duty: the chip says what is in force until the hand-back lands.
        assert_eq!(badge("auto", Some("manual")), ("手动", None));
        assert_eq!(badge("manual", Some("curve")), ("曲线", None));
        let mut ch = channel("/gpu-nvidia/0/control/1", None);
        ch.page_held = true;
        assert_eq!(mode_badge(zh, "auto", &ch), ("GPU页", None));

        let mut ch = channel("a", Some("manual"));
        ch.stuck = true;
        assert_eq!(mode_badge(zh, "manual", &ch), ("未响应", Some(EfTone::Danger)));
        // A GPU fan something else pinned: saved "auto", yet it is not on the driver's curve.
        let mut ch = channel("/gpu-nvidia/0/control/1", None);
        ch.held = true;
        ch.pct = Some(99.0);
        assert_eq!(mode_badge(zh, "auto", &ch), ("被固定", Some(EfTone::Notice)));
        let state = FanState {
            available: true,
            supported: true,
            helper_running: true,
            channels: vec![ch],
            ..Default::default()
        };
        assert_eq!(
            fan_notice(&state, &HashMap::new(), &HashMap::new()),
            Some(FanNotice::GpuHeld(99))
        );
    }
}
