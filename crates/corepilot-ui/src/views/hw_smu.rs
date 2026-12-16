//! Unit 04 (`// HARDWARE BAY`), AMD SMU: per-core Curve Optimizer slab over the VRM / AM5 model,
//! PawnIO / RyzenSMU readiness, all-core and per-core CO plus PBO limit controls, and grouped deep
//! CPU sensor telemetry.
//!
//! - Sub-views swap through `motion::swap("smu-sub")`: key 0 locked gate, 1 CO view, 2 telemetry.
//!   The two confirm bars leave through `motion::leaving`; unlock keeps its priority.
//! - SMU reads and writes run on `CoreRuntime::spawn_bg`. The poll task reads SMU status only for
//!   the CO view and sensors only for the telemetry view, notifies only on a change, parks while
//!   the unit is inactive and idles while the window is occluded.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use corepilot_core::sensors::CpuSensor;
use corepilot_core::smu::{self, SmuApplyResult, SmuStatus};
use corepilot_core::topology::CpuTopology;
use corepilot_core::{CoreEvent, CoreRuntime, StoreSection, sampler, ui_visibility, win_util};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfCallout, EfCells, EfChip, EfConfirmBar,
    EfEmpty, EfHazardBanner, EfHue, EfInput, EfNumeral, EfPanel, EfPlate, EfReadout, EfScrim,
    EfSectionTitle, EfSlider, EfStat, EfText, EfTone, ef_text, shape,
};
use corepilot_theme::{EndfieldIcon, Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::InputState;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Div, Entity, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement as _, PathBuilder, Pixels, Point, Render, RenderImage, SharedString,
    StatefulInteractiveElement as _, Styled, Task, WeakEntity, Window, canvas, div, fill, point,
    px, size,
};

use crate::app_model::{CorePilotGlobal, NavTarget, ProtocolSection};
use crate::model_assets::{
    ModelAssetId, ModelCacheGlobal, compute_fitted_bounds, paint_fitted_model, project_uv, smu_meta,
};

/// Lowest Curve Optimizer margin the controls write.
const CO_MIN: i32 = -50;
/// Highest Curve Optimizer margin the controls write.
const CO_MAX: i32 = 30;
/// Margin magnitude that fills a CO bar or core cell.
const CO_FULL_SCALE: f32 = 50.0;
/// Space kept at the stage's right edge for the focus-core callout block.
const CALLOUT_BLOCK_W: f32 = 172.0;
/// Top of the callout block: under the two 20 px status chips (6 gap) plus 12.
const CALLOUT_TOP: f32 = 58.0;
/// Segments of the reticle ellipse around the selected / hovered core.
const RETICLE_SEGMENTS: usize = 24;
/// Deep telemetry groups: (sensor kind, zh title, en title / tag, unit).
const TELEMETRY_GROUPS: [(&str, &str, &str, &str); 6] = [
    ("Clock", "频率 CLOCK", "CLOCK", "MHz"),
    ("Temperature", "温度 TEMPERATURE", "TEMPERATURE", "°C"),
    ("Voltage", "电压 VOLTAGE", "VOLTAGE", "V"),
    ("Power", "功耗 POWER", "POWER", "W"),
    ("Current", "电流 CURRENT", "CURRENT", "A"),
    ("Load", "负载 LOAD", "LOAD", "%"),
];

#[derive(Clone, Debug)]
struct PhysCoreSlot {
    ccd_id: i32,
    core_in_ccd: i32,
    global_core: usize,
    co_margin: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SmuBusyOp {
    AllCore,
    SingleCore,
    Pbo,
    ForceStock,
}

/// One telemetry section: its kind's titles and unit, and the stats it shows.
struct TelemetryGroup {
    zh: &'static str,
    en: &'static str,
    unit: &'static str,
    stats: Vec<TelemetryStat>,
}

/// One deep sensor as shown: name, formatted value and its identity-keyed glide id.
struct TelemetryStat {
    name: SharedString,
    value: SharedString,
    glide: SharedString,
}

pub struct HwSmuView {
    rt: Arc<CoreRuntime>,
    /// The unit is shown in the bay; the poll task parks while false.
    active: bool,
    /// Wakes the parked poll task on activation.
    wake: async_channel::Sender<()>,
    sub_view: usize, // 0 = CO + PBO Bay, 1 = Deep SMU Telemetry
    /// Swap key last rendered (see `sub_key`) and the direction it was entered from.
    sub_key: u64,
    sub_dir: SwapDir,

    unlocked: bool,
    smu_status: SmuStatus,
    /// Sensor generation the telemetry groups were built from.
    sensors_gen: Option<u64>,
    sensor_count: usize,
    telemetry: Vec<TelemetryGroup>,

    // Per-core tracked live CO overrides (0 = stock / unknown BIOS baseline)
    cores: Vec<PhysCoreSlot>,
    /// Per-core cell labels, values and fills; values and fills follow `co_margin`.
    core_labels: Arc<[SharedString]>,
    core_values: Arc<[SharedString]>,
    core_fractions: Arc<[f32]>,
    selected_core_ix: usize,
    hovered_core_ix: Option<usize>,
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    all_core_co: i32,
    per_core_co: i32,

    // PBO limit inputs (W / A / 1-10x)
    ppt_input: Entity<InputState>,
    tdc_input: Entity<InputState>,
    edc_input: Entity<InputState>,
    scalar_input: Entity<InputState>,

    confirm_unlock: bool,
    confirm_force_stock: bool,
    busy: bool,
    busy_op: Option<SmuBusyOp>,
    feedback: Option<(SharedString, bool)>,
    feedback_seq: u64,

    /// Latest one-shot SMU status read; a newer one replaces (cancels) it.
    _status_refresh: Option<Task<()>>,
    _poll_task: Task<()>,
    _event_task: Task<()>,
}

impl HwSmuView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let topo = rt.app_state().topo.clone();
        let unlocked = rt.ui_prefs().amd_tuning_unlocked;

        let cores = build_physical_core_slots(&topo);
        let core_labels: Arc<[SharedString]> = cores
            .iter()
            .map(|c| SharedString::from(format!("C{:02}", c.global_core)))
            .collect();
        let (core_values, core_fractions) = core_cells(&cores);

        let ppt_input = cx.new(|cx| InputState::new(window, cx));
        let tdc_input = cx.new(|cx| InputState::new(window, cx));
        let edc_input = cx.new(|cx| InputState::new(window, cx));
        let scalar_input = cx.new(|cx| InputState::new(window, cx));

        // 1 s tick: SMU status every 3rd tick while the CO view shows it, the sensor generation
        // while the telemetry view shows it. Parks while inactive; idles while occluded.
        let (wake, wake_rx) = async_channel::bounded::<()>(1);
        let rt_poll = Arc::clone(&rt);
        let poll_task = cx.spawn(async move |this, cx| {
            let mut tick: u64 = 0;
            loop {
                let Ok((active, key)) = this.read_with(cx, |view, _| (view.active, view.key()))
                else {
                    break;
                };
                if !active {
                    // Parked until `set_active(true)`; the sender drops with the view.
                    if wake_rx.recv().await.is_err() {
                        break;
                    }
                    tick = 0;
                    continue;
                }
                if ui_visibility::ui_occluded() {
                    cx.background_executor()
                        .timer(Duration::from_secs(1))
                        .await;
                    continue;
                }

                let polled_smu = if key == 1 && tick.is_multiple_of(3) {
                    let handle = rt_poll.tokio_handle();
                    let (tx, rx) = async_channel::bounded::<SmuStatus>(1);
                    rt_poll.spawn_bg(async move {
                        let st = handle
                            .spawn_blocking(win_util::smu_status)
                            .await
                            .unwrap_or_default();
                        let _ = tx.send(st).await;
                    });
                    rx.recv().await.ok()
                } else {
                    None
                };

                let keep_going = this
                    .update(cx, |view, cx| {
                        let mut dirty = polled_smu.is_some_and(|st| view.set_smu_status(st));
                        if view.key() == 2 {
                            dirty |= view.pull_sensors();
                        }
                        if dirty {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
                tick = tick.wrapping_add(1);
                cx.background_executor()
                    .timer(Duration::from_secs(1))
                    .await;
            }
        });

        let mut rx = rt.subscribe_events();
        let event_task = cx.spawn(async move |this, cx| {
            loop {
                match rx.recv().await {
                    Ok(CoreEvent::StoreChanged(StoreSection::Ui)) => {
                        let ok = this
                            .update(cx, |view, cx| {
                                let next = view.rt.ui_prefs().amd_tuning_unlocked;
                                if view.unlocked != next {
                                    view.unlocked = next;
                                    if next {
                                        view.refresh_smu_status_once(cx);
                                    }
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
            active: true,
            wake,
            sub_view: 0,
            sub_key: sub_key(0, unlocked),
            sub_dir: SwapDir::Forward,
            unlocked,
            smu_status: SmuStatus::default(),
            sensors_gen: None,
            sensor_count: 0,
            telemetry: Vec::new(),
            cores,
            core_labels,
            core_values,
            core_fractions,
            selected_core_ix: 0,
            hovered_core_ix: None,
            stage_bounds: Rc::new(Cell::new(Bounds::default())),
            all_core_co: -15,
            per_core_co: -15,
            ppt_input,
            tdc_input,
            edc_input,
            scalar_input,
            confirm_unlock: false,
            confirm_force_stock: false,
            busy: false,
            busy_op: None,
            feedback: None,
            feedback_seq: 0,
            _status_refresh: None,
            _poll_task: poll_task,
            _event_task: event_task,
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            let _ = self.wake.try_send(());
            cx.notify();
        }
    }

    pub fn set_sub_view(&mut self, ix: usize, cx: &mut Context<Self>) {
        let next = ix.min(1);
        if self.sub_view != next {
            self.sub_view = next;
            // The poll task feeds only the shown sub-view: bring the entered one up to date.
            match self.key() {
                1 => self.refresh_smu_status_once(cx),
                2 => {
                    self.pull_sensors();
                }
                _ => {}
            }
            cx.notify();
        }
    }

    pub fn sub_view(&self) -> usize {
        self.sub_view
    }

    /// Swap key of the sub-view the state selects (see `sub_key`).
    fn key(&self) -> u64 {
        sub_key(self.sub_view, self.unlocked)
    }

    /// Stores a read SMU status; true when anything in it changed.
    fn set_smu_status(&mut self, st: SmuStatus) -> bool {
        if !smu_status_changed(&self.smu_status, &st) {
            return false;
        }
        self.smu_status = st;
        true
    }

    /// Rebuilds the telemetry groups when the sampler has a new sensor generation; true if it did.
    fn pull_sensors(&mut self) -> bool {
        let generation = sampler::sensors_generation();
        if self.sensors_gen == Some(generation) {
            return false;
        }
        self.sensors_gen = Some(generation);
        let sample = sampler::sensors_snapshot();
        self.sensor_count = sample.cpu_sensors.len();
        self.telemetry = telemetry_groups(&sample.cpu_sensors);
        true
    }

    /// Rebuilds the per-core cell values and fills after a `co_margin` change.
    fn refresh_core_cells(&mut self) {
        (self.core_values, self.core_fractions) = core_cells(&self.cores);
    }

    fn set_feedback(&mut self, msg: impl Into<SharedString>, ok: bool) {
        self.feedback = Some((msg.into(), ok));
        self.feedback_seq = self.feedback_seq.wrapping_add(1);
    }

    fn busy_with(&self, op: SmuBusyOp) -> bool {
        self.busy && self.busy_op == Some(op)
    }

    /// True while an SMU write other than `op` runs (the running one shows `busy` instead).
    fn blocked_by_other(&self, op: SmuBusyOp) -> bool {
        self.busy && self.busy_op != Some(op)
    }

    /// Selects core `ix` and loads its tracked margin into the per-core knob.
    fn select_core(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(slot) = self.cores.get(ix) {
            self.selected_core_ix = ix;
            self.per_core_co = slot.co_margin;
            cx.notify();
        }
    }

    fn set_all_core_co(&mut self, value: f32, cx: &mut Context<Self>) {
        let next = co_from_slider(value);
        if next != self.all_core_co {
            self.all_core_co = next;
            cx.notify();
        }
    }

    fn set_per_core_co(&mut self, value: f32, cx: &mut Context<Self>) {
        let next = co_from_slider(value);
        if next != self.per_core_co {
            self.per_core_co = next;
            cx.notify();
        }
    }

    fn cancel_unlock(&mut self, cx: &mut Context<Self>) {
        self.confirm_unlock = false;
        cx.notify();
    }

    fn cancel_force_stock(&mut self, cx: &mut Context<Self>) {
        self.confirm_force_stock = false;
        cx.notify();
    }

    fn unlock_smu(&mut self, cx: &mut Context<Self>) {
        // The confirm layer stays clickable while it fades out: act only while it is open.
        if !self.confirm_unlock {
            return;
        }
        self.confirm_unlock = false;
        self.rt.update_ui_prefs(|u| {
            u.amd_tuning_unlocked = true;
        });
        self.unlocked = true;
        self.refresh_smu_status_once(cx);
        cx.notify();
    }

    fn refresh_smu_status_once(&mut self, cx: &mut Context<Self>) {
        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<SmuStatus>(1);
        self.rt.spawn_bg(async move {
            let st = handle
                .spawn_blocking(win_util::smu_status)
                .await
                .unwrap_or_default();
            let _ = tx.send(st).await;
        });
        self._status_refresh = Some(cx.spawn(async move |this, cx| {
            if let Ok(st) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    if view.set_smu_status(st) {
                        cx.notify();
                    }
                });
            }
        }));
    }

    fn apply_all_core_co(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let margin = self.all_core_co.clamp(CO_MIN, CO_MAX);
        self.busy = true;
        self.busy_op = Some(SmuBusyOp::AllCore);
        cx.notify();

        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<SmuApplyResult>(1);
        self.rt.spawn_bg(async move {
            let res = handle
                .spawn_blocking(move || smu::apply_co_all(margin))
                .await
                .unwrap_or_else(|e| SmuApplyResult {
                    ok: false,
                    detail: format!("task error: {e}"),
                });
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.busy = false;
                    view.busy_op = None;
                    if res.ok {
                        for c in &mut view.cores {
                            c.co_margin = margin;
                        }
                        view.refresh_core_cells();
                        let co_str = fmt_co(margin);
                        let msg = if res.detail.trim().is_empty() {
                            format!(
                                "{} ({co_str})",
                                tf(lang, "全核 CO 偏移已写入 SMU", "All-core CO applied to SMU")
                            )
                        } else {
                            format!(
                                "{} ({co_str}) · {}",
                                tf(lang, "全核 CO 偏移已写入 SMU", "All-core CO applied to SMU"),
                                res.detail
                            )
                        };
                        view.set_feedback(msg, true);
                    } else {
                        let detail = if res.detail.trim().is_empty() {
                            tf(lang, "SMU 拒绝或无响应", "SMU rejected or timed out").to_string()
                        } else {
                            res.detail
                        };
                        view.set_feedback(
                            format!(
                                "{}: {detail}",
                                tf(lang, "全核 CO 写入失败", "All-core CO write failed")
                            ),
                            false,
                        );
                    }
                    view.refresh_smu_status_once(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_single_core_co(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let Some(slot) = self.cores.get(self.selected_core_ix).cloned() else {
            return;
        };
        let margin = self.per_core_co.clamp(CO_MIN, CO_MAX);
        let ccd = slot.ccd_id;
        let core = slot.core_in_ccd;
        let ix = self.selected_core_ix;
        self.busy = true;
        self.busy_op = Some(SmuBusyOp::SingleCore);
        cx.notify();

        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<SmuApplyResult>(1);
        self.rt.spawn_bg(async move {
            let res = handle
                .spawn_blocking(move || smu::apply_co(ccd, core, margin))
                .await
                .unwrap_or_else(|e| SmuApplyResult {
                    ok: false,
                    detail: format!("task error: {e}"),
                });
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.busy = false;
                    view.busy_op = None;
                    if res.ok {
                        if let Some(c) = view.cores.get_mut(ix) {
                            c.co_margin = margin;
                        }
                        view.refresh_core_cells();
                        let co_str = fmt_co(margin);
                        let msg = if res.detail.trim().is_empty() {
                            format!(
                                "CCD{ccd} Core {core} → CO {co_str} ({})",
                                tf(lang, "已生效", "applied")
                            )
                        } else {
                            format!("CCD{ccd} Core {core} → CO {co_str} · {}", res.detail)
                        };
                        view.set_feedback(msg, true);
                    } else {
                        let detail = if res.detail.trim().is_empty() {
                            tf(lang, "SMU 拒绝或无响应", "SMU rejected or timed out").to_string()
                        } else {
                            res.detail
                        };
                        view.set_feedback(
                            format!(
                                "CCD{ccd} Core {core} {}: {detail}",
                                tf(lang, "写入失败", "write failed")
                            ),
                            false,
                        );
                    }
                    view.refresh_smu_status_once(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn force_stock_confirmed(&mut self, cx: &mut Context<Self>) {
        // The confirm layer stays clickable while it fades out: act only while it is open.
        if self.busy || !self.confirm_force_stock {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.confirm_force_stock = false;
        self.busy = true;
        self.busy_op = Some(SmuBusyOp::ForceStock);
        cx.notify();

        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<SmuApplyResult>(1);
        self.rt.spawn_bg(async move {
            let res = handle
                .spawn_blocking(smu::force_stock_co)
                .await
                .unwrap_or_else(|e| SmuApplyResult {
                    ok: false,
                    detail: format!("task error: {e}"),
                });
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.busy = false;
                    view.busy_op = None;
                    if res.ok {
                        for c in &mut view.cores {
                            c.co_margin = 0;
                        }
                        view.refresh_core_cells();
                        view.all_core_co = 0;
                        view.per_core_co = 0;
                        view.set_feedback(
                            tf(
                                lang,
                                "已强制归零全核 CO（重启后可恢复 BIOS 设定）",
                                "Forced all-core CO to 0 (reboot to restore BIOS offsets)",
                            ),
                            true,
                        );
                    } else {
                        let detail = if res.detail.trim().is_empty() {
                            tf(lang, "SMU 拒绝或无响应", "SMU rejected or timed out").to_string()
                        } else {
                            res.detail
                        };
                        view.set_feedback(
                            format!(
                                "{}: {detail}",
                                tf(lang, "强制归零失败", "Force stock failed")
                            ),
                            false,
                        );
                    }
                    view.refresh_smu_status_once(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_pbo_limits(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let ppt = parse_pos_f64(&self.ppt_input.read(cx).value());
        let tdc = parse_pos_f64(&self.tdc_input.read(cx).value());
        let edc = parse_pos_f64(&self.edc_input.read(cx).value());
        let scalar = self
            .scalar_input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .ok()
            .map(|v| v.clamp(1, 10));

        if ppt.is_none() && tdc.is_none() && edc.is_none() && scalar.is_none() {
            self.set_feedback(
                tf(lang, "请至少填写一项有效的 PBO 数值", "Enter at least one PBO value"),
                false,
            );
            cx.notify();
            return;
        }

        self.busy = true;
        self.busy_op = Some(SmuBusyOp::Pbo);
        cx.notify();

        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<(usize, Vec<String>)>(1);
        self.rt.spawn_bg(async move {
            let outcome = handle
                .spawn_blocking(move || {
                    let mut ok_count = 0usize;
                    let mut errs: Vec<String> = Vec::new();
                    if let Some(v) = ppt {
                        let r = smu::apply_limit("ppt", v);
                        if r.ok {
                            ok_count += 1;
                        } else {
                            let d = if r.detail.trim().is_empty() {
                                "rejected"
                            } else {
                                r.detail.as_str()
                            };
                            errs.push(format!("PPT: {d}"));
                        }
                    }
                    if let Some(v) = tdc {
                        let r = smu::apply_limit("tdc", v);
                        if r.ok {
                            ok_count += 1;
                        } else {
                            let d = if r.detail.trim().is_empty() {
                                "rejected"
                            } else {
                                r.detail.as_str()
                            };
                            errs.push(format!("TDC: {d}"));
                        }
                    }
                    if let Some(v) = edc {
                        let r = smu::apply_limit("edc", v);
                        if r.ok {
                            ok_count += 1;
                        } else {
                            let d = if r.detail.trim().is_empty() {
                                "rejected"
                            } else {
                                r.detail.as_str()
                            };
                            errs.push(format!("EDC: {d}"));
                        }
                    }
                    if let Some(s) = scalar {
                        let r = smu::set_scalar(s);
                        if r.ok {
                            ok_count += 1;
                        } else {
                            let d = if r.detail.trim().is_empty() {
                                "rejected"
                            } else {
                                r.detail.as_str()
                            };
                            errs.push(format!("SCALAR: {d}"));
                        }
                    }
                    (ok_count, errs)
                })
                .await
                .unwrap_or_else(|e| (0, vec![format!("task error: {e}")]));
            let _ = tx.send(outcome).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok((ok_count, errs)) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.busy = false;
                    view.busy_op = None;
                    if errs.is_empty() && ok_count > 0 {
                        view.set_feedback(
                            format!(
                                "{} ({ok_count})",
                                tf(lang, "PBO 限值已写入 SMU", "PBO limits applied to SMU")
                            ),
                            true,
                        );
                    } else if ok_count > 0 {
                        view.set_feedback(
                            format!(
                                "{} ({ok_count}) · {}: {}",
                                tf(lang, "部分 PBO 参数已生效", "Partial PBO applied"),
                                tf(lang, "失败", "failed"),
                                errs.join("; ")
                            ),
                            false,
                        );
                    } else {
                        view.set_feedback(
                            format!(
                                "{}: {}",
                                tf(lang, "PBO 写入失败", "PBO apply failed"),
                                errs.join("; ")
                            ),
                            false,
                        );
                    }
                    view.refresh_smu_status_once(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // =========================================================================
    // Sub-View 0: Per-Core CO Slab + SMU Control Wing
    // =========================================================================

    fn render_co_pbo_view(
        &self,
        view: &WeakEntity<Self>,
        lang: Lang,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let status = &self.smu_status;
        let loaded = status.loaded;
        let can_write = loaded && status.supported;
        let show_unsupported =
            (loaded && !status.supported) || status.unsupported_reason.is_some();
        let unsupported_t = motion::leaving(
            "smu-unsupported-presence",
            show_unsupported,
            dur::LEAVE,
            window,
            cx,
        );
        let locked = !can_write || self.busy;
        let unsupported_detail: SharedString = status
            .unsupported_reason
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                tf(
                    lang,
                    "仅支持 AMD Zen 4 / Zen 5 (AM5) 桌面处理器；所有 CO / PBO 写入控件已自动禁用。",
                    "Only AMD Zen 4 / Zen 5 (AM5) desktop CPUs are supported; CO / PBO write controls are disabled.",
                )
                .to_string()
            })
            .into();

        let pawn_badge: SharedString = if status.pawn_io {
            tf(lang, "PawnIO: 已就绪", "PawnIO: READY").into()
        } else {
            tf(lang, "PawnIO: 未检测到", "PawnIO: MISSING").into()
        };
        let smu_badge: SharedString = if loaded {
            if !status.version_str.is_empty() {
                format!("RyzenSMU: {}", status.version_str).into()
            } else {
                tf(lang, "RyzenSMU: 已加载", "RyzenSMU: LOADED").into()
            }
        } else {
            tf(lang, "RyzenSMU: 未加载", "RyzenSMU: OFFLINE").into()
        };

        let asset_id = if ef.dark {
            ModelAssetId::SmuDark
        } else {
            ModelAssetId::SmuLight
        };
        let model = ModelCacheGlobal::get_or_request(asset_id, window, cx);
        let sel_ix = self.selected_core_ix;
        let hov_ix = self.hovered_core_ix;
        let bars: Vec<CoreBar> = self
            .cores
            .iter()
            .enumerate()
            .map(|(ix, slot)| {
                let shown = motion::glide(("smu-co-bar", ix), slot.co_margin as f32, window, cx);
                CoreBar {
                    margin: slot.co_margin,
                    shown,
                    sel: motion::toward(("smu-core-sel", ix), ix == sel_ix, dur::SELECT, window, cx),
                    hov: motion::toward(
                        ("smu-core-hov", ix),
                        hov_ix == Some(ix),
                        dur::HOVER_COLOR,
                        window,
                        cx,
                    ),
                    over: motion::toward(
                        ("smu-core-over", ix),
                        slot.co_margin > 0 || shown > 0.5,
                        dur::HOVER_COLOR,
                        window,
                        cx,
                    ),
                }
            })
            .collect();

        let focus_slot = hov_ix
            .and_then(|ix| self.cores.get(ix))
            .or(self.cores.get(sel_ix));
        let geometry = callout_geometry(
            self.stage_bounds.get(),
            bars.get(sel_ix).map(|bar| bar.shown),
            sel_ix,
        );
        let callout = focus_slot.zip(geometry).map(|(slot, ((ax, ay), at))| {
            EfCallout::new(core_title(slot), format!("CO {}", fmt_co(slot.co_margin)))
                .hue(EfHue::Cpu)
                .anchor(
                    motion::glide("smu-callout-ax", ax, window, cx),
                    motion::glide("smu-callout-ay", ay, window, cx),
                )
                .at(at.0, at.1)
        });

        let numeral = EfNumeral::new(fmt_co(self.all_core_co))
            .label("CURVE OPTIMIZER")
            .unit("CO")
            .underline(true);
        // G3: crossing into a positive (overvolt) margin plays one 3-blink flicker; it mounts
        // only while positive.
        let numeral = if self.all_core_co > 0 {
            motion::flicker(
                div().child(numeral.tone(EfTone::Notice)),
                "smu-co-over",
                3,
                0,
                cx,
            )
        } else {
            numeral.into_any_element()
        };
        let reply = status.last_reply.clone().map(|reply| {
            let ok = status.last_reply_ok;
            let chip = div().child(
                EfChip::new("smu-reply", format!("SMU REPLY: {reply}"), ChipKind::Code).icon(
                    if ok {
                        EndfieldIcon::Check
                    } else {
                        EndfieldIcon::Warn
                    },
                ),
            );
            // Mounts rising; a failed reply plays one 3-blink flicker instead (G3).
            let chip = if ok {
                motion::enter(chip, "smu-reply-in", (0.0, motion::ENTER_RISE), 0, cx)
            } else {
                motion::flicker(chip, "smu-reply-fail", 3, 0, cx)
            };
            div().absolute().bottom_0().left_0().child(chip)
        });

        let bounds_cell = Rc::clone(&self.stage_bounds);
        let slab = CoSlab { model, bars, ef };
        let stage = div()
            .id("smu-3d-vrm-stage")
            .relative()
            .flex_1()
            .min_h(px(260.))
            .w_full()
            .cursor(if hov_ix.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::default()
            })
            .on_mouse_move(listener(view, |this, ev: &MouseMoveEvent, _, cx| {
                let next = hit_test_smu_core(this.stage_bounds.get(), ev.position, this.cores.len());
                if next != this.hovered_core_ix {
                    this.hovered_core_ix = next;
                    cx.notify();
                }
            }))
            .on_hover(listener(view, |this, hovered: &bool, _, cx| {
                if !*hovered && this.hovered_core_ix.is_some() {
                    this.hovered_core_ix = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                listener(view, |this, ev: &MouseDownEvent, _, cx| {
                    let hit =
                        hit_test_smu_core(this.stage_bounds.get(), ev.position, this.cores.len());
                    if let Some(ix) = hit {
                        this.select_core(ix, cx);
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, window, _| {
                        // The callout reads the stage size in render: re-render once when it
                        // changes. Hit-testing reads the latest origin from the cell.
                        let old = bounds_cell.replace(bounds);
                        if old.size != bounds.size {
                            window.request_animation_frame();
                        }
                    },
                    move |bounds, _, window, _| paint_smu_co_slab(window, bounds, &slab),
                )
                .size_full(),
            )
            .children(callout)
            .child(div().absolute().top_0().left_0().child(numeral))
            .child(
                v_flex()
                    .absolute()
                    .top_0()
                    .right_0()
                    .items_end()
                    .gap(px(6.))
                    .child(status_chip("smu-pawnio", "smu-pawnio-fl", pawn_badge, status.pawn_io, cx))
                    .child(status_chip("smu-ryzensmu", "smu-ryzensmu-fl", smu_badge, loaded, cx)),
            )
            .children(reply);

        let selected: Arc<[bool]> = (0..self.cores.len()).map(|ix| ix == sel_ix).collect();
        let cores_panel = EfPanel::new()
            .title(tf(lang, "单核 Curve Optimizer 选择矩阵", "PER-CORE CO SELECTOR"))
            .code(format!("{} PHYS CORES", self.cores.len()))
            .child(
                EfCells::new("smu-cores", Arc::clone(&self.core_fractions), EfHue::Cpu)
                    .columns(8)
                    .cell(64.0, 36.0)
                    .labels(Arc::clone(&self.core_labels))
                    .values(Arc::clone(&self.core_values))
                    .selected(selected)
                    .on_click(value_listener(view, |this, ix: usize, _, cx| {
                        this.select_core(ix, cx);
                    })),
            );

        let left = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(12.))
            .child(stage)
            .child(cores_panel);

        // 1. All-Core Curve Optimizer
        let all_core = v_flex()
            .gap(px(8.))
            .child(EfSectionTitle::new(tf(
                lang,
                "全核 Curve Optimizer",
                "ALL-CORE CURVE OPTIMIZER",
            )))
            .child(knob_block(
                ef,
                "smu-co-all",
                "smu-co-all-slider",
                self.all_core_co,
                locked,
                value_listener(view, |this, v: f32, _, cx| this.set_all_core_co(v, cx)),
            ))
            .child(
                h_flex()
                    .child(h_flex().flex_1().child(legend("-50", EfText::Label, ef, cx)))
                    .child(legend(
                        tf(lang, "负值降压 / 正值加压", "- undervolt / + overvolt"),
                        if lang.is_zh() {
                            EfText::LabelCjk
                        } else {
                            EfText::Label
                        },
                        ef,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .flex_1()
                            .justify_end()
                            .child(legend("+30", EfText::Label, ef, cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        EfButton::new(
                            "smu-force-stock",
                            tf(lang, "强制归零", "Force Stock"),
                            ButtonKind::Danger,
                        )
                        .size(ButtonSize::Small)
                        .busy(self.busy_with(SmuBusyOp::ForceStock))
                        .disabled(!can_write || self.blocked_by_other(SmuBusyOp::ForceStock))
                        .on_click(listener(view, |this, _, _, cx| {
                            this.confirm_force_stock = true;
                            cx.notify();
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                        EfButton::new(
                            "smu-apply-coall",
                            tf(lang, "应用全核 CO", "APPLY ALL-CORE CO"),
                            ButtonKind::Primary,
                        )
                        .busy(self.busy_with(SmuBusyOp::AllCore))
                        .disabled(!can_write || self.blocked_by_other(SmuBusyOp::AllCore))
                        .on_click(listener(view, |this, _, _, cx| {
                            this.apply_all_core_co(cx);
                        })),
                    ),
            );

        // 2. Per-Core Curve Optimizer Override: the detail of the selected core swaps up (G3).
        let per_core = (!self.cores.is_empty()).then(|| {
            div().flex_none().child(motion::swap(
                "smu-per-core",
                sel_ix as u64,
                SwapDir::Up,
                |k, _, cx| self.per_core_block(view, lang, k as usize, locked, can_write, cx),
                window,
                cx,
            ))
        });

        // 3. PBO PPT / TDC / EDC / Scalar Limits
        let pbo = v_flex()
            .gap(px(8.))
            .child(EfSectionTitle::new(tf(
                lang,
                "PBO 功耗与电流限值",
                "PBO POWER & CURRENT LIMITS",
            )))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(pbo_cell(
                        ef,
                        "smu-pbo-ppt",
                        "PPT (W)",
                        "W (e.g. 200)",
                        &self.ppt_input,
                        locked,
                        cx,
                    ))
                    .child(pbo_cell(
                        ef,
                        "smu-pbo-tdc",
                        "TDC (A)",
                        "A (e.g. 160)",
                        &self.tdc_input,
                        locked,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(pbo_cell(
                        ef,
                        "smu-pbo-edc",
                        "EDC (A)",
                        "A (e.g. 225)",
                        &self.edc_input,
                        locked,
                        cx,
                    ))
                    .child(pbo_cell(
                        ef,
                        "smu-pbo-scalar",
                        "SCALAR (1-10×)",
                        "1 - 10",
                        &self.scalar_input,
                        locked,
                        cx,
                    )),
            )
            .child(
                h_flex().justify_end().child(
                    EfButton::new(
                        "smu-apply-pbo",
                        tf(lang, "应用 PBO", "APPLY PBO"),
                        ButtonKind::Secondary,
                    )
                    .busy(self.busy_with(SmuBusyOp::Pbo))
                    .disabled(!can_write || self.blocked_by_other(SmuBusyOp::Pbo))
                    .on_click(listener(view, |this, _, _, cx| {
                        this.apply_pbo_limits(cx);
                    })),
                ),
            );

        let feedback = self.feedback.clone().map(|(msg, ok)| {
            EfHazardBanner::new(
                SharedString::from(format!("smu-feedback-{}", self.feedback_seq)),
                msg,
            )
            .tone(if ok { EfTone::Ok } else { EfTone::Danger })
        });
        let wing_code = if can_write {
            "ARMED"
        } else if show_unsupported {
            "UNSUPPORTED"
        } else {
            "READONLY"
        };
        let wing = v_flex().flex_none().w(px(400.)).h_full().child(
            EfPanel::new()
                .title(tf(lang, "SMU 实时调控面板", "SMU OVERRIDE CONTROLS"))
                .code(wing_code)
                .fill()
                .flush()
                .child(
                    v_flex()
                        .id("smu-controls-scroll")
                        .flex_1()
                        .min_h_0()
                        .gap(px(12.))
                        .p(px(16.))
                        .child(all_core)
                        .children(per_core)
                        .child(pbo)
                        .children(feedback)
                        .overflow_y_scrollbar(),
                ),
        );

        v_flex()
            .size_full()
            .gap(px(10.))
            .child(
                EfHazardBanner::new(
                    "smu-override",
                    tf(
                        lang,
                        "实时 SMU 覆写提示 — 不会写入 BIOS，不会自动回退",
                        "LIVE SMU OVERRIDE — VOLATILE UNTIL REBOOT, NO AUTO-REVERT",
                    ),
                )
                .desc(tf(
                    lang,
                    "Curve Optimizer 写入仅在本次启动生效；若需恢复主板 BIOS 内的原有负压设置，请直接重启系统，切勿误点「强制归零」。",
                    "Curve Optimizer writes apply live for this boot only. Reboot to restore BIOS undervolt; Force Stock writes 0 across all cores.",
                ))
                .tone(EfTone::Notice),
            )
            .when_some(unsupported_t, |col, t| {
                col.child(
                    EfHazardBanner::new(
                        "smu-unsupported",
                        tf(
                            lang,
                            "当前处理器不支持 AM5 / Ryzen SMU 实时调校",
                            "CPU UNSUPPORTED FOR AM5 / RYZEN SMU TUNING",
                        ),
                    )
                    .desc(unsupported_detail)
                    .tone(EfTone::Danger)
                    .presence(t)
                    .collapse(true),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap(px(16.))
                    .child(left)
                    .child(wing),
            )
            .into_any_element()
    }

    /// Per-core override block for core `ix`: the selected core shows the knob's value, a
    /// leaving one its tracked margin.
    fn per_core_block(
        &self,
        view: &WeakEntity<Self>,
        lang: Lang,
        ix: usize,
        locked: bool,
        can_write: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let ef = Ef::of(cx);
        let slot = self.cores.get(ix)?;
        let value = if ix == self.selected_core_ix {
            self.per_core_co
        } else {
            slot.co_margin
        };
        Some(
            v_flex()
                .gap(px(8.))
                .child(EfSectionTitle::new(core_title(slot)))
                .child(knob_block(
                    ef,
                    "smu-co-core",
                    "smu-co-core-slider",
                    value,
                    locked,
                    value_listener(view, |this, v: f32, _, cx| this.set_per_core_co(v, cx)),
                ))
                .child(
                    h_flex()
                        .justify_between()
                        .child(legend("-50", EfText::Label, ef, cx))
                        .child(legend("+30", EfText::Label, ef, cx)),
                )
                .child(
                    h_flex().justify_end().child(
                        EfButton::new(
                            "smu-apply-single",
                            tf(lang, "应用单核偏移", "Apply Per-Core CO"),
                            ButtonKind::Secondary,
                        )
                        .busy(self.busy_with(SmuBusyOp::SingleCore))
                        .disabled(!can_write || self.blocked_by_other(SmuBusyOp::SingleCore))
                        .on_click(listener(view, |this, _, _, cx| {
                            this.apply_single_core_co(cx);
                        })),
                    ),
                )
                .into_any_element(),
        )
    }

    // =========================================================================
    // Sub-View 1: Grouped Deep SMU Telemetry
    // =========================================================================

    fn render_deep_telemetry_view(&self, lang: Lang) -> AnyElement {
        let groups = self.telemetry.iter().map(|group| {
            let title = EfSectionTitle::new(tf(lang, group.zh, group.en))
                .tag(group.en)
                .index(group.stats.len().to_string());
            v_flex()
                .gap(px(8.))
                .child(title)
                .children(group.stats.chunks(3).map(|chunk| {
                    h_flex()
                        .items_start()
                        .gap(px(32.))
                        .children(chunk.iter().map(|stat| {
                            div().flex_1().min_w_0().child(
                                EfStat::new(stat.name.clone(), stat.value.clone())
                                    .unit(group.unit)
                                    .glide(stat.glide.clone()),
                            )
                        }))
                        .children((chunk.len()..3).map(|_| div().flex_1()))
                }))
        });

        v_flex()
            .size_full()
            .child(
                EfPanel::new()
                    .title(tf(lang, "深层 SMU / CPU 传感器矩阵", "DEEP SMU SENSOR TELEMETRY"))
                    .code(format!("{} SENSORS", self.sensor_count))
                    .fill()
                    .flush()
                    .child(
                        v_flex()
                            .id("smu-telemetry-scroll")
                            .flex_1()
                            .min_h_0()
                            .gap(px(12.))
                            .p(px(16.))
                            .when(self.sensor_count == 0, |body| {
                                body.child(EfEmpty::new(tf(
                                    lang,
                                    "暂未收到深层 CPU/SMU 传感器数据（需 sensord 与硬件传感器驱动就绪）。",
                                    "No deep CPU/SMU sensor telemetry yet (requires sensord hardware driver).",
                                )))
                            })
                            .children(groups)
                            .overflow_y_scrollbar(),
                    ),
            )
            .into_any_element()
    }
}

impl Render for HwSmuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();

        // Deep CPU sensor telemetry is ALWAYS visible without unlocking SMU writes.
        // The unlock gate applies ONLY to the CO + PBO write bay (sub_view == 0).
        let key = self.key();
        if key != self.sub_key {
            self.sub_dir = swap_dir(self.sub_key, key);
            self.sub_key = key;
        }
        let view = cx.weak_entity();
        let this: &Self = self;
        let body = motion::swap(
            "smu-sub",
            key,
            this.sub_dir,
            |k, window, cx| {
                Some(match k {
                    0 => locked_gate(&view, lang, cx),
                    1 => this.render_co_pbo_view(&view, lang, window, cx),
                    _ => this.render_deep_telemetry_view(lang),
                })
            },
            window,
            cx,
        );

        let unlock_t = motion::leaving(
            "smu-confirm-unlock-presence",
            this.confirm_unlock,
            dur::BAND_OUT,
            window,
            cx,
        );
        let stock_t = motion::leaving(
            "smu-confirm-stock-presence",
            !this.confirm_unlock && this.confirm_force_stock,
            dur::BAND_OUT,
            window,
            cx,
        );

        div()
            .relative()
            .size_full()
            .child(body)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .children(unlock_t.map(|t| unlock_confirm(&view, lang, t)))
                    .children(stock_t.map(|t| force_stock_confirm(&view, lang, t))),
            )
    }
}

// =============================================================================
// Locked Protocol Gate (gates CO+PBO writes ONLY — Deep Telemetry is always open)
// =============================================================================

fn locked_gate(view: &WeakEntity<HwSmuView>, lang: Lang, cx: &App) -> AnyElement {
    let ef = Ef::of(cx);

    let footer = h_flex()
        .gap(px(8.))
        .child(
            EfButton::new(
                "smu-goto-telemetry",
                tf(lang, "查看 CPU 深层遥测", "View CPU Sensors"),
                ButtonKind::Secondary,
            )
            .on_click(listener(view, |this, _, _, cx| {
                this.set_sub_view(1, cx);
            })),
        )
        .child(
            EfButton::new(
                "smu-goto-settings",
                tf(lang, "系统设置", "Settings"),
                ButtonKind::Text,
            )
            .on_click(|_, _, cx| {
                CorePilotGlobal::navigate(cx, NavTarget::Protocol(ProtocolSection::Settings));
            }),
        )
        .child(div().flex_1())
        .child(
            EfButton::new(
                "smu-unlock-btn",
                tf(lang, "解锁 AMD SMU 协议", "UNLOCK SMU PROTOCOL"),
                ButtonKind::Primary,
            )
            .icon(EndfieldIcon::Unlock)
            .on_click(listener(view, |this, _, _, cx| {
                this.confirm_unlock = true;
                cx.notify();
            })),
        );

    let panel = EfPanel::new()
        .title(tf(lang, "AMD RYZEN SMU 底层调校（已锁定）", "AMD SMU TUNING · LOCKED"))
        .code("LOCKED")
        .child(
            EfHazardBanner::new(
                "smu-risk",
                tf(
                    lang,
                    "高危底层硬件接口 — 仅限高级用户",
                    "ADVANCED SILICON INTERFACE — PROCEED WITH CAUTION",
                ),
            )
            .desc(tf(
                lang,
                "通过 PawnIO / RyzenSMU 直接向处理器 SMU 写入 Curve Optimizer 曲线偏移与 PBO 功耗/电流限值。过激的负压可能导致蓝屏或瞬间重启（重启后自动恢复 BIOS 设定）。",
                "Writes live Curve Optimizer margins and PBO limits directly via PawnIO/RyzenSMU. Aggressive negative offsets may cause instability or reboot (reboot restores BIOS defaults).",
            ))
            .tone(EfTone::Danger),
        )
        .child(ef_text(
            EfText::Body,
            tf(
                lang,
                "解锁前 SMU 写入接口保持完全静默（0 SMU 轮询，0 驱动写入）。右侧「遥测」子视图中的 CPU 深层传感器始终免费开放查看，无需解锁。",
                "SMU writes stay silent while locked (0 SMU polling). Deep CPU sensor telemetry in the SENSORS sub-view is always visible without unlocking.",
            ),
            ef.ink_body,
            cx,
        ))
        .child(footer);

    v_flex()
        .size_full()
        .items_center()
        .pt(px(48.))
        .child(div().flex_none().w(px(640.)).child(panel))
        .into_any_element()
}

/// O1: unlock confirm bar on a free scrim at amount `t`; a scrim click cancels.
fn unlock_confirm(view: &WeakEntity<HwSmuView>, lang: Lang, t: f32) -> AnyElement {
    EfScrim::new("smu-confirm-unlock-scrim")
        .free()
        .presence(t)
        .on_click(listener(view, |this, _, _, cx| this.cancel_unlock(cx)))
        .child(
            EfConfirmBar::new(
                "smu-confirm-unlock",
                tf(lang, "确认解锁 AMD SMU 底层调校？", "Unlock AMD SMU tuning?"),
            )
            .presence(t)
            .desc(tf(
                lang,
                "Curve Optimizer 与 PBO 限值将直接写入 Ryzen SMU，不当数值可能导致 WHEA 报错、死机或重启（重启可恢复 BIOS 设定）。可随时在「系统设置」中重新锁定。",
                "Curve Optimizer and PBO limits write directly to Ryzen SMU. Bad values can cause WHEA errors, instability, or reboot (reboot restores BIOS values). Re-lock anytime in Settings.",
            ))
            .danger(true)
            .cancel_label(tf(lang, "取消", "Cancel"))
            .confirm_label(tf(lang, "我了解风险，解锁", "I Understand, Unlock"))
            .on_cancel(listener(view, |this, _, _, cx| this.cancel_unlock(cx)))
            .on_confirm(listener(view, |this, _, _, cx| this.unlock_smu(cx))),
        )
        .into_any_element()
}

/// O2: force-stock confirm bar on a free scrim at amount `t`; a scrim click cancels.
fn force_stock_confirm(view: &WeakEntity<HwSmuView>, lang: Lang, t: f32) -> AnyElement {
    EfScrim::new("smu-confirm-stock-scrim")
        .free()
        .presence(t)
        .on_click(listener(view, |this, _, _, cx| this.cancel_force_stock(cx)))
        .child(
            EfConfirmBar::new(
                "smu-confirm-stock",
                tf(
                    lang,
                    "确认向 SMU 强制写入全核 CO = 0？",
                    "Force all-core Curve Optimizer to 0?",
                ),
            )
            .presence(t)
            .desc(tf(
                lang,
                "此操作会在本次启动期间覆盖主板 BIOS 中已设置的负压偏移！若想恢复 BIOS 负压，只需直接重启电脑。",
                "This overrides any BIOS Curve Optimizer offsets for the current boot. Reboot to restore BIOS settings.",
            ))
            .danger(true)
            .cancel_label(tf(lang, "取消", "Cancel"))
            .confirm_label(tf(lang, "强制归零", "Force Stock (0)"))
            .on_cancel(listener(view, |this, _, _, cx| this.cancel_force_stock(cx)))
            .on_confirm(listener(view, |this, _, _, cx| this.force_stock_confirmed(cx))),
        )
        .into_any_element()
}

/// `Context::listener` for elements built inside `motion::swap`, where only `&mut App` is at hand.
fn listener<E: ?Sized>(
    view: &WeakEntity<HwSmuView>,
    f: impl Fn(&mut HwSmuView, &E, &mut Window, &mut Context<HwSmuView>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |event, window, cx| {
        view.update(cx, |this, cx| f(this, event, window, cx)).ok();
    }
}

/// `listener` for ef handlers that pass their value by copy (`f32`, `usize`).
fn value_listener<A: 'static>(
    view: &WeakEntity<HwSmuView>,
    f: impl Fn(&mut HwSmuView, A, &mut Window, &mut Context<HwSmuView>) + 'static,
) -> impl Fn(A, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |value, window, cx| {
        view.update(cx, |this, cx| f(this, value, window, cx)).ok();
    }
}

/// Readiness chip (`Ok` when ready, else `Notice`); dropping to notice plays one 3-blink flicker
/// (G3), mounted only while not ready.
fn status_chip(
    id: &'static str,
    flicker_id: &'static str,
    text: SharedString,
    ready: bool,
    cx: &App,
) -> AnyElement {
    let chip = EfChip::new(id, text, ChipKind::Status);
    if ready {
        chip.tone(EfTone::Ok).into_any_element()
    } else {
        motion::flicker(div().child(chip.tone(EfTone::Notice)), flicker_id, 3, 0, cx)
    }
}

/// Swap key of the visible sub-view: 0 locked gate, 1 CO view, 2 telemetry.
fn sub_key(sub_view: usize, unlocked: bool) -> u64 {
    match (sub_view, unlocked) {
        (0, false) => 0,
        (0, true) => 1,
        _ => 2,
    }
}

/// Swap direction from key `from` to key `to`: `Forward` to a higher key, else `Back`.
fn swap_dir(from: u64, to: u64) -> SwapDir {
    if to > from {
        SwapDir::Forward
    } else {
        SwapDir::Back
    }
}

/// True when two SMU status reads differ in any field.
fn smu_status_changed(a: &SmuStatus, b: &SmuStatus) -> bool {
    a.pawn_io != b.pawn_io
        || a.loaded != b.loaded
        || a.version != b.version
        || a.version_str != b.version_str
        || a.last_reply != b.last_reply
        || a.last_reply_ok != b.last_reply_ok
        || a.supported != b.supported
        || a.unsupported_reason != b.unsupported_reason
}

/// Telemetry groups in `TELEMETRY_GROUPS` order, empty ones dropped. Glide ids follow the
/// sensor's identity (kind, name, n-th duplicate name), not its position.
fn telemetry_groups(sensors: &[CpuSensor]) -> Vec<TelemetryGroup> {
    TELEMETRY_GROUPS
        .iter()
        .filter_map(|&(kind, zh, en, unit)| {
            let mut stats: Vec<TelemetryStat> = Vec::new();
            for sensor in sensors.iter().filter(|s| s.kind.eq_ignore_ascii_case(kind)) {
                // ponytail: O(n²) duplicate-name count; a group holds a few dozen sensors.
                let dup = stats.iter().filter(|s| *s.name == *sensor.name).count();
                stats.push(TelemetryStat {
                    name: sensor.name.clone().into(),
                    value: format_sensor_value(&sensor.kind, sensor.value).into(),
                    glide: format!("smu-stat-{kind}/{}#{dup}", sensor.name).into(),
                });
            }
            (!stats.is_empty()).then_some(TelemetryGroup {
                zh,
                en,
                unit,
                stats,
            })
        })
        .collect()
}

/// Per-core cell values (signed margin text) and fills (`co_fraction`).
fn core_cells(cores: &[PhysCoreSlot]) -> (Arc<[SharedString]>, Arc<[f32]>) {
    (
        cores
            .iter()
            .map(|c| SharedString::from(fmt_co(c.co_margin)))
            .collect(),
        cores
            .iter()
            .map(|c| co_fraction(c.co_margin as f32))
            .collect(),
    )
}

/// Slider value to a written CO margin: rounded, clamped to `CO_MIN..=CO_MAX`.
fn co_from_slider(value: f32) -> i32 {
    value.round().clamp(CO_MIN as f32, CO_MAX as f32) as i32
}

/// Margin magnitude as a 0..=1 fill fraction.
fn co_fraction(margin: f32) -> f32 {
    margin.abs().clamp(0.0, CO_FULL_SCALE) / CO_FULL_SCALE
}

/// Tallest CO bar for a fitted model `dst_h` px high.
fn max_bar_height(dst_h: f32) -> f32 {
    (dst_h * 0.12).clamp(22.0, 54.0)
}

/// Height of a core's CO bar: a 3.5 px stub plus its fill, lifted up to 3 px by the selection
/// amount `lift` (0..=1).
fn co_bar_height(shown_margin: f32, max_bar_h: f32, lift: f32) -> f32 {
    3.5 + co_fraction(shown_margin) * max_bar_h + 3.0 * lift
}

/// Linear interpolation from `a` to `b` by `t`.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `CCD{n} · CORE {n} (C{nn})` caption of a physical core.
fn core_title(slot: &PhysCoreSlot) -> String {
    format!(
        "CCD{} · CORE {} (C{:02})",
        slot.ccd_id, slot.core_in_ccd, slot.global_core
    )
}

/// Stage size when it is large enough to paint and hit-test (finite, at least 64 px each way).
fn stage_size(bounds: Bounds<Pixels>) -> Option<(f32, f32)> {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    (w.is_finite() && h.is_finite() && w >= 64.0 && h >= 64.0).then_some((w, h))
}

/// Stage-relative focus-core callout: the leader anchor (top of the selected core's bar, or the
/// CCD1 anchor when that core has no slot) and the label block origin at the top-right.
fn callout_geometry(
    stage: Bounds<Pixels>,
    selected_shown: Option<f32>,
    selected: usize,
) -> Option<((f32, f32), (f32, f32))> {
    let (w, _) = stage_size(stage)?;
    let meta = smu_meta();
    let dst = compute_fitted_bounds(
        smu_model_area(stage),
        meta.width as f32,
        meta.height as f32,
    );
    let anchor = match (selected_shown, meta.core_slots_16.get(selected)) {
        (Some(shown), Some(&uv)) => {
            let pt = project_uv(dst, uv);
            let bar_h = co_bar_height(shown, max_bar_height(dst.size.height.into()), 1.0);
            point(pt.x, pt.y - px(bar_h + 2.0))
        }
        _ => project_uv(dst, meta.anchors.ccd1),
    };
    let ax = f32::from(anchor.x) - f32::from(stage.origin.x);
    let ay = f32::from(anchor.y) - f32::from(stage.origin.y);
    Some(((ax, ay), ((w - CALLOUT_BLOCK_W).max(0.0), CALLOUT_TOP)))
}

// =============================================================================
// Blender 5.3.0 Cycles OptiX X870E VRM + AM5 Cutaway + Clickable 16-Core CO HUD
// =============================================================================

fn smu_model_area(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let top_pad = (h * 0.07).clamp(16.0, 34.0);
    let bottom_pad = 12.0;
    let side_pad = (w * 0.02).clamp(6.0, 18.0);
    Bounds::new(
        point(px(ox + side_pad), px(oy + top_pad)),
        size(
            px((w - 2.0 * side_pad).max(32.0)),
            px((h - top_pad - bottom_pad).max(32.0)),
        ),
    )
}

fn hit_test_smu_core(
    bounds: Bounds<Pixels>,
    pos: Point<Pixels>,
    core_count: usize,
) -> Option<usize> {
    stage_size(bounds)?;
    if core_count == 0 {
        return None;
    }
    let meta = smu_meta();
    let dst = compute_fitted_bounds(
        smu_model_area(bounds),
        meta.width as f32,
        meta.height as f32,
    );
    let dst_w: f32 = dst.size.width.into();
    let max_dist = (dst_w * meta.slot_u_step * 0.72).clamp(9.0, 22.0);
    let max_dist_sq = max_dist * max_dist;
    let px_x: f32 = pos.x.into();
    let px_y: f32 = pos.y.into();

    let n = core_count.min(meta.core_slots_16.len());
    let mut best: Option<(usize, f32)> = None;
    for ix in 0..n {
        let pt = project_uv(dst, meta.core_slots_16[ix]);
        let cx: f32 = pt.x.into();
        let cy: f32 = pt.y.into();
        // Allow clicking slightly above the core pad along the rising CO pillar as well
        let dx = px_x - cx;
        let dy = (px_y - (cy - 6.0)) * 0.85;
        let d2 = dx * dx + dy * dy;
        if d2 <= max_dist_sq && best.is_none_or(|(_, bd)| d2 < bd) {
            best = Some((ix, d2));
        }
    }
    best.map(|(ix, _)| ix)
}

/// One core's bar as painted: tracked margin, glided margin and its eased selection, hover and
/// overvolt amounts (0..=1).
struct CoreBar {
    margin: i32,
    shown: f32,
    sel: f32,
    hov: f32,
    over: f32,
}

/// Everything the CO slab painter needs for one frame.
struct CoSlab {
    model: Option<Arc<RenderImage>>,
    bars: Vec<CoreBar>,
    ef: &'static Ef,
}

fn paint_smu_co_slab(window: &mut Window, bounds: Bounds<Pixels>, slab: &CoSlab) {
    let Some((w, h)) = stage_size(bounds) else {
        return;
    };
    let ef = slab.ef;
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let meta = smu_meta();
    let model_area = smu_model_area(bounds);

    // 1. Paint Blender 5.3.0 Cycles OptiX X870E VRM + AM5 Cutaway
    let dst = match slab.model.clone() {
        Some(img) => {
            paint_fitted_model(window, model_area, img, meta.width as f32, meta.height as f32)
        }
        None => compute_fitted_bounds(model_area, meta.width as f32, meta.height as f32),
    };
    let dst_w: f32 = dst.size.width.into();
    let dst_h: f32 = dst.size.height.into();

    // 2. Interactive 16-Core Curve Optimizer Telemetry Nodes on `core_slots_16`
    //    (0..8 on CCD0, 8..16 on CCD1), pre-sorted once back-to-front by screen v (0 alloc/frame).
    static SORTED_SLOTS_16: std::sync::OnceLock<[usize; 16]> = std::sync::OnceLock::new();
    let sorted_all = SORTED_SLOTS_16.get_or_init(|| {
        let mut arr = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        arr.sort_by(|&a, &b| meta.core_slots_16[a][1].total_cmp(&meta.core_slots_16[b][1]));
        arr
    });
    let slot_count = slab.bars.len().min(meta.core_slots_16.len());

    let node_w = (dst_w * meta.slot_u_step * 0.56).clamp(4.0, 9.5);
    let pad_h = (dst_h * meta.slot_v_step * 0.16).clamp(1.8, 3.8);
    let max_bar_h = max_bar_height(dst_h);

    for &ix in sorted_all.iter().filter(|&&ix| ix < slot_count) {
        let Some(bar) = slab.bars.get(ix) else {
            continue;
        };
        let pt = project_uv(dst, meta.core_slots_16[ix]);
        let bx: f32 = pt.x.into();
        let by: f32 = pt.y.into();

        let depth_frac = co_fraction(bar.shown);
        let deep = depth_frac > 0.01;
        let lit = bar.sel.max(bar.hov);
        let bar_h = co_bar_height(bar.shown, max_bar_h, bar.sel);

        // Rest color by margin, easing to `notice` for an overvolt margin and to `yellow_line`
        // while selected / hovered.
        let rest = if bar.margin < 0 || deep {
            ef.hue(EfHue::Cpu)
        } else {
            ef.ink_secondary
        };
        let col = motion::mix(motion::mix(rest, ef.notice, bar.over), ef.yellow_line, lit);

        // Reticle ring around the selected / hovered physical core
        let ring_a = bar.sel.max(0.698 * bar.hov);
        if ring_a > 0.0 {
            paint_reticle(
                window,
                pt,
                (node_w * 1.15, node_w * 0.66),
                1.2 + 0.3 * bar.sel,
                ef.yellow_line.opacity(ring_a),
            );
        }

        // Core base telemetry pad
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx - node_w * 0.54), px(by - pad_h * 0.5)),
                size(px(node_w * 1.08), px(pad_h)),
            ),
            col.opacity(lerp(0.251, 0.392, lit)),
        ));

        // Vertical CO magnitude beam
        let rest_a = if deep { 0.6 } else { 0.251 };
        let beam_a = lerp(lerp(rest_a, 0.698, bar.hov), 0.784, bar.sel);
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx - node_w * 0.5), px(by - bar_h)),
                size(px(node_w), px(bar_h)),
            ),
            col.opacity(beam_a),
        ));

        // Top cap
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx - node_w * 0.56), px(by - bar_h - 1.5)),
                size(px(node_w * 1.12), px(1.8)),
            ),
            motion::mix(
                col.opacity(if deep { 0.784 } else { 0.6 }),
                ef.yellow_line,
                lit,
            ),
        ));
    }

    // 3. Dotted structure leaders anchored to `anchors.{vrm, ccd0, iod}` (the selected core's
    //    leader is drawn by the stage's `EfCallout`).
    let leader = ef.ring_line;

    // 3a. VRM 20+2 power stage -> top-left CURVE OPTIMIZER numeral
    let vrm_end = point(px(ox + 150.0), px(oy + 106.0));
    paint_leader(
        window,
        project_uv(dst, meta.anchors.vrm),
        point(vrm_end.x + px(28.0), vrm_end.y),
        vrm_end,
        leader,
    );

    // 3b. CCD0 anchor -> lower-right calibration leader
    let ccd0_end = point(px(ox + w - 76.0), px(oy + h - 22.0));
    paint_leader(
        window,
        project_uv(dst, meta.anchors.ccd0),
        point(ccd0_end.x - px(24.0), ccd0_end.y),
        ccd0_end,
        leader,
    );

    // 3c. I/O Die anchor -> short top-center leader
    let iod_end = point(px(ox + w * 0.56), px(oy + 28.0));
    paint_leader(
        window,
        project_uv(dst, meta.anchors.iod),
        point(iod_end.x - px(16.0), iod_end.y),
        iod_end,
        leader,
    );
}

/// Stroked ellipse with radii `radii` around `center`.
fn paint_reticle(
    window: &mut Window,
    center: Point<Pixels>,
    radii: (f32, f32),
    stroke: f32,
    color: Hsla,
) {
    let cx: f32 = center.x.into();
    let cy: f32 = center.y.into();
    let mut path = PathBuilder::stroke(px(stroke));
    for i in 0..=RETICLE_SEGMENTS {
        let a = TAU * i as f32 / RETICLE_SEGMENTS as f32;
        let p = point(px(cx + radii.0 * a.cos()), px(cy + radii.1 * a.sin()));
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Two-segment dotted leader: anchor -> elbow -> end.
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

fn build_physical_core_slots(topo: &CpuTopology) -> Vec<PhysCoreSlot> {
    let mut seen_core: Vec<(u32, u32)> = Vec::new();
    for l in &topo.logical {
        if !seen_core.iter().any(|&(cid, _)| cid == l.core_id) {
            seen_core.push((l.core_id, l.ccd_id));
        }
    }
    seen_core.sort_by_key(|&(cid, _)| cid);

    let mut per_ccd_counter: std::collections::HashMap<u32, i32> = std::collections::HashMap::new();
    seen_core
        .into_iter()
        .enumerate()
        .map(|(global_core, (_cid, ccd_id))| {
            let entry = per_ccd_counter.entry(ccd_id).or_insert(0);
            let core_in_ccd = *entry;
            *entry += 1;
            PhysCoreSlot {
                ccd_id: ccd_id as i32,
                core_in_ccd,
                global_core,
                co_margin: 0,
            }
        })
        .collect()
}

/// Knob block (page spec): a "CO" plate with the readout over a 34 px `surface_alt` slider strip.
fn knob_block(
    ef: &Ef,
    plate_id: &'static str,
    slider_id: &'static str,
    value: i32,
    disabled: bool,
    on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Div {
    v_flex()
        .child(
            EfPlate::new(plate_id, "CO").cluster(EfReadout::new(fmt_co(value)).on_plate(true)),
        )
        .child(
            h_flex().h(px(34.)).px(px(12.)).bg(ef.surface_alt).child(
                EfSlider::new(slider_id, value as f32, CO_MIN as f32, CO_MAX as f32)
                    .step(1.0)
                    .ticks(11)
                    .disabled(disabled)
                    .on_change(on_change),
            ),
        )
}

/// Range legend text under a knob block.
fn legend(text: &'static str, style: EfText, ef: &Ef, cx: &App) -> Div {
    ef_text(style, text, ef.ink_secondary, cx)
}

/// One PBO grid cell: label over its input, which is disabled while `disabled`.
fn pbo_cell(
    ef: &Ef,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    state: &Entity<InputState>,
    disabled: bool,
    cx: &App,
) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.))
        .child(ef_text(EfText::Label, label, ef.ink_secondary, cx))
        .child(EfInput::new(id, state).placeholder(placeholder).disabled(disabled))
}

fn parse_pos_f64(raw: &str) -> Option<f64> {
    let v = raw.trim().parse::<f64>().ok()?;
    if v.is_finite() && v > 0.0 {
        Some(v)
    } else {
        None
    }
}

fn fmt_co(margin: i32) -> String {
    if margin > 0 {
        format!("+{margin}")
    } else {
        format!("{margin}")
    }
}

fn format_sensor_value(kind: &str, value: Option<f32>) -> String {
    let Some(v) = value.filter(|x| x.is_finite()) else {
        return "—".into();
    };
    match kind {
        "Voltage" => format!("{v:.3}"),
        "Temperature" | "Power" | "Current" | "Load" => format!("{v:.1}"),
        "Clock" => format!("{v:.0}"),
        _ => format!("{v:.2}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(10.), px(20.)), size(px(w), px(h)))
    }

    fn sensor(name: &str, kind: &str, value: f32) -> CpuSensor {
        CpuSensor {
            name: name.into(),
            kind: kind.into(),
            value: Some(value),
        }
    }

    #[test]
    fn sub_key_maps_gate_co_view_and_telemetry() {
        assert_eq!(sub_key(0, false), 0);
        assert_eq!(sub_key(0, true), 1);
        assert_eq!(sub_key(1, false), 2);
        assert_eq!(sub_key(1, true), 2);
    }

    #[test]
    fn swap_dir_is_forward_only_to_a_higher_key() {
        assert_eq!(swap_dir(0, 1), SwapDir::Forward);
        assert_eq!(swap_dir(1, 2), SwapDir::Forward);
        assert_eq!(swap_dir(2, 0), SwapDir::Back);
        assert_eq!(swap_dir(1, 0), SwapDir::Back);
    }

    #[test]
    fn smu_status_changed_sees_every_shown_field() {
        let base = SmuStatus::default();
        assert!(!smu_status_changed(&base, &base.clone()));
        let version = SmuStatus {
            version_str: "93.0.0".into(),
            ..SmuStatus::default()
        };
        assert!(smu_status_changed(&base, &version));
        let reply = SmuStatus {
            last_reply: Some("OK".into()),
            ..SmuStatus::default()
        };
        assert!(smu_status_changed(&base, &reply));
    }

    #[test]
    fn telemetry_groups_keep_order_drop_empty_and_key_glides_by_identity() {
        let sensors = [
            sensor("Core #1", "Load", 40.0),
            sensor("Core #1", "clock", 4800.4),
            sensor("Core #1", "Clock", 4700.0),
            sensor("Bus", "Clock", 100.0),
            sensor("Factor", "Factor", 1.0),
        ];
        let groups = telemetry_groups(&sensors);
        let tags: Vec<&str> = groups.iter().map(|g| g.en).collect();
        assert_eq!(tags, ["CLOCK", "LOAD"]);
        let glides: Vec<&str> = groups[0].stats.iter().map(|s| &*s.glide).collect();
        assert_eq!(
            glides,
            [
                "smu-stat-Clock/Core #1#0",
                "smu-stat-Clock/Core #1#1",
                "smu-stat-Clock/Bus#0"
            ]
        );
        assert_eq!(&*groups[0].stats[0].value, "4800.40");
        assert_eq!(&*groups[0].stats[1].value, "4700");
        assert_eq!(groups[1].unit, "%");
    }

    #[test]
    fn co_from_slider_rounds_and_clamps() {
        assert_eq!(co_from_slider(-15.4), -15);
        assert_eq!(co_from_slider(-15.6), -16);
        assert_eq!(co_from_slider(-80.0), CO_MIN);
        assert_eq!(co_from_slider(44.0), CO_MAX);
    }

    #[test]
    fn co_fraction_is_magnitude_over_full_scale() {
        assert_eq!(co_fraction(0.0), 0.0);
        assert_eq!(co_fraction(-25.0), 0.5);
        assert_eq!(co_fraction(25.0), 0.5);
        assert_eq!(co_fraction(-80.0), 1.0);
    }

    #[test]
    fn co_bar_height_grows_with_magnitude_and_selection_lift() {
        assert_eq!(co_bar_height(0.0, 40.0, 0.0), 3.5);
        assert_eq!(co_bar_height(-50.0, 40.0, 0.0), 43.5);
        assert_eq!(co_bar_height(-50.0, 40.0, 0.5), 45.0);
        assert_eq!(co_bar_height(-50.0, 40.0, 1.0), 46.5);
        assert_eq!(max_bar_height(100.0), 22.0);
        assert_eq!(max_bar_height(1000.0), 54.0);
    }

    #[test]
    fn core_cells_follow_margins() {
        let slot = |co_margin| PhysCoreSlot {
            ccd_id: 0,
            core_in_ccd: 0,
            global_core: 0,
            co_margin,
        };
        let (values, fractions) = core_cells(&[slot(-25), slot(5)]);
        assert_eq!(&*values[0], "-25");
        assert_eq!(&*values[1], "+5");
        assert_eq!(&*fractions, [0.5, 0.1]);
    }

    #[test]
    fn core_title_formats_ccd_core_and_global_index() {
        let slot = PhysCoreSlot {
            ccd_id: 1,
            core_in_ccd: 3,
            global_core: 11,
            co_margin: -20,
        };
        assert_eq!(core_title(&slot), "CCD1 · CORE 3 (C11)");
    }

    #[test]
    fn stage_size_rejects_small_and_non_finite_bounds() {
        assert_eq!(stage_size(stage(63.0, 400.0)), None);
        assert_eq!(stage_size(stage(400.0, f32::NAN)), None);
        assert_eq!(stage_size(stage(64.0, 64.0)), Some((64.0, 64.0)));
    }

    #[test]
    fn callout_geometry_skips_small_stages() {
        assert_eq!(callout_geometry(stage(40.0, 400.0), Some(0.0), 0), None);
    }

    #[test]
    fn callout_geometry_anchors_above_the_selected_bar() {
        let b = stage(900.0, 420.0);
        let ((x0, y0), at) = callout_geometry(b, Some(0.0), 3).expect("stage is large enough");
        let ((x1, y1), _) = callout_geometry(b, Some(-50.0), 3).expect("stage is large enough");
        assert_eq!(at, (900.0 - CALLOUT_BLOCK_W, CALLOUT_TOP));
        assert_eq!(x0, x1);
        assert!(y1 < y0, "a deeper margin raises the anchor");
        assert!((0.0..=900.0).contains(&x0) && (0.0..=420.0).contains(&y0));
    }

    #[test]
    fn callout_geometry_falls_back_to_the_ccd1_anchor() {
        let b = stage(900.0, 420.0);
        let meta = smu_meta();
        let dst = compute_fitted_bounds(smu_model_area(b), meta.width as f32, meta.height as f32);
        let ccd1 = project_uv(dst, meta.anchors.ccd1);
        let expected = (f32::from(ccd1.x) - 10.0, f32::from(ccd1.y) - 20.0);
        let (no_core, _) = callout_geometry(b, None, 0).expect("stage is large enough");
        let (no_slot, _) = callout_geometry(b, Some(-10.0), 99).expect("stage is large enough");
        assert_eq!(no_core, expected);
        assert_eq!(no_slot, expected);
    }

    #[test]
    fn fmt_co_signs_positive_margins_only() {
        assert_eq!(fmt_co(5), "+5");
        assert_eq!(fmt_co(0), "0");
        assert_eq!(fmt_co(-15), "-15");
    }

    #[test]
    fn parse_pos_f64_accepts_only_positive_finite_numbers() {
        assert_eq!(parse_pos_f64(" 200 "), Some(200.0));
        assert_eq!(parse_pos_f64("0"), None);
        assert_eq!(parse_pos_f64("-5"), None);
        assert_eq!(parse_pos_f64("inf"), None);
        assert_eq!(parse_pos_f64("abc"), None);
    }

    #[test]
    fn format_sensor_value_uses_per_kind_precision() {
        assert_eq!(format_sensor_value("Voltage", Some(1.2)), "1.200");
        assert_eq!(format_sensor_value("Clock", Some(4800.4)), "4800");
        assert_eq!(format_sensor_value("Power", Some(88.04)), "88.0");
        assert_eq!(format_sensor_value("Factor", Some(1.0)), "1.00");
        assert_eq!(format_sensor_value("Load", None), "—");
        assert_eq!(format_sensor_value("Load", Some(f32::NAN)), "—");
    }
}
