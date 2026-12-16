//! Unit 01 (`// HARDWARE BAY`) — 3D Multi-CCD Silicon Hologram, Core Grid Mask
//! Picker, Affinity Group Profiles, and Virtualized Settable Process Assignment.

mod matrix;
mod panels;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use corepilot_core::process::ProcInfo;
use corepilot_core::sensors::SensorSample;
use corepilot_core::store::{GroupRule, GroupsState, pick_distinct_hue};
use corepilot_core::sysmon::Metrics;
use corepilot_core::topology::CpuTopology;
use corepilot_core::win_util::Overview;
use corepilot_core::{CoreEvent, CoreRuntime, StoreSection, sampler, win_util};
use corepilot_theme::ef::motion::{self, SwapDir};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfCells, EfCheckbox, EfChip, EfColumn,
    EfConfirmBar, EfDataBand, EfDivider, EfDropdown, EfEmpty, EfHazardBanner, EfHue, EfIconButton, EfInput,
    EfMenu, EfMenuItem, EfPanel, EfPlate, EfSectionTitle, EfSegmented, EfSwatch,
    EfTab, EfTableHead, EfTableRow, EfTabs, EfTagPair, EfText, EfToggle, EfTone, EfTooltip,
    IconButtonKind, PlateSize, TabsKind, ef_text, shape,
};
use corepilot_theme::{EndfieldIcon, Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Bounds, ClipboardItem, Context, CursorStyle, Div, ElementId,
    Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement as _, Pixels, Point, Render, RenderImage, SharedString, Size, Stateful,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Subscription, Task, WeakEntity, Window, canvas, div,
    fill, point, px, size,
};

use crate::app_model::CorePilotGlobal;
use crate::model_assets::{
    ModelAssetId, ModelCacheGlobal, compute_fitted_bounds, compute_subrect_bounds, cpu_meta,
    paint_fitted_model, project_uv,
};

const PRIORITY_REALTIME: u32 = 0x0000_0100;
const PRIORITY_HIGH: u32 = 0x0000_0080;
const PRIORITY_ABOVE_NORMAL: u32 = 0x0000_8000;
const PRIORITY_NORMAL: u32 = 0x0000_0020;
const PRIORITY_BELOW_NORMAL: u32 = 0x0000_4000;
const PRIORITY_LOW: u32 = 0x0000_0040;
const PROC_ROW_HEIGHT: f32 = 44.0;
const BOUND_RULE_ROW_HEIGHT: f32 = 42.0;
const BOUND_RULE_SCROLLBAR_GUTTER: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum RuleScope {
    #[default]
    All,
    Active,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum CoreSortKey {
    Name,
    Hw,
    #[default]
    Cpu,
    Gpu,
    Mem,
    Power,
    Group,
}

#[derive(Clone, Debug)]
struct BoundRuleRow {
    /// Stable per rule (pattern + occurrence), so a re-sort keeps each row's keyed state.
    id: Arc<ElementId>,
    name: SharedString,
    running_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HwClusterKind {
    Unknown,
    All,
    Vcache(u32),
    Freq(u32),
    PCore(u32),
    ECore(u32),
    Standard(u32),
    Mixed,
    Custom,
}

/// Aggregated per-exe row in the Settable Process Matrix (running instances above offline rules).
#[derive(Clone, Debug)]
struct ExeProcRow {
    name: String,
    name_lc: String,
    description: Option<String>,
    exe_path: Option<String>,
    pids: Vec<u32>,
    running: bool,
    hw_allowed: u32,
    hw_total: u32,
    hw_cluster: HwClusterKind,
    cpu: f32,
    gpu: f32,
    mem_mb: u64,
    power_w: f32,
    assigned_group_id: Option<String>,
    assigned_group_name: Option<String>,
    in_selected: bool,
}

#[derive(Clone, Debug)]
struct ProcContextMenu {
    pos: Point<Pixels>,
    name: String,
    name_lc: String,
    primary_pid: Option<u32>,
    exe_path: Option<String>,
    assigned_group_id: Option<String>,
    assigned_group_name: Option<String>,
    running: bool,
}

fn same_executables(prev: &[ProcInfo], next: &[ProcInfo]) -> bool {
    prev.len() == next.len()
        && prev.iter().zip(next).all(|(a, b)| a.settable == b.settable && a.name == b.name)
}

fn classify_live_affinity(affinity: u64, topo: &CpuTopology) -> (u32, u32, HwClusterKind) {
    let total = topo.logical_count.max(1);
    if affinity == 0 {
        return (0, total, HwClusterKind::Unknown);
    }
    let full = full_cpu_mask(topo.logical_count);
    let effective = if full != 0 { affinity & full } else { affinity };
    let allowed = effective.count_ones();
    if full != 0 && effective == full {
        return (allowed, total, HwClusterKind::All);
    }
    for ccd in &topo.ccds {
        if ccd.mask != 0 && effective == ccd.mask {
            let kind = match ccd.kind.as_str() {
                "vcache" => HwClusterKind::Vcache(ccd.ccd_id),
                "freq" => HwClusterKind::Freq(ccd.ccd_id),
                "pcore" => HwClusterKind::PCore(ccd.ccd_id),
                "ecore" => HwClusterKind::ECore(ccd.ccd_id),
                _ if ccd.is_vcache => HwClusterKind::Vcache(ccd.ccd_id),
                _ => HwClusterKind::Standard(ccd.ccd_id),
            };
            return (allowed, total, kind);
        }
    }
    // Check if mask spans multiple clusters (mixed) vs a subset of one cluster (custom).
    let touched_clusters = topo
        .ccds
        .iter()
        .filter(|c| c.mask != 0 && (effective & c.mask) != 0)
        .count();
    if touched_clusters > 1 {
        (allowed, total, HwClusterKind::Mixed)
    } else {
        (allowed, total, HwClusterKind::Custom)
    }
}

/// Pre-formatted display strings updated only on generation ticks (the other readouts glide in render).
struct CpuFormatted {
    clock_mhz: SharedString,
    vcache_tag: SharedString,
}

impl Default for CpuFormatted {
    fn default() -> Self {
        Self {
            clock_mhz: "—".into(),
            vcache_tag: "—".into(),
        }
    }
}

pub struct HwCpuView {
    rt: Arc<CoreRuntime>,
    topo: CpuTopology,
    overview: Overview,
    active: bool,
    dirty_on_activate: bool,
    sub_view: usize, // 0 = Matrix & Groups, 1 = Process Assignment
    group_switch_seq: u64,

    metrics: Arc<Metrics>,
    sensors: Arc<SensorSample>,
    last_metrics_gen: u64,
    last_sensors_gen: u64,
    last_proc_gen: u64,
    formatted: CpuFormatted,

    groups: GroupsState,
    opt_enabled: bool,
    opt_on_startup: bool,
    resetting_affinity: bool,
    applying_affinity: bool,
    ccd_notice_visible: bool,

    // Group inspector / rename / JSON import / virtualized bound process rules
    rename_input: Entity<InputState>,
    editing_rename: bool,
    import_open: bool,
    import_input: Entity<InputState>,
    confirm_delete_group: motion::Lingering<(String, String)>,
    /// Bumped on every group deletion: the group bands re-mount through a parent swap (G3 remove).
    groups_epoch: u64,
    last_removed_rule: Option<(String, String)>,
    /// Bumped on every rule removal so the undo banner replays its entrance; `undo_text` outlives
    /// `last_removed_rule` so the banner can fade out after Undo / dismiss.
    undo_seq: u64,
    undo_text: SharedString,
    feedback: Option<(SharedString, bool)>,
    /// Bumped by `set_feedback` so every completion message replays the banner entrance.
    feedback_seq: u64,
    stage_panel: Entity<panels::Panel>,
    details_panel: Entity<panels::Panel>,
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
    matrix: matrix::Matrix,
    matrix_lang: Lang,
    die_readings: Vec<(u32, f32)>,
    rule_filter_input: Entity<InputState>,
    rule_filter_query: String,
    rule_scope: RuleScope,
    live_proc_counts: HashMap<String, u32>,
    bound_rule_rows: Vec<BoundRuleRow>,
    bound_rule_sizes: Rc<Vec<Size<Pixels>>>,
    bound_active_count: usize,
    /// Running-rule count per group (`groups.groups` order), rebuilt with the bound-rule rows.
    group_active_counts: Vec<usize>,
    /// Bumped by user filter / scope / clear / remove / undo: the rule list re-enters through a swap.
    rules_epoch: u64,
    rule_scroll: VirtualListScrollHandle,

    // Process assignment (sub_view == 1)
    search_input: Entity<InputState>,
    search_query: String,
    only_in_group: bool,
    sort_key: CoreSortKey,
    sort_desc: bool,
    selected_exes: HashSet<String>,
    /// Exes with an affinity apply / restore in flight on the worker (G3 busy).
    // ponytail: a set, so overlapping jobs for one exe clear on the first answer; count per exe if that shows.
    affinity_busy: HashSet<String>,
    batch_picker_open: bool,
    proc_ctx_menu: motion::Lingering<ProcContextMenu>,
    procs_cached: Arc<Vec<ProcInfo>>,
    filtered_rows: Vec<ExeProcRow>,
    /// Panel code figures over `filtered_rows`, rebuilt with them: pinned exes and used threads.
    proc_pinned_count: usize,
    proc_used_hw: f32,
    /// Bumped by user search / In-Group / target changes: the process list re-enters through a swap.
    list_epoch: u64,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    list_scroll: VirtualListScrollHandle,
    pending_kill: motion::Lingering<(u32, String)>,

    _poll_task: Task<()>,
    /// Wakes the poller parked while the chamber is not shown (`set_active`).
    wake_poll: async_channel::Sender<()>,
    _event_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HwCpuView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let topo = rt.app_state().topo.clone();
        let overview = rt.overview();
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();

        // Seed default built-in groups cleanly on first launch.
        let mut groups = rt.groups();
        if !groups.seeded && groups.groups.is_empty() {
            let full_mask = full_cpu_mask(topo.logical_count);
            let game_mask = topo
                .ccds
                .iter()
                .find(|c| c.is_vcache || c.kind == "pcore")
                .or_else(|| topo.ccds.first())
                .map(|c| c.mask)
                .filter(|&m| m != 0)
                .unwrap_or(full_mask);
            let seeded = vec![
                GroupRule {
                    id: "builtin-games".into(),
                    name: tf(lang, "游戏", "Games").into(),
                    hue: 165.0,
                    mask: game_mask,
                    priority: Some(PRIORITY_HIGH),
                    patterns: Vec::new(),
                    builtin: Some(true),
                },
                GroupRule {
                    id: "builtin-all".into(),
                    name: tf(lang, "全核", "All Cores").into(),
                    hue: 220.0,
                    mask: full_mask,
                    priority: None,
                    patterns: Vec::new(),
                    builtin: Some(true),
                },
            ];
            rt.update_groups(|g| {
                g.groups = seeded;
                g.selected_id = Some("builtin-games".into());
                g.seeded = true;
            });
            groups = rt.groups();
        } else if groups.selected_id.is_none() {
            if let Some(first) = groups.groups.first() {
                groups.selected_id = Some(first.id.clone());
            }
        }

        let opt_enabled = rt.optimization_enabled();
        let opt_on_startup = rt.ui_prefs().optimize_on_startup;
        let ccd_notice_visible = !rt.settings().ccd_notice_seen;

        if groups.groups.iter().any(|g| !g.patterns.is_empty())
            && !corepilot_core::ui_visibility::ui_occluded()
        {
            sampler::touch_proc_demand(&rt.app_state());
        }

        // Read generations first: a concurrent publication then causes at most one extra refresh.
        let last_metrics_gen = sampler::metrics_generation();
        let last_sensors_gen = sampler::sensors_generation();
        let metrics = sampler::metrics_snapshot();
        let sensors = sampler::sensors_snapshot();
        let last_proc_gen = sampler::proc_generation();
        let procs_cached = sampler::proc_snapshot_cached();

        let rename_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tf(lang, "输入分组名称", "Group name")));
        let import_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tf(lang, "粘贴导出的分组 JSON...", "Paste exported groups JSON..."))
        });
        let rule_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tf(lang, "筛选已绑定进程…", "Filter bound rules…"))
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tf(lang, "搜索进程名 / 描述 / PID...", "Search process / desc / PID..."))
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(&rule_filter_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let next = state.read(cx).value().to_string();
                if next != this.rule_filter_query {
                    this.rule_filter_query = next;
                    this.rule_scroll.set_offset(point(px(0.), px(0.)));
                    this.rules_epoch = this.rules_epoch.wrapping_add(1);
                    this.rebuild_bound_rule_rows();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&search_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let next = state.read(cx).value().to_string();
                if next != this.search_query {
                    this.search_query = next;
                    this.list_epoch = this.list_epoch.wrapping_add(1);
                    this.rebuild_proc_rows();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&rename_input, window, |this, _state, ev, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.commit_rename(window, cx);
            }
        }));

        // Telemetry generation poller (owned by entity -> cancelled on drop / tab switch).
        // Strictly gated on `!ui_visibility::ui_occluded()` so leaving Hardware Bay open
        // behind a fullscreen game causes ZERO background process walks!
        // While the chamber is not shown it parks on `wake_rx` at 0 wakeups (`set_active`).
        let rt_poll = Arc::clone(&rt);
        let (wake_poll, wake_rx) = async_channel::bounded::<()>(1);
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                match this.read_with(cx, |view, _| view.active) {
                    Ok(true) => {}
                    Ok(false) => {
                        if wake_rx.recv().await.is_err() {
                            break;
                        }
                        continue;
                    }
                    Err(_) => break,
                }
                if corepilot_core::ui_visibility::ui_occluded() {
                    continue;
                }
                let keep_going = this
                    .update(cx, |view, cx| {
                        if !view.active {
                            return;
                        }
                        let mut dirty = false;
                        let mg = sampler::metrics_generation();
                        let sg = sampler::sensors_generation();
                        if mg != view.last_metrics_gen {
                            view.last_metrics_gen = mg;
                            view.metrics = sampler::metrics_snapshot();
                            dirty = true;
                        }
                        if sg != view.last_sensors_gen {
                            view.last_sensors_gen = sg;
                            view.sensors = sampler::sensors_snapshot();
                            view.refresh_formatted(cx);
                            dirty = true;
                        }
                        let need_procs = view.sub_view == 1
                            || view.groups.groups.iter().any(|g| !g.patterns.is_empty());
                        if need_procs {
                            sampler::touch_proc_demand(&rt_poll.app_state());
                            let pg = sampler::proc_generation();
                            if pg != view.last_proc_gen {
                                view.last_proc_gen = pg;
                                let next = sampler::proc_snapshot_cached();
                                // Rule badges depend only on executable names and eligibility.
                                // CPU, memory and PID churn alone do not change the running counts.
                                let census_changed = !same_executables(&view.procs_cached, &next);
                                view.procs_cached = next;
                                if census_changed {
                                    view.rebuild_live_proc_counts();
                                    view.rebuild_bound_rule_rows();
                                    dirty = true;
                                }
                                if view.sub_view == 1 {
                                    view.rebuild_proc_rows();
                                    dirty = true;
                                }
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
            }
        });

        // CoreEvent listener for external group/UI mutations.
        let mut rx = rt.subscribe_events();
        let event_task = cx.spawn(async move |this, cx| {
            loop {
                match rx.recv().await {
                    Ok(CoreEvent::StoreChanged(StoreSection::Groups | StoreSection::Ui)) => {
                        let ok = this
                            .update(cx, |view, cx| {
                                let groups = view.rt.groups();
                                let opt_enabled = view.rt.optimization_enabled();
                                let opt_on_startup = view.rt.ui_prefs().optimize_on_startup;
                                // Echo of this view's own write: the handler already rebuilt and notified.
                                if groups == view.groups
                                    && opt_enabled == view.opt_enabled
                                    && opt_on_startup == view.opt_on_startup
                                {
                                    return;
                                }
                                view.groups = groups;
                                view.opt_enabled = opt_enabled;
                                view.opt_on_startup = opt_on_startup;
                                if !view.active {
                                    view.dirty_on_activate = true;
                                    return;
                                }
                                view.rebuild_bound_rule_rows();
                                if view.sub_view == 1 {
                                    view.rebuild_proc_rows();
                                }
                                cx.notify();
                            })
                            .is_ok();
                        if !ok {
                            break;
                        }
                    }
                    Ok(CoreEvent::AffinityRestored { restored, failed }) => {
                        let ok = this
                            .update(cx, |view, cx| {
                                let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
                                if failed > 0 {
                                    view.set_feedback((
                                        format!(
                                            "{} ({restored} OK / {failed} ERR)",
                                            tf(
                                                lang,
                                                "已停止核心调度，部分进程已还原为全核",
                                                "Scheduler stopped · partially restored to all cores",
                                            )
                                        )
                                        .into(),
                                        false,
                                    ));
                                } else if restored > 0 {
                                    view.set_feedback((
                                        format!(
                                            "{} ({restored} PID)",
                                            tf(
                                                lang,
                                                "已停止核心调度，并还原已调度进程为全核",
                                                "Scheduler stopped · restored managed PIDs to all cores",
                                            )
                                        )
                                        .into(),
                                        true,
                                    ));
                                }
                                if !view.active {
                                    view.dirty_on_activate = true;
                                    return;
                                }
                                if view.sub_view == 1
                                    && !corepilot_core::ui_visibility::ui_occluded()
                                {
                                    sampler::touch_proc_demand(&view.rt.app_state());
                                }
                                cx.notify();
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

        let matrix_lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let matrix = matrix::Matrix::new(&topo, matrix_lang);
        let owner = cx.entity();
        let stage_panel = cx.new(|cx| panels::Panel::new(&owner, panels::Kind::Stage(None), cx));
        let details_panel = cx.new(|cx| panels::Panel::new(&owner, panels::Kind::Details, cx));
        let mut view = Self {
            rt,
            topo,
            overview,
            active: true,
            dirty_on_activate: false,
            sub_view: 0,
            group_switch_seq: 0,
            metrics,
            sensors,
            last_metrics_gen,
            last_sensors_gen,
            last_proc_gen,
            formatted: CpuFormatted::default(),
            groups,
            opt_enabled,
            opt_on_startup,
            resetting_affinity: false,
            applying_affinity: false,
            ccd_notice_visible,
            rename_input,
            editing_rename: false,
            import_open: false,
            import_input,
            confirm_delete_group: motion::Lingering::new(),
            groups_epoch: 0,
            last_removed_rule: None,
            undo_seq: 0,
            undo_text: SharedString::default(),
            feedback: None,
            feedback_seq: 0,
            stage_panel,
            details_panel,
            stage_bounds: Rc::new(Cell::new(Bounds::default())),
            matrix,
            matrix_lang,
            die_readings: Vec::new(),
            rule_filter_input,
            rule_filter_query: String::new(),
            rule_scope: RuleScope::All,
            live_proc_counts: HashMap::new(),
            bound_rule_rows: Vec::new(),
            bound_rule_sizes: Rc::new(Vec::new()),
            bound_active_count: 0,
            group_active_counts: Vec::new(),
            rules_epoch: 0,
            rule_scroll: VirtualListScrollHandle::new(),
            search_input,
            search_query: String::new(),
            only_in_group: false,
            sort_key: CoreSortKey::Cpu,
            sort_desc: true,
            selected_exes: HashSet::new(),
            affinity_busy: HashSet::new(),
            batch_picker_open: false,
            proc_ctx_menu: motion::Lingering::new(),
            procs_cached,
            filtered_rows: Vec::new(),
            proc_pinned_count: 0,
            proc_used_hw: 0.0,
            list_epoch: 0,
            row_sizes: Rc::new(Vec::new()),
            list_scroll: VirtualListScrollHandle::new(),
            pending_kill: motion::Lingering::new(),
            _poll_task: poll_task,
            wake_poll,
            _event_task: event_task,
            _subscriptions: subscriptions,
        };
        view.refresh_formatted(cx);
        view.rebuild_live_proc_counts();
        view.rebuild_bound_rule_rows();
        view
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if !active {
            self.stage_panel.update(cx, |panel, cx| panel.hover(None, cx));
        }
        if active {
            // Full channel = a wake is already pending.
            let _ = self.wake_poll.try_send(());
            self.last_metrics_gen = sampler::metrics_generation();
            self.last_sensors_gen = sampler::sensors_generation();
            self.last_proc_gen = 0;
            self.metrics = sampler::metrics_snapshot();
            self.sensors = sampler::sensors_snapshot();
            self.refresh_formatted(cx);
            let was_dirty = std::mem::take(&mut self.dirty_on_activate);
            if self.sub_view == 1 && !corepilot_core::ui_visibility::ui_occluded() {
                sampler::touch_proc_demand(&self.rt.app_state());
                self.procs_cached = sampler::proc_snapshot_cached();
                self.last_proc_gen = sampler::proc_generation();
                self.rebuild_live_proc_counts();
                self.rebuild_proc_rows();
                self.rebuild_bound_rule_rows();
            } else if was_dirty {
                self.rebuild_bound_rule_rows();
                if self.sub_view == 1 {
                    self.rebuild_proc_rows();
                }
            }
            cx.notify();
        }
    }

    pub fn set_sub_view(&mut self, ix: usize, cx: &mut Context<Self>) {
        let clamped = ix.min(1);
        if self.sub_view != clamped {
            self.sub_view = clamped;
            if clamped == 1 {
                sampler::touch_proc_demand(&self.rt.app_state());
                self.procs_cached = sampler::proc_snapshot_cached();
                self.last_proc_gen = sampler::proc_generation();
                self.rebuild_live_proc_counts();
                self.rebuild_proc_rows();
                self.rebuild_bound_rule_rows();
            } else {
                self.rebuild_bound_rule_rows();
            }
            cx.notify();
        }
    }

    pub fn sub_view(&self) -> usize {
        self.sub_view
    }

    /// Shows a completion message (R4#7 / R7#8); the new seq re-keys the banner so it replays.
    fn set_feedback(&mut self, message: (SharedString, bool)) {
        self.feedback = Some(message);
        self.feedback_seq = self.feedback_seq.wrapping_add(1);
    }

    fn refresh_formatted(&mut self, cx: &App) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.die_readings = ccd_temps(&self.sensors.cpu_sensors);
        self.formatted.clock_mhz = match self.sensors.cpu_clock {
            Some(clk) if clk.is_finite() && clk > 0.0 => format!("{clk:.0} MHz").into(),
            _ => "—".into(),
        };
        self.formatted.vcache_tag = if let Some(vccd) = self.topo.vcache_ccd {
            format!(
                "CCD{vccd} {}",
                tf(lang, "3D V-Cache 就绪", "3D V-Cache READY")
            )
            .into()
        } else if self.topo.hybrid {
            tf(lang, "P+E 异构架构", "P+E HYBRID").into()
        } else {
            format!(
                "{} CCD · {}C/{}T",
                self.topo.ccds.len(),
                self.topo.physical_cores,
                self.topo.logical_count
            )
            .into()
        };
    }

    fn selected_group(&self) -> Option<&GroupRule> {
        self.groups
            .selected_id
            .as_deref()
            .and_then(|id| self.groups.groups.iter().find(|g| g.id == id))
            .or_else(|| self.groups.groups.first())
    }

    fn selected_group_id(&self) -> Option<String> {
        self.selected_group().map(|g| g.id.clone())
    }

    fn select_group(&mut self, id: String, cx: &mut Context<Self>) {
        self.editing_rename = false;
        self.last_removed_rule = None;
        self.proc_ctx_menu.set(None);
        let changed = self.selected_group_id().as_deref() != Some(id.as_str());
        self.rt.update_groups(|g| {
            g.selected_id = Some(id.clone());
        });
        self.groups = self.rt.groups();
        if changed {
            self.group_switch_seq = self.group_switch_seq.wrapping_add(1);
        }
        self.rule_scroll.set_offset(point(px(0.), px(0.)));
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        cx.notify();
    }

    fn dismiss_ccd_notice(&mut self, cx: &mut Context<Self>) {
        if self.ccd_notice_visible {
            self.ccd_notice_visible = false;
            self.rt.update_settings(|s| {
                s.ccd_notice_seen = true;
            });
            cx.notify();
        }
    }

    fn update_selected_mask(&mut self, new_mask: u64, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group_id() else {
            return;
        };
        self.rt.update_groups(|g| {
            if let Some(rule) = g.groups.iter_mut().find(|r| r.id == gid) {
                rule.mask = new_mask;
            }
        });
        self.groups = self.rt.groups();
        cx.notify();
    }

    fn toggle_core_bit(&mut self, cpu_id: u32, cx: &mut Context<Self>) {
        if cpu_id >= 64 {
            return;
        }
        let cur = self.selected_group().map(|g| g.mask).unwrap_or(0);
        let bit = 1u64 << cpu_id;
        self.update_selected_mask(cur ^ bit, cx);
    }

    fn create_group(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let used_hues: Vec<f64> = self.groups.groups.iter().map(|g| g.hue).collect();
        let hue = pick_distinct_hue(&used_hues);
        let full = full_cpu_mask(self.topo.logical_count);
        let idx = self.groups.groups.len() + 1;
        let id = format!(
            "group-{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0),
            idx
        );
        let name = format!("{} {idx}", tf(lang, "自定义分组", "Custom Group"));
        self.rt.update_groups(|g| {
            g.groups.push(GroupRule {
                id: id.clone(),
                name,
                hue,
                mask: full,
                priority: None,
                patterns: Vec::new(),
                builtin: None,
            });
            g.selected_id = Some(id);
        });
        self.groups = self.rt.groups();
        self.group_switch_seq = self.group_switch_seq.wrapping_add(1);
        self.last_removed_rule = None;
        self.rule_scroll.set_offset(point(px(0.), px(0.)));
        self.rebuild_bound_rule_rows();
        cx.notify();
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .selected_group()
            .map(|g| g.name.clone())
            .unwrap_or_default();
        self.rename_input.update(cx, |inp, cx| {
            inp.set_value(current, window, cx);
        });
        self.editing_rename = true;
        cx.notify();
    }

    fn commit_rename(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group_id() else {
            self.editing_rename = false;
            return;
        };
        let next = self.rename_input.read(cx).value().trim().to_string();
        if !next.is_empty() {
            self.rt.update_groups(|g| {
                if let Some(rule) = g.groups.iter_mut().find(|r| r.id == gid) {
                    rule.name = next;
                }
            });
            self.groups = self.rt.groups();
        }
        self.editing_rename = false;
        cx.notify();
    }

    fn set_selected_hue(&mut self, hue: f64, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group_id() else {
            return;
        };
        self.rt.update_groups(|g| {
            if let Some(rule) = g.groups.iter_mut().find(|r| r.id == gid) {
                rule.hue = hue;
            }
        });
        self.groups = self.rt.groups();
        cx.notify();
    }

    fn set_selected_priority(&mut self, priority: Option<u32>, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group_id() else {
            return;
        };
        self.rt.update_groups(|g| {
            if let Some(rule) = g.groups.iter_mut().find(|r| r.id == gid) {
                rule.priority = priority;
            }
        });
        self.groups = self.rt.groups();
        cx.notify();
    }

    /// Restores all-cores affinity (and normal priority) on currently running matching PIDs
    /// strictly on a background worker thread so the GPUI foreground thread never blocks.
    fn restore_patterns_affinity(&mut self, patterns: Vec<String>, cx: &mut Context<Self>) {
        let norm_set: HashSet<String> = patterns
            .into_iter()
            .map(|p| p.trim().to_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        if norm_set.is_empty() {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let full = full_cpu_mask(self.topo.logical_count);
        let rt_bg = Arc::clone(&self.rt);
        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<usize>(1);
        let busy: Vec<String> = norm_set.iter().cloned().collect();
        self.affinity_busy.extend(busy.iter().cloned());
        self.rt.spawn_bg(async move {
            let state = rt_bg.app_state();
            let restored = handle
                .spawn_blocking(move || {
                    let Ok(procs) = sampler::proc_snapshot(&state) else {
                        return 0usize;
                    };
                    let mut n = 0usize;
                    for p in procs.iter() {
                        if !p.settable {
                            continue;
                        }
                        if norm_set.contains(&p.name.to_lowercase())
                            && win_util::set_affinity(p.pid, full).is_ok()
                        {
                            let _ = win_util::set_priority(p.pid, PRIORITY_NORMAL);
                            n += 1;
                        }
                    }
                    n
                })
                .await
                .unwrap_or(0);
            let _ = tx.send(restored).await;
        });

        cx.spawn(async move |this, cx| {
            let restored = rx.recv().await.unwrap_or(0);
            let _ = this.update(cx, |view, cx| {
                for name in &busy {
                    view.affinity_busy.remove(name);
                }
                if restored > 0 {
                    view.set_feedback((
                        format!(
                            "{} ({restored} PID)",
                            tf(lang, "已移除规则并恢复为全核", "Rule removed · restored to all cores")
                        )
                        .into(),
                        true,
                    ));
                    if view.sub_view == 1 {
                        sampler::touch_proc_demand(&view.rt.app_state());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_group_confirmed(&mut self, gid: String, cx: &mut Context<Self>) {
        let removed_patterns: Vec<String> = self
            .groups
            .groups
            .iter()
            .find(|r| r.id == gid && r.builtin != Some(true))
            .map(|r| r.patterns.clone())
            .unwrap_or_default();
        self.rt.update_groups(|g| {
            g.groups.retain(|r| r.id != gid || r.builtin == Some(true));
            if g.selected_id.as_deref() == Some(gid.as_str()) {
                g.selected_id = g.groups.first().map(|r| r.id.clone());
            }
        });
        self.groups = self.rt.groups();
        self.group_switch_seq = self.group_switch_seq.wrapping_add(1);
        self.groups_epoch = self.groups_epoch.wrapping_add(1);
        self.confirm_delete_group.set(None);
        self.last_removed_rule = None;
        self.rule_scroll.set_offset(point(px(0.), px(0.)));
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        if !removed_patterns.is_empty() {
            self.restore_patterns_affinity(removed_patterns, cx);
        }
        cx.notify();
    }

    fn export_groups_json(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        match serde_json::to_string_pretty(&self.groups.groups) {
            Ok(json) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.set_feedback((
                    tf(
                        lang,
                        "已复制分组配置 JSON 到剪贴板",
                        "Groups JSON copied to clipboard",
                    )
                    .into(),
                    true,
                ));
            }
            Err(e) => {
                self.set_feedback((format!("Export failed: {e}").into(), false));
            }
        }
        cx.notify();
    }

    fn open_import_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
            if clip.trim_start().starts_with('[') || clip.trim_start().starts_with('{') {
                self.import_input.update(cx, |inp, cx| {
                    inp.set_value(clip, window, cx);
                });
            }
        }
        self.import_open = !self.import_open;
        cx.notify();
    }

    fn commit_import_json(&mut self, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let raw = self.import_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            self.set_feedback((
                tf(lang, "JSON 内容为空", "JSON payload is empty").into(),
                false,
            ));
            cx.notify();
            return;
        }
        let parsed: Result<Vec<GroupRule>, _> = serde_json::from_str(&raw).or_else(|_| {
            serde_json::from_str::<GroupsState>(&raw).map(|s| s.groups)
        });
        match parsed {
            Ok(imported) if !imported.is_empty() => {
                let count = imported.len();
                self.rt.update_groups(|g| {
                    for mut rule in imported {
                        if rule.id.trim().is_empty() {
                            continue;
                        }
                        rule.patterns = rule
                            .patterns
                            .into_iter()
                            .map(|p| p.trim().to_lowercase())
                            .filter(|p| !p.is_empty())
                            .collect();
                        if let Some(existing) = g.groups.iter_mut().find(|r| r.id == rule.id) {
                            existing.name = rule.name;
                            existing.mask = rule.mask;
                            existing.priority = rule.priority;
                            existing.hue = rule.hue;
                            existing.patterns = rule.patterns;
                        } else {
                            g.groups.push(rule);
                        }
                    }
                    if g.selected_id.is_none() {
                        g.selected_id = g.groups.first().map(|r| r.id.clone());
                    }
                });
                self.groups = self.rt.groups();
                self.import_open = false;
                self.set_feedback((
                    format!(
                        "{} ({count})",
                        tf(lang, "已导入分组规则", "Imported group rules")
                    )
                    .into(),
                    true,
                ));
                self.rebuild_bound_rule_rows();
                if self.sub_view == 1 {
                    self.rebuild_proc_rows();
                }
            }
            Ok(_) => {
                self.set_feedback((
                    tf(lang, "未发现有效分组条目", "No group entries found").into(),
                    false,
                ));
            }
            Err(e) => {
                self.set_feedback((
                    format!("{}: {e}", tf(lang, "JSON 解析失败", "Invalid JSON")).into(),
                    false,
                ));
            }
        }
        cx.notify();
    }

    fn toggle_pattern_in_selected(&mut self, exe_lc: String, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group_id() else {
            return;
        };
        let norm = exe_lc.trim().to_lowercase();
        if norm.is_empty() {
            return;
        }
        let mut added_mask_prio: Option<(u64, Option<u32>)> = None;
        let mut removed_from_selected = false;
        let mut blocked_protected = false;
        let full = full_cpu_mask(self.topo.logical_count);
        self.rt.update_groups(|g| {
            let already_in_selected = g
                .groups
                .iter()
                .find(|r| r.id == gid)
                .is_some_and(|r| r.patterns.iter().any(|p| p == &norm));
            if !already_in_selected
                && corepilot_core::process::is_scheduling_protected_name(&norm)
            {
                blocked_protected = true;
                return;
            }
            for r in &mut g.groups {
                r.patterns.retain(|p| p != &norm);
            }
            if already_in_selected {
                removed_from_selected = true;
            } else if let Some(target) = g.groups.iter_mut().find(|r| r.id == gid) {
                target.patterns.push(norm.clone());
                let m = if target.mask == 0 { full } else { target.mask };
                added_mask_prio = Some((m, target.priority));
            }
        });
        if blocked_protected {
            let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
            self.set_feedback((
                format!(
                    "{}: {norm}",
                    tf(
                        lang,
                        "已阻止添加受保护的系统/驱动进程",
                        "Blocked protected system/driver process"
                    )
                )
                .into(),
                false,
            ));
            cx.notify();
            return;
        }
        self.groups = self.rt.groups();
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        if removed_from_selected {
            self.restore_patterns_affinity(vec![norm], cx);
        } else if let Some((mask, prio)) = added_mask_prio {
            // Only apply affinity immediately to running PIDs when core scheduling is enabled.
            // When the master scheduler is OFF, toggling rules strictly persists the rule list.
            if self.opt_enabled {
                let targets: Vec<(u32, String)> = self
                    .procs_cached
                    .iter()
                    .filter(|p| p.settable && p.name.eq_ignore_ascii_case(&norm))
                    .map(|p| (p.pid, p.name.to_lowercase()))
                    .collect();
                if !targets.is_empty() {
                    self.apply_affinity_pids(targets, mask, prio, cx);
                }
            } else {
                let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
                self.set_feedback((
                    tf(
                        lang,
                        "已保存规则（核心调度未启用，未修改运行中进程）",
                        "Rule saved (scheduler off — running processes unchanged)",
                    )
                    .into(),
                    true,
                ));
            }
        }
        cx.notify();
    }

    fn assign_exes_to_group(&mut self, gid: String, exes: Vec<String>, cx: &mut Context<Self>) {
        let norm_exes: Vec<String> = exes
            .into_iter()
            .map(|e| e.trim().to_lowercase())
            .filter(|e| {
                !e.is_empty() && !corepilot_core::process::is_scheduling_protected_name(e)
            })
            .collect();
        if norm_exes.is_empty() {
            let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
            self.set_feedback((
                tf(
                    lang,
                    "所选均为受保护的系统/驱动进程，已跳过",
                    "Selected processes are protected system/driver processes",
                )
                .into(),
                false,
            ));
            cx.notify();
            return;
        }
        let norm_set: HashSet<String> = norm_exes.iter().cloned().collect();
        let full = full_cpu_mask(self.topo.logical_count);
        let mut target_info: Option<(u64, Option<u32>, String)> = None;
        self.rt.update_groups(|g| {
            for r in &mut g.groups {
                r.patterns.retain(|p| !norm_set.contains(&p.to_lowercase()));
            }
            if let Some(target) = g.groups.iter_mut().find(|r| r.id == gid) {
                for exe in &norm_exes {
                    if !target.patterns.iter().any(|p| p.eq_ignore_ascii_case(exe)) {
                        target.patterns.push(exe.clone());
                    }
                }
                let m = if target.mask == 0 { full } else { target.mask };
                target_info = Some((m, target.priority, target.name.clone()));
            }
        });
        self.groups = self.rt.groups();
        self.selected_exes.clear();
        self.batch_picker_open = false;
        self.proc_ctx_menu.set(None);
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        if let Some((mask, prio, gname)) = target_info {
            let n = norm_exes.len();
            if self.opt_enabled {
                let targets: Vec<(u32, String)> = self
                    .procs_cached
                    .iter()
                    .filter(|p| p.settable && norm_set.contains(&p.name.to_lowercase()))
                    .map(|p| (p.pid, p.name.to_lowercase()))
                    .collect();
                if !targets.is_empty() {
                    self.apply_affinity_pids(targets, mask, prio, cx);
                } else {
                    self.set_feedback((
                        format!(
                            "{} 「{gname}」 ({n})",
                            tf(lang, "已分配至分组", "Assigned to group")
                        )
                        .into(),
                        true,
                    ));
                }
            } else {
                self.set_feedback((
                    format!(
                        "{} 「{gname}」 ({n})",
                        tf(lang, "已保存至分组（调度未启用）", "Saved to group (scheduler off)")
                    )
                    .into(),
                    true,
                ));
            }
        }
        cx.notify();
    }

    fn remove_exes_from_groups(
        &mut self,
        exes: Vec<String>,
        specific_gid: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let norm_exes: Vec<String> = exes
            .into_iter()
            .map(|e| e.trim().to_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        if norm_exes.is_empty() {
            return;
        }
        let norm_set: HashSet<String> = norm_exes.iter().cloned().collect();
        let mut removed_any = false;
        self.rt.update_groups(|g| {
            for r in &mut g.groups {
                if specific_gid.as_deref().is_some_and(|id| id != r.id) {
                    continue;
                }
                let before = r.patterns.len();
                r.patterns.retain(|p| !norm_set.contains(&p.to_lowercase()));
                if r.patterns.len() != before {
                    removed_any = true;
                }
            }
        });
        self.groups = self.rt.groups();
        self.selected_exes.clear();
        self.batch_picker_open = false;
        self.proc_ctx_menu.set(None);
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        if removed_any {
            self.restore_patterns_affinity(norm_exes, cx);
        } else {
            let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
            self.set_feedback((
                tf(lang, "所选进程均未绑定任何分组", "Selected processes were not in any group")
                    .into(),
                false,
            ));
        }
        cx.notify();
    }

    fn remove_pattern_from_selected(&mut self, pattern: String, cx: &mut Context<Self>) {
        let Some(gid) = self.selected_group_id() else {
            return;
        };
        let mut removed = false;
        self.rt.update_groups(|g| {
            if let Some(rule) = g.groups.iter_mut().find(|r| r.id == gid) {
                let before = rule.patterns.len();
                rule.patterns.retain(|p| !p.eq_ignore_ascii_case(&pattern));
                removed = rule.patterns.len() != before;
            }
        });
        if removed {
            self.undo_seq = self.undo_seq.wrapping_add(1);
            self.undo_text = pattern.clone().into();
            self.rules_epoch = self.rules_epoch.wrapping_add(1);
            self.last_removed_rule = Some((gid, pattern.clone()));
            self.restore_patterns_affinity(vec![pattern], cx);
        }
        self.groups = self.rt.groups();
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        cx.notify();
    }

    fn toggle_sort(&mut self, key: CoreSortKey, cx: &mut Context<Self>) {
        if self.sort_key == key {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort_key = key;
            self.sort_desc = !matches!(key, CoreSortKey::Name | CoreSortKey::Group);
        }
        self.rebuild_proc_rows();
        cx.notify();
    }

    fn toggle_select_exe(&mut self, exe_lc: String, cx: &mut Context<Self>) {
        if !self.selected_exes.remove(&exe_lc) {
            self.selected_exes.insert(exe_lc);
        }
        if self.selected_exes.is_empty() {
            self.batch_picker_open = false;
        }
        cx.notify();
    }

    fn toggle_select_all(&mut self, cx: &mut Context<Self>) {
        let visible_keys: Vec<String> = self
            .filtered_rows
            .iter()
            .map(|r| r.name_lc.clone())
            .collect();
        let all_selected = !visible_keys.is_empty()
            && visible_keys.iter().all(|k| self.selected_exes.contains(k));
        if all_selected {
            self.selected_exes.clear();
            self.batch_picker_open = false;
        } else {
            self.selected_exes.extend(visible_keys);
        }
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected_exes.clear();
        self.batch_picker_open = false;
        cx.notify();
    }

    fn copy_text(&mut self, text: String, label_zh: &'static str, label_en: &'static str, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.proc_ctx_menu.set(None);
        self.set_feedback((tf(lang, label_zh, label_en).into(), true));
        cx.notify();
    }

    fn reveal_exe_path(&mut self, path: String, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.proc_ctx_menu.set(None);
        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        self.rt.spawn_bg(async move {
            let res = win_util::reveal_in_explorer(path)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(res).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(err)) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.set_feedback((
                        format!("{}: {err}", tf(lang, "定位文件失败", "Reveal failed")).into(),
                        false,
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn open_proc_ctx_menu(&mut self, row: &ExeProcRow, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.proc_ctx_menu.set(Some(ProcContextMenu {
            pos,
            name: row.name.clone(),
            name_lc: row.name_lc.clone(),
            primary_pid: row.pids.first().copied(),
            exe_path: row.exe_path.clone(),
            assigned_group_id: row.assigned_group_id.clone(),
            assigned_group_name: row.assigned_group_name.clone(),
            running: row.running,
        }));
        cx.notify();
    }

    fn undo_last_removed_rule(&mut self, cx: &mut Context<Self>) {
        let Some((gid, pattern)) = self.last_removed_rule.take() else {
            return;
        };
        let norm = pattern.trim().to_lowercase();
        if norm.is_empty() {
            cx.notify();
            return;
        }
        self.rt.update_groups(|g| {
            if let Some(rule) = g.groups.iter_mut().find(|r| r.id == gid) {
                if !rule.patterns.iter().any(|p| p.eq_ignore_ascii_case(&norm)) {
                    rule.patterns.push(norm.clone());
                }
            }
        });
        self.rules_epoch = self.rules_epoch.wrapping_add(1);
        self.groups = self.rt.groups();
        self.rebuild_bound_rule_rows();
        if self.sub_view == 1 {
            self.rebuild_proc_rows();
        }
        cx.notify();
    }

    fn clear_rule_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rule_filter_query.clear();
        self.rule_scope = RuleScope::All;
        self.rule_filter_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        self.rule_scroll.set_offset(point(px(0.), px(0.)));
        self.rules_epoch = self.rules_epoch.wrapping_add(1);
        self.rebuild_bound_rule_rows();
        cx.notify();
    }

    fn apply_selected_group_now(&mut self, cx: &mut Context<Self>) {
        if self.applying_affinity {
            return;
        }
        let Some(group) = self.selected_group().cloned() else {
            return;
        };
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        if group.patterns.is_empty() {
            self.set_feedback((
                tf(lang, "当前分组暂无进程规则", "No process rules in this group").into(),
                false,
            ));
            cx.notify();
            return;
        }
        self.applying_affinity = true;
        cx.notify();
        let full = full_cpu_mask(self.topo.logical_count);
        let mask = if group.mask == 0 { full } else { group.mask };
        let prio = group.priority;
        let patterns: HashSet<String> = group
            .patterns
            .into_iter()
            .map(|p| p.to_lowercase())
            .collect();
        let rt_bg = Arc::clone(&self.rt);
        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<(usize, usize)>(1);
        self.rt.spawn_bg(async move {
            let state = rt_bg.app_state();
            let rt_rec = Arc::clone(&rt_bg);
            let res = handle
                .spawn_blocking(move || {
                    let Ok(procs) = sampler::proc_snapshot(&state) else {
                        return (0usize, 0usize);
                    };
                    let mut ok_n = 0usize;
                    let mut fail_n = 0usize;
                    for p in procs.iter() {
                        if !p.settable
                            || corepilot_core::process::is_scheduling_protected_name(&p.name)
                        {
                            continue;
                        }
                        let name_lc = p.name.to_lowercase();
                        if patterns.contains(&name_lc) {
                            match win_util::set_affinity(p.pid, mask) {
                                Ok(()) => {
                                    let changed_prio = match prio {
                                        Some(pr) => win_util::set_priority(p.pid, pr).is_ok(),
                                        None => false,
                                    };
                                    rt_rec.record_managed_affinity(p.pid, name_lc, changed_prio);
                                    ok_n += 1;
                                }
                                Err(_) => fail_n += 1,
                            }
                        }
                    }
                    (ok_n, fail_n)
                })
                .await
                .unwrap_or((0, 0));
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            let received = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                view.applying_affinity = false;
                if let Ok((ok_n, fail_n)) = received {
                    let msg = if fail_n == 0 {
                        format!(
                            "{}: {ok_n} PID",
                            tf(lang, "已应用亲和性掩码", "Applied affinity mask")
                        )
                    } else {
                        format!(
                            "{}: {ok_n} OK / {fail_n} ERR",
                            tf(lang, "部分应用成功", "Partially applied")
                        )
                    };
                    view.set_feedback((msg.into(), fail_n == 0));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_affinity_pids(
        &mut self,
        targets: Vec<(u32, String)>,
        mask: u64,
        prio: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let rt_bg = Arc::clone(&self.rt);
        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<Result<usize, String>>(1);
        // G3: the row / batch buttons of these exes show busy until the worker answers.
        let busy: Vec<String> = targets.iter().map(|(_, name_lc)| name_lc.clone()).collect();
        self.affinity_busy.extend(busy.iter().cloned());
        self.rt.spawn_bg(async move {
            let res = handle
                .spawn_blocking(move || {
                    let mut applied = 0usize;
                    let mut last_err = None;
                    for (pid, name_lc) in targets {
                        match win_util::set_affinity(pid, mask) {
                            Ok(()) => {
                                let changed_prio = match prio {
                                    Some(pr) => win_util::set_priority(pid, pr).is_ok(),
                                    None => false,
                                };
                                rt_bg.record_managed_affinity(pid, name_lc, changed_prio);
                                applied += 1;
                            }
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    if applied > 0 {
                        Ok(applied)
                    } else {
                        Err(last_err.unwrap_or_else(|| "no matching PID".into()))
                    }
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            let res = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                for name in &busy {
                    view.affinity_busy.remove(name);
                }
                match res {
                    Ok(Ok(n)) => {
                        view.set_feedback((
                            format!(
                                "{} ({n} PID)",
                                tf(lang, "已立即应用核心掩码", "Affinity applied")
                            )
                            .into(),
                            true,
                        ));
                    }
                    Ok(Err(err)) => {
                        view.set_feedback((
                            format!("{}: {err}", tf(lang, "应用失败", "Apply failed")).into(),
                            false,
                        ));
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_all_affinities_now(&mut self, cx: &mut Context<Self>) {
        if self.resetting_affinity {
            return;
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.resetting_affinity = true;
        cx.notify();

        let rt_bg = Arc::clone(&self.rt);
        let (tx, rx) =
            async_channel::bounded::<(bool, corepilot_core::affinity::AffinityResetReport)>(1);
        self.rt.spawn_bg(async move {
            let res = rt_bg.reset_all_affinities().await;
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            let received = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                view.resetting_affinity = false;
                view.opt_enabled = view.rt.optimization_enabled();
                match received {
                    Ok((was_enabled, report)) => {
                        let (msg, ok) = if report.failed > 0 {
                            (
                                format!(
                                    "{}: {} OK / {} ERR",
                                    tf(lang, "部分进程恢复为全核", "Partially restored to all cores"),
                                    report.restored,
                                    report.failed
                                ),
                                false,
                            )
                        } else if report.restored > 0 {
                            let prefix = if was_enabled {
                                tf(
                                    lang,
                                    "已暂停调度并将进程恢复为全核",
                                    "Scheduler paused · restored to all cores",
                                )
                            } else {
                                tf(lang, "已恢复所有受限进程为全核", "Restored all restricted PIDs")
                            };
                            (format!("{prefix} ({} PID)", report.restored), true)
                        } else if was_enabled {
                            (
                                tf(
                                    lang,
                                    "已暂停调度（当前进程均已处于全核）",
                                    "Scheduler paused (all accessible PIDs already on all cores)",
                                )
                                .to_string(),
                                true,
                            )
                        } else {
                            (
                                tf(
                                    lang,
                                    "所有可操作进程均已处于全核状态",
                                    "All accessible processes already use all cores",
                                )
                                .to_string(),
                                true,
                            )
                        };
                        view.set_feedback((msg.into(), ok));
                        if view.sub_view == 1 {
                            sampler::touch_proc_demand(&view.rt.app_state());
                        }
                    }
                    Err(_) => {
                        view.set_feedback((
                            tf(lang, "恢复全核操作被中断", "Reset all cores interrupted").into(),
                            false,
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn kill_pid_confirmed(&mut self, pid: u32, name: String, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.pending_kill.set(None);
        let handle = self.rt.tokio_handle();
        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        self.rt.spawn_bg(async move {
            let res = handle
                .spawn_blocking(move || win_util::end_task(pid).map_err(|e| e.to_string()))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            let _ = tx.send(res).await;
        });
        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    match res {
                        Ok(()) => {
                            view.set_feedback((
                                format!(
                                    "{}: {name} ({pid})",
                                    tf(lang, "已结束进程", "Terminated")
                                )
                                .into(),
                                true,
                            ));
                        }
                        Err(err) => {
                            view.set_feedback((
                                format!("{}: {err}", tf(lang, "结束进程失败", "End task failed"))
                                    .into(),
                                false,
                            ));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Rebuilds the virtualized per-exe aggregated settable process table + offline group rules.
    /// Runs ONLY on `proc_generation` change, search edit, sort toggle, or group edit — NEVER inside `render()`.
    fn rebuild_proc_rows(&mut self) {
        let q = self.search_query.trim().to_lowercase();
        let selected_id = self.selected_group_id();
        let full_mask = full_cpu_mask(self.topo.logical_count);

        // O(1) lookup table: lowercase exe pattern -> assigned group reference.
        let mut pat_to_group: HashMap<String, &GroupRule> = HashMap::new();
        for g in &self.groups.groups {
            for pat in &g.patterns {
                pat_to_group.entry(pat.to_lowercase()).or_insert(g);
            }
        }

        // 1. Aggregate running settable processes by lowercase executable name.
        let mut by_exe: HashMap<String, usize> = HashMap::with_capacity(self.procs_cached.len().min(256));
        let mut agg: Vec<ExeProcRow> = Vec::with_capacity(self.procs_cached.len().min(256));

        for p in self.procs_cached.iter() {
            if !p.settable || corepilot_core::process::is_scheduling_protected_name(&p.name) {
                continue;
            }
            let name_lc = p.name.to_lowercase();
            let cpu_v = if p.cpu.is_finite() { p.cpu.max(0.0) } else { 0.0 };
            let gpu_v = if p.gpu.is_finite() { p.gpu.max(0.0) } else { 0.0 };
            let pow_v = if p.power.is_finite() { p.power.max(0.0) } else { 0.0 };
            let mem_mb = p.mem / (1024 * 1024);

            if let Some(&idx) = by_exe.get(&name_lc) {
                let row = &mut agg[idx];
                row.pids.push(p.pid);
                row.cpu += cpu_v;
                row.gpu = (row.gpu + gpu_v).min(100.0);
                row.mem_mb = row.mem_mb.saturating_add(mem_mb);
                row.power_w += pow_v;
                if row.description.is_none() && p.description.is_some() {
                    row.description = p.description.clone();
                }
                if row.exe_path.is_none() && p.exe_path.is_some() {
                    row.exe_path = p.exe_path.clone();
                }
                if p.affinity != 0 {
                    let (a_cnt, a_tot, a_kind) = classify_live_affinity(p.affinity, &self.topo);
                    // Prefer reporting pinned/restricted affinity if any instance is restricted.
                    if row.hw_allowed == 0 || (a_cnt > 0 && a_cnt < row.hw_allowed) {
                        row.hw_allowed = a_cnt;
                        row.hw_total = a_tot;
                        row.hw_cluster = a_kind;
                    }
                }
            } else {
                let grp = pat_to_group.get(&name_lc).copied();
                let in_selected = grp
                    .map(|g| Some(g.id.as_str()) == selected_id.as_deref())
                    .unwrap_or(false);
                let (hw_allowed, hw_total, hw_cluster) = classify_live_affinity(p.affinity, &self.topo);
                let idx = agg.len();
                by_exe.insert(name_lc.clone(), idx);
                agg.push(ExeProcRow {
                    name: p.name.clone(),
                    name_lc,
                    description: p.description.clone(),
                    exe_path: p.exe_path.clone(),
                    pids: vec![p.pid],
                    running: true,
                    hw_allowed,
                    hw_total,
                    hw_cluster,
                    cpu: cpu_v,
                    gpu: gpu_v.min(100.0),
                    mem_mb,
                    power_w: pow_v,
                    assigned_group_id: grp.map(|g| g.id.clone()),
                    assigned_group_name: grp.map(|g| g.name.clone()),
                    in_selected,
                });
            }
        }

        // 2. Append configured offline patterns (running = false) so users can manage stopped rules too.
        for g in &self.groups.groups {
            let is_sel = Some(g.id.as_str()) == selected_id.as_deref();
            if self.only_in_group && !is_sel {
                continue;
            }
            let effective_mask = if g.mask == 0 { full_mask } else { g.mask };
            let (hw_allowed, hw_total, hw_cluster) =
                classify_live_affinity(effective_mask, &self.topo);
            for pat in &g.patterns {
                let pat_lc = pat.to_lowercase();
                if by_exe.contains_key(&pat_lc) {
                    continue;
                }
                let idx = agg.len();
                by_exe.insert(pat_lc.clone(), idx);
                agg.push(ExeProcRow {
                    name: pat.clone(),
                    name_lc: pat_lc,
                    description: None,
                    exe_path: None,
                    pids: Vec::new(),
                    running: false,
                    hw_allowed,
                    hw_total,
                    hw_cluster,
                    cpu: 0.0,
                    gpu: 0.0,
                    mem_mb: 0,
                    power_w: 0.0,
                    assigned_group_id: Some(g.id.clone()),
                    assigned_group_name: Some(g.name.clone()),
                    in_selected: is_sel,
                });
            }
        }

        // 3. Apply "only in current group" + search filters.
        let mut rows: Vec<ExeProcRow> = agg
            .into_iter()
            .filter(|r| {
                if self.only_in_group && !r.in_selected {
                    return false;
                }
                if !q.is_empty() {
                    let name_match = r.name_lc.contains(&q);
                    let desc_match = r
                        .description
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(&q));
                    let grp_match = r
                        .assigned_group_name
                        .as_deref()
                        .is_some_and(|g| g.to_lowercase().contains(&q));
                    let pid_match = r.pids.iter().any(|pid| pid.to_string().contains(&q));
                    if !name_match && !desc_match && !grp_match && !pid_match {
                        return false;
                    }
                }
                true
            })
            .collect();

        // 4. Sort: ALWAYS running processes above stopped/offline rules, then active column sort.
        let sort_key = self.sort_key;
        let sort_desc = self.sort_desc;
        rows.sort_by(|a, b| {
            let run_ord = b.running.cmp(&a.running);
            if run_ord != std::cmp::Ordering::Equal {
                return run_ord;
            }
            let primary = match sort_key {
                CoreSortKey::Name => cmp_ascii_ci(&a.name_lc, &b.name_lc),
                CoreSortKey::Hw => {
                    let ua = (a.cpu.max(0.0) / 100.0) * (a.hw_total.max(1) as f32);
                    let ub = (b.cpu.max(0.0) / 100.0) * (b.hw_total.max(1) as f32);
                    ua.total_cmp(&ub).then_with(|| a.hw_allowed.cmp(&b.hw_allowed))
                }
                CoreSortKey::Cpu => a.cpu.total_cmp(&b.cpu),
                CoreSortKey::Gpu => a.gpu.total_cmp(&b.gpu),
                CoreSortKey::Mem => a.mem_mb.cmp(&b.mem_mb),
                CoreSortKey::Power => a.power_w.total_cmp(&b.power_w),
                CoreSortKey::Group => {
                    let ga = a.assigned_group_name.as_deref().unwrap_or("\u{ffff}");
                    let gb = b.assigned_group_name.as_deref().unwrap_or("\u{ffff}");
                    cmp_ascii_ci(ga, gb)
                }
            };
            let directed = if sort_desc { primary.reverse() } else { primary };
            directed.then_with(|| cmp_ascii_ci(&a.name_lc, &b.name_lc))
        });

        let sizes: Vec<Size<Pixels>> = (0..rows.len())
            .map(|_| size(px(696.), px(PROC_ROW_HEIGHT)))
            .collect();
        (self.proc_pinned_count, self.proc_used_hw) =
            rows.iter().filter(|r| r.running).fold((0, 0.0), |(pinned, used), r| {
                let p = usize::from(r.hw_allowed > 0 && r.hw_allowed < r.hw_total);
                let u = (r.cpu.max(0.0) / 100.0) * (r.hw_total.max(1) as f32);
                (pinned + p, used + u)
            });
        self.filtered_rows = rows;
        self.row_sizes = Rc::new(sizes);
    }

    /// Rebuild counts when the names or the scheduling eligibility in the snapshot change.
    fn rebuild_live_proc_counts(&mut self) {
        self.live_proc_counts.clear();
        for p in self.procs_cached.iter() {
            if p.settable && !corepilot_core::process::is_scheduling_protected_name(&p.name) {
                *self
                    .live_proc_counts
                    .entry(p.name.to_lowercase())
                    .or_insert(0) += 1;
            }
        }
    }

    #[inline]
    fn lookup_running_count(&self, pat: &str) -> u32 {
        if let Some(&cnt) = self.live_proc_counts.get(pat) {
            return cnt;
        }
        let norm = pat.trim().to_lowercase();
        self.live_proc_counts.get(&norm).copied().unwrap_or(0)
    }

    /// Rebuilds the cached, filtered, smart-sorted virtualized bound process rule list.
    /// Runs ONLY on group mutation, filter edit, scope toggle, or `proc_generation` tick — NEVER inside `render()`.
    fn rebuild_bound_rule_rows(&mut self) {
        self.group_active_counts = self.groups.groups.iter().map(|g| self.active_rule_count(g)).collect();
        let Some(sel) = self.selected_group() else {
            self.bound_rule_rows.clear();
            self.bound_rule_sizes = Rc::new(Vec::new());
            self.bound_active_count = 0;
            return;
        };

        let q = self.rule_filter_query.trim().to_lowercase();
        let mut active_total = 0usize;
        let mut rows = Vec::with_capacity(sel.patterns.len());
        // Imported patterns are not de-duplicated: the occurrence number keeps their ids distinct.
        let mut seen: HashMap<&str, u64> = HashMap::new();

        for pat in &sel.patterns {
            let occurrence = seen.entry(pat.as_str()).or_insert(0);
            let nth = *occurrence;
            *occurrence += 1;
            let running_count = self.lookup_running_count(pat);
            if running_count > 0 {
                active_total += 1;
            }
            if self.rule_scope == RuleScope::Active && running_count == 0 {
                continue;
            }
            if !q.is_empty() && !pat.to_lowercase().contains(&q) {
                continue;
            }
            let name = SharedString::from(pat.clone());
            rows.push(BoundRuleRow {
                id: Arc::new(ElementId::NamedInteger(name.clone(), nth)),
                name,
                running_count,
            });
        }

        // Smart Sort: currently running rules FIRST (alphabetical), then standby rules (alphabetical).
        rows.sort_by(|a, b| {
            let a_active = a.running_count > 0;
            let b_active = b.running_count > 0;
            b_active
                .cmp(&a_active)
                .then_with(|| cmp_ascii_ci(a.name.as_ref(), b.name.as_ref()))
        });

        let sizes = vec![size(px(0.), px(BOUND_RULE_ROW_HEIGHT)); rows.len()];
        self.bound_active_count = active_total;
        self.bound_rule_rows = rows;
        self.bound_rule_sizes = Rc::new(sizes);
    }

    fn active_rule_count(&self, group: &GroupRule) -> usize {
        if group.patterns.is_empty() || self.live_proc_counts.is_empty() {
            return 0;
        }
        group
            .patterns
            .iter()
            .filter(|pat| self.lookup_running_count(pat) > 0)
            .count()
    }

    fn handle_die_click(&mut self, die_ix: u8, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let target_ccd = self
            .topo
            .ccds
            .iter()
            .find(|c| c.ccd_id == die_ix as u32)
            .or_else(|| self.topo.ccds.get(die_ix as usize))
            .cloned();
        let ccd_mask = target_ccd.as_ref().map(|c| c.mask).filter(|&m| m != 0);
        let needle = format!("ccd{die_ix}");
        let current_sel_id = self.selected_group_id();

        // First look for an existing affinity group explicitly named CCD0/CCD1 or matching that die mask
        let matching_group = self
            .groups
            .groups
            .iter()
            .find(|g| {
                let by_name = g.name.to_lowercase().contains(&needle);
                let by_mask = ccd_mask.is_some_and(|m| g.mask == m);
                (by_name || by_mask) && current_sel_id.as_deref() != Some(g.id.as_str())
            })
            .map(|g| (g.id.clone(), g.name.clone()));

        if let Some((gid, gname)) = matching_group {
            self.select_group(gid, cx);
            self.set_feedback((
                format!(
                    "{} 「{gname}」 (CCD{die_ix})",
                    tf(lang, "已切换至分组", "Selected group")
                )
                .into(),
                true,
            ));
            cx.notify();
        } else if let Some(mask) = ccd_mask {
            self.update_selected_mask(mask, cx);
            self.set_feedback((
                if die_ix == 0 {
                    tf(lang, "已应用 仅 CCD0 掩码", "Applied CCD0 Only mask")
                } else {
                    tf(lang, "已应用 仅 CCD1 掩码", "Applied CCD1 Only mask")
                }
                .into(),
                true,
            ));
            cx.notify();
        }
    }

    /// The stage keeps telemetry in a fixed-height strip above the model and its core pillars.
    fn render_stage(&self, hovered_die: Option<u8>, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let asset_id = if ef.dark {
            ModelAssetId::CpuDark
        } else {
            ModelAssetId::CpuLight
        };
        let model_img = ModelCacheGlobal::get_or_request(asset_id, window, cx);

        let selected = self.selected_group();
        let selected_mask = selected.map(|g| g.mask).unwrap_or(0);
        let selected_name: SharedString = selected
            .map(|g| SharedString::from(g.name.clone()))
            .unwrap_or_else(|| tf(lang, "未选择", "NONE").into());
        // G3 telemetry tick: pillar heights glide; mask membership recolours over SELECT.
        let slots: Vec<Option<(f32, f32)>> = (0..cpu_meta().core_slots.len())
            .map(|slot_ix| {
                resolve_slot_cpu_id(&self.topo, slot_ix).map(|cpu_id| {
                    let load = self
                        .metrics
                        .per_core
                        .get(cpu_id as usize)
                        .copied()
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.0)
                        .clamp(0.0, 100.0);
                    let in_mask = cpu_id < 64 && (selected_mask & (1u64 << cpu_id)) != 0;
                    (
                        motion::glide(("cpu-pillar", slot_ix), load, window, cx),
                        motion::toward(("cpu-pillar-mask", slot_ix), in_mask, motion::dur::SELECT, window, cx),
                    )
                })
            })
            .collect();

        // Keep the grid visible between the load numeral and three independent instruments.
        // The values never share a baseline with the tall connector on the model.
        let width = f32::from(self.stage_bounds.get().size.width).max(300.);
        let compact = width < 490.;
        let load = self.metrics.cpu_overall;
        let shown = load.is_finite().then(|| {
            motion::glide("cpu-load", load.clamp(0., 100.), window, cx)
        });
        // A constant type size prevents the underline bouncing at full load.
        let digits: SharedString = match shown {
            Some(p) if p >= 99.95 => "100".into(),
            Some(p) => format!("{p:.1}").into(),
            None => "—".into(),
        };
        let numeral = (width * 0.15).min(64.);
        let gauge = v_flex()
            .absolute().left_0().top_0().items_start()
            .child(ef_text(EfText::Label, "CPU LOAD", ef.ink_secondary, cx))
            .child(div().flex().items_baseline().mt(px(6.))
                .child(ef_text(EfText::Numeral, digits, ef.ink, cx).text_size(px(numeral)))
                .when(shown.is_some(), |row| row.child(
                    ef_text(EfText::NumeralUnit, "%", if ef.dark { ef.yellow } else { ef.ink_secondary }, cx)
                        .text_size(px(numeral * 0.34)).ml(px(4.)),
                )))
            .child(div().mt(px(8.)).w(px(56.)).h(px(3.)).bg(ef.yellow));

        let (temp, power) = package_readings(self.sensors.cpu_temp, self.sensors.cpu_power);
        let temp_text = temp.map(|v| format!("{:.1}°C", motion::glide("cpu-temp", v, window, cx)))
            .unwrap_or_else(|| "—".into());
        let power_text = power.map(|v| format!("{:.1} W", motion::glide("cpu-power", v, window, cx)))
            .unwrap_or_else(|| "—".into());
        let stat = |caption: &'static str, value: SharedString, color: Hsla| {
            v_flex().flex_1().min_w_0().gap(px(4.)).border_l_2().border_color(color)
                .pl(px(if compact { 6. } else { 10. }))
                .child(ef_text(EfText::Label, caption, ef.ink_secondary, cx)
                    .text_size(px((width * 0.024).clamp(8., 10.))).truncate())
                .child(ef_text(EfText::StatValue, value, color, cx)
                    .text_size(px((width * 0.036).clamp(11., 18.))).truncate())
        };
        let hot = temp.is_some_and(|v| v >= 85.);
        let temperature = stat("PKG TEMP", temp_text.into(), if hot { ef.danger } else { ef.ink });
        let temperature = if hot {
            motion::flicker(temperature, "cpu-die-hot", 3, 0, cx)
        } else {
            temperature.into_any_element()
        };
        let instruments = h_flex()
            .absolute().top_0().right_0().w(gpui_kit::relative(0.595))
            .child(stat("CLOCK", self.formatted.clock_mhz.clone(), ef.ink))
            .child(temperature)
            .child(stat("PKG PWR", power_text.into(), ef.ink));
        let die_temps = self.die_readings.iter().copied()
            .map(|(die, t)| (die, motion::glide(("cpu-ccd-temp", die as usize), t, window, cx)))
            .collect::<Vec<_>>();

        // MASTER 6.2 hover: the die's accent (reticle and leaders) goes grey → yellow_line over HOVER_COLOR.
        let die_hover = [0u8, 1].map(|d| {
            motion::toward(("cpu-die-hover", d as usize), hovered_die == Some(d), motion::dur::HOVER_COLOR, window, cx)
        });
        let bounds_cell = Rc::clone(&self.stage_bounds);
        // The mask cells size from this width; a changed width re-renders once (no frame loop).
        let used_w = self.stage_bounds.get().size.width;
        let weak = cx.weak_entity();
        let die_hint = hovered_die.map(|d| {
            let is_vcache = self.topo.vcache_ccd == Some(d as u32);
            match (d, is_vcache) {
                (0, true) => tf(
                    lang,
                    "CCD0 · 3D V-Cache 晶片 — 点击应用 CCD0 亲和性",
                    "CCD0 · 3D V-CACHE DIE — CLICK TO SELECT",
                ),
                (0, false) => tf(
                    lang,
                    "CCD0 运算晶片 — 点击应用 CCD0 亲和性",
                    "CCD0 SILICON DIE — CLICK TO SELECT",
                ),
                (_, true) => tf(
                    lang,
                    "CCD1 · 3D V-Cache 晶片 — 点击应用 CCD1 亲和性",
                    "CCD1 · 3D V-CACHE DIE — CLICK TO SELECT",
                ),
                (_, false) => tf(
                    lang,
                    "CCD1 高频晶片 — 点击应用 CCD1 亲和性",
                    "CCD1 FREQUENCY DIE — CLICK TO SELECT",
                ),
            }
        });

        div()
            .id("cpu-3d-silicon-stage")
            .relative()
            .size_full()
            .cursor(if hovered_die.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::default()
            })
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let next = hit_test_cpu_die(this.stage_bounds.get(), ev.position);
                this.stage_panel.update(cx, |panel, cx| panel.hover(next, cx));
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.stage_panel.update(cx, |panel, cx| panel.hover(None, cx));
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if let Some(die_ix) = hit_test_cpu_die(this.stage_bounds.get(), ev.position) {
                        this.handle_die_click(die_ix, cx);
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        bounds_cell.set(bounds);
                        if bounds.size.width != used_w {
                            cx.defer(move |cx| {
                                weak.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    },
                    move |bounds, _, window, _| {
                        paint_cpu_stage(window, bounds, ef, model_img, &slots, die_hover);
                    },
                )
                .size_full(),
            )
            .child(gauge)
            .child(instruments)
            .child(
                v_flex().absolute().top(px(42.)).right_0().items_end().gap(px(5.))
                    .child(h_flex().gap(px(5.))
                        .child(ef_text(EfText::ButtonSm, selected_name, ef.ink, cx)
                            .max_w(px((width * 0.32 - 64.).clamp(32., 98.))).truncate())
                        .child(EfTagPair::new(tf(lang, "已选", "SET"),
                            format!("{}/{}", selected_mask.count_ones(), self.topo.logical_count))))
                    .children(die_temps.iter().map(|(die, t)| {
                        EfTagPair::new(format!("CCD{die}"), format!("{t:.0}°C"))
                    })),
            )
            .when(die_hint.is_none(), |stage| stage.child(
                h_flex().absolute().left_0().right_0().bottom_0().gap(px(6.))
                    .child(h_flex().h(px(22.)).max_w(gpui_kit::relative(0.66)).min_w_0()
                        .child(h_flex().h_full().px(px(8.)).bg(ef.band)
                            .child(ef_text(EfText::Chip, "CPU", ef.on_dark, cx)))
                        .child(h_flex().h_full().px(px(8.)).bg(ef.surface_alt).min_w_0()
                            .child(ef_text(EfText::Counter, self.overview.cpu_name.clone(), ef.ink, cx)
                                .min_w_0().truncate())))
                    .child(div().flex_1())
                    .child(div().size(px(5.)).flex_shrink_0().bg(ef.ok))
                    .child(ef_text(EfText::ButtonSm, self.formatted.vcache_tag.clone(), ef.ink_secondary, cx)
                        .min_w_0().truncate()),
            ))
            .when_some(die_hint, |stage, hint| {
                stage.child(
                    div()
                        .absolute()
                        .bottom(px(6.))
                        .right(px(20.))
                        .child(EfTooltip::new(hint)),
                )
            })
    }

    /// Mask picker (R3): cluster presets + one `EfCells` strip per cluster.
    fn render_mask_picker(&self, cx: &Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let view = cx.weak_entity();
        let selected_mask = self.selected_group().map(|g| g.mask).unwrap_or(0);
        let full_mask = full_cpu_mask(self.topo.logical_count);
        let phys_only_mask: u64 = self
            .topo
            .logical
            .iter()
            .filter(|l| l.smt_sibling.is_none_or(|sib| l.id < sib))
            .fold(0u64, |acc, l| if l.id < 64 { acc | (1u64 << l.id) } else { acc });

        let narrow = f32::from(self.stage_bounds.get().size.width) < 490.;
        let presets = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .children(self.topo.ccds.iter().filter(|c| c.mask != 0).map(|ccd| {
                let mask = ccd.mask;
                let label: SharedString = match ccd.kind.as_str() {
                    "vcache" | "freq" if narrow => format!("{} CCD{}", tf(lang, "仅", "Only"), ccd.ccd_id).into(),
                    "vcache" => format!("{} CCD{} · V-Cache", tf(lang, "仅", "Only"), ccd.ccd_id).into(),
                    "freq" => format!(
                        "{} CCD{} · {}",
                        tf(lang, "仅", "Only"),
                        ccd.ccd_id,
                        tf(lang, "高频", "Freq")
                    )
                    .into(),
                    "pcore" => tf(lang, "仅性能核 (P-Core)", "P-Cores Only").into(),
                    "ecore" => tf(lang, "仅能效核 (E-Core)", "E-Cores Only").into(),
                    _ if ccd.is_vcache => {
                        format!("{} CCD{} · V-Cache", tf(lang, "仅", "Only"), ccd.ccd_id).into()
                    }
                    _ => format!("{} CCD{}", tf(lang, "仅", "Only"), ccd.ccd_id).into(),
                };
                EfButton::new(
                    SharedString::from(format!("cpu-mask-cluster-{}-{}", ccd.kind, ccd.ccd_id)),
                    label,
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .selected(selected_mask == mask)
                .on_click(cx.listener(move |this, _, _, cx| this.update_selected_mask(mask, cx)))
            }))
            .when(self.topo.smt && phys_only_mask != 0, |row| {
                row.child(
                    EfButton::new("cpu-mask-nosmt", tf(lang, "仅物理核", "No SMT"), ButtonKind::Secondary)
                        .size(ButtonSize::Small)
                        .selected(selected_mask == phys_only_mask)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_selected_mask(phys_only_mask, cx);
                        })),
                )
            })
            .child(
                EfButton::new("cpu-mask-all", tf(lang, "全选", "All"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .selected(selected_mask == full_mask)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_selected_mask(full_mask, cx);
                    })),
            )
            .child(
                EfButton::new("cpu-mask-clear", tf(lang, "清空", "Clear"), ButtonKind::Text)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _, _, cx| this.update_selected_mask(0, cx))),
            );

        let clusters = self.topo.ccds.iter().enumerate().map(|(ccd_ix, ccd)| {
            let hue = if ccd.is_vcache || ccd.kind == "vcache" {
                EfHue::VCache
            } else {
                EfHue::Cpu
            };
            let cluster = &self.matrix.clusters[ccd_ix];
            let cpus = cluster.ids.clone();
            let col_w = f32::from(self.stage_bounds.get().size.width);
            let columns = mask_columns(col_w, cpus.len(), cpus.iter().any(|&id| id > 99));
            let cell_w = mask_cell_width(col_w, columns);
            v_flex()
                .gap(px(6.))
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(div().size(px(6.)).bg(ef.hue(hue)))
                        .child(ef_text(EfText::ButtonSm, cluster.prefix.clone(), ef.ink, cx))
                        .child(ef_text(EfText::Caption, cluster.detail.clone(), ef.ink_secondary, cx).min_w_0().truncate())
                        .child(div().flex_1())
                        .child(ef_text(EfText::Counter, format!("{}/{}", (selected_mask & ccd.mask).count_ones(), cpus.len()), ef.ink, cx)),
                )
                .child(
                    EfCells::new(("cpu-cells", ccd_ix), cluster.loads.clone(), hue)
                        .columns(columns)
                        .cell(cell_w, if col_w < 520. { 24. } else { 28. })
                        .labels(cluster.labels.clone())
                        .selected(cluster.selected.clone())
                        .on_click(value_listener(&view, move |this, ix: usize, _, cx| {
                            if let Some(&cpu_id) = cpus.get(ix) {
                                this.toggle_core_bit(cpu_id, cx);
                            }
                        })),
                )
        });

        EfPanel::new()
            .title(tf(lang, "核心亲和性掩码矩阵", "AFFINITY MASK MATRIX"))
            .code(format!("MASK {selected_mask:#X}"))
            .child(presets)
            .children(clusters)
            .into_any_element()
    }

    /// Sub-view 0 (R4–R6): enforcer, CCD notice, group profiles and the selected-group inspector.
    fn render_groups_wing(
        &self,
        view: &WeakEntity<Self>,
        entity: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let import_h = motion::expand("cpu-import", self.import_open, FIELD_H, window, cx);
        let notice_t = motion::leaving(
            "cpu-ccd-notice-presence",
            self.ccd_notice_visible,
            motion::dur::LEAVE,
            window,
            cx,
        );
        // G3: the detail panel swaps Up keyed by the selection. The inspector holds inputs and a
        // virtual list, so only the current key renders (no second copy for the leaving layer).
        let inspector = self.selected_group().map(|grp| {
            let panel = Cell::new(Some(self.render_selected_group_inspector(grp, view, entity, window, cx)));
            let key = self.group_switch_seq;
            // The block wrapper gives the swap's full-size stage the inspector's own height in the scroll column.
            div().w_full().child(motion::swap(
                "cpu-inspector",
                key,
                SwapDir::Up,
                move |k, _, _| if k == key { panel.take() } else { None },
                window,
                cx,
            ))
        });
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let opt_on = self.opt_enabled;

        let enforcer = EfPanel::new()
            .title(tf(lang, "核心调度守护引擎", "AFFINITY ENFORCER"))
            .code(if opt_on {
                tf(lang, "ACTIVE · 运行中", "ACTIVE")
            } else {
                tf(lang, "STANDBY · 未启用", "STANDBY")
            })
            .when_some(self.feedback.clone(), |panel, (msg, ok)| {
                panel.child(
                    EfHazardBanner::new(("cpu-feedback", self.feedback_seq), msg)
                        .tone(if ok { EfTone::Ok } else { EfTone::Danger }),
                )
            })
            .child(
                EfPlate::new(
                    "cpu-enforcer",
                    if opt_on {
                        tf(lang, "调度运行中", "SCHEDULER ACTIVE")
                    } else {
                        tf(lang, "启用核心调度", "ENABLE SCHEDULER")
                    },
                )
                .cluster(EfToggle::new("cpu-enforcer-toggle", opt_on).on_change(value_listener(
                    view,
                    |this, _: bool, _, cx| {
                        let next = !this.opt_enabled;
                        this.rt.set_optimization_enabled(next);
                        this.opt_enabled = next;
                        cx.notify();
                    },
                ))),
            )
            .child(
                EfPlate::new("cpu-autoboot", tf(lang, "启动自动应用", "Auto on boot"))
                    .size(PlateSize::Compact)
                    .cluster(
                        EfToggle::new("cpu-autoboot-toggle", self.opt_on_startup).on_change(
                            value_listener(view, |this, checked: bool, _, cx| {
                                this.opt_on_startup = checked;
                                this.rt.update_ui_prefs(|u| {
                                    u.optimize_on_startup = checked;
                                });
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        ef_text(
                            EfText::Caption,
                            tf(
                                lang,
                                "关闭时自动还原已调度进程为全核",
                                "Disabling restores managed PIDs to all cores",
                            ),
                            ef.ink_secondary,
                            cx,
                        )
                        .min_w_0()
                        .truncate(),
                    )
                    .child(div().flex_1())
                    .child(
                        EfButton::new(
                            "cpu-reset-all-affinity",
                            if self.resetting_affinity {
                                tf(lang, "恢复中…", "Resetting…")
                            } else {
                                tf(lang, "全部恢复全核", "Reset All Cores")
                            },
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .busy(self.resetting_affinity)
                        .on_click(listener(view, |this, _, _, cx| this.reset_all_affinities_now(cx))),
                    ),
            );

        // Mounted while visible, then while it leaves over LEAVE after "Got it" (MASTER 6.2 Leave).
        let notice = notice_t.map(|t| {
            let is_multi_cluster = self.topo.ccds.len() > 1;
            let (title, body) = if self.topo.vcache_ccd.is_some() {
                (
                    tf(lang, "检测到双 CCD + 3D V-Cache 拓扑", "Multi-CCD + 3D V-Cache Detected"),
                    tf(
                        lang,
                        "推荐将游戏绑定至 3D V-Cache CCD，后台工具分配至另一 CCD 以消除跨 CCD 延迟。",
                        "Pin games to the 3D V-Cache CCD and background apps to the other CCD to avoid cross-CCD latency.",
                    ),
                )
            } else if self.topo.hybrid {
                (
                    tf(lang, "检测到 P+E 异构大小核拓扑", "Hybrid P+E Core Topology Detected"),
                    tf(
                        lang,
                        "推荐将游戏绑定至性能核 (P-Core)，后台与编码任务分配至能效核 (E-Core)。",
                        "Pin games to P-Cores and route background tasks to E-Cores for consistent frame pacing.",
                    ),
                )
            } else if is_multi_cluster {
                (
                    tf(lang, "检测到多 CCD 集群拓扑", "Multi-CCD Topology Detected"),
                    tf(
                        lang,
                        "将游戏锁定在单个 CCD 可减少跨晶片缓存同步开销，提升 1% Low 帧率。",
                        "Confining games to a single CCD avoids inter-die cache snooping and improves 1% Low FPS.",
                    ),
                )
            } else {
                (
                    tf(lang, "单簇 CPU 拓扑提示", "Single-Cluster CPU Notice"),
                    tf(
                        lang,
                        "当前处理器为单簇架构，所有核心共享同一 L3 缓存；仍可使用分组管理核心上限与进程优先级。",
                        "Single-cluster CPU detected (shared L3). Groups can still cap thread usage and set process priority.",
                    ),
                )
            };
            EfHazardBanner::new("cpu-ccd-notice", title)
                .desc(body)
                .tone(EfTone::Notice)
                .presence(t)
                .collapse(true)
                .action(
                    EfButton::new("cpu-ccd-notice-ok", tf(lang, "知道了", "Got it"), ButtonKind::Text)
                        .on_click(listener(view, |this, _, _, cx| this.dismiss_ccd_notice(cx))),
                )
        });

        let selected_id = self.selected_group_id();
        let group_rows = v_flex().children(self.groups.groups.iter().enumerate().map(|(i, g)| {
            let gid = g.id.clone();
            let active = self.group_active_counts.get(i).copied().unwrap_or(0);
            EfDataBand::new(SharedString::from(format!("cpu-grp-{}", g.id)), g.name.clone())
                .bar(group_color(ef, g.hue))
                .secondary(summarize_mask(g.mask, &self.topo, lang))
                .value(format!("{active}/{}", g.patterns.len()))
                .trailing(
                    h_flex()
                        .gap(px(4.))
                        .when(g.builtin == Some(true), |r| {
                            r.child(EfChip::new(
                                ("cpu-grp-builtin", i),
                                tf(lang, "内置", "BUILTIN"),
                                ChipKind::Code,
                            ))
                        })
                        .child(EfChip::new(
                            ("cpu-grp-prio", i),
                            priority_label(g.priority, lang),
                            ChipKind::Code,
                        )),
                )
                .selected(selected_id.as_deref() == Some(g.id.as_str()))
                .on_click(listener(view, move |this, _, _, cx| this.select_group(gid.clone(), cx)))
                .index(i)
        }));
        // G3 remove: deleting a group re-enters the band column through a parent swap.
        let group_rows = Cell::new(Some(group_rows.into_any_element()));
        let groups_epoch = self.groups_epoch;
        let group_rows = div().w_full().child(motion::swap(
            "cpu-group-rows",
            groups_epoch,
            SwapDir::None,
            move |k, _, _| if k == groups_epoch { group_rows.take() } else { None },
            window,
            cx,
        ));

        let groups_panel = EfPanel::new()
            .title(tf(lang, "亲和性分组档案", "AFFINITY GROUPS"))
            .code(format!("{} GROUPS", self.groups.groups.len()))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(
                        EfButton::new("cpu-grp-new", tf(lang, "+ 新建分组", "+ New Group"), ButtonKind::Secondary)
                            .size(ButtonSize::Small)
                            .on_click(listener(view, |this, _, _, cx| this.create_group(cx))),
                    )
                    .child(
                        EfButton::new("cpu-grp-export", tf(lang, "导出 JSON", "Export JSON"), ButtonKind::Secondary)
                            .size(ButtonSize::Small)
                            .on_click(listener(view, |this, _, _, cx| this.export_groups_json(cx))),
                    )
                    .child(
                        EfButton::new("cpu-grp-import", tf(lang, "导入 JSON", "Import JSON"), ButtonKind::Secondary)
                            .size(ButtonSize::Small)
                            .selected(self.import_open)
                            .on_click(listener(view, |this, _, window, cx| {
                                this.open_import_panel(window, cx);
                            })),
                    ),
            )
            .when(import_h > 0.0, |panel| {
                panel.child(
                    expand_row(import_h).child(motion::enter(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    EfInput::new("cpu-import-input", &self.import_input).placeholder(tf(
                                        lang,
                                        "粘贴导出的分组 JSON...",
                                        "Paste exported groups JSON...",
                                    )),
                                ),
                            )
                            .child(
                                EfButton::new("cpu-grp-import-ok", tf(lang, "确认导入", "Import"), ButtonKind::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(listener(view, |this, _, _, cx| this.commit_import_json(cx))),
                            ),
                        "cpu-import-in",
                        (0.0, motion::ENTER_RISE),
                        0,
                        cx,
                    )),
                )
            })
            .child(group_rows);

        div()
            .id("cpu-groups-scroll")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap(px(12.))
                    .pr(px(6.))
                    .child(enforcer)
                    .children(notice)
                    .child(groups_panel)
                    .children(inspector),
            )
            .into_any_element()
    }

    fn render_bound_rule_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let Some(row) = self.bound_rule_rows.get(ix) else {
            return div().h(px(BOUND_RULE_ROW_HEIGHT)).into_any_element();
        };
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let running = row.running_count > 0;
        let status: SharedString = match row.running_count {
            0 => tf(lang, "待命", "IDLE").into(),
            1 => tf(lang, "运行中", "ACTIVE").into(),
            n => format!("{} ×{n}", tf(lang, "运行中", "ACTIVE")).into(),
        };
        let pattern = row.name.to_string();
        div()
            .w_full()
            .h(px(BOUND_RULE_ROW_HEIGHT))
            .pr(px(BOUND_RULE_SCROLLBAR_GUTTER))
            .child(
                EfDataBand::new((*row.id).clone(), row.name.clone())
                    .status(if running { EfTone::Ok } else { EfTone::Neutral })
                    .secondary(status)
                    .trailing(
                        EfIconButton::new(
                            ElementId::NamedChild(Arc::clone(&row.id), SharedString::new_static("rm")),
                            EndfieldIcon::Close,
                            IconButtonKind::Dark,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_pattern_from_selected(pattern.clone(), cx);
                        })),
                    ),
            )
            .into_any_element()
    }

    /// Inspector (R5): selected group meta, swatch, priority and the virtualized bound-rule list.
    fn render_selected_group_inspector(
        &self,
        grp: &GroupRule,
        view: &WeakEntity<Self>,
        entity: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let rename_h = motion::expand("cpu-rename", self.editing_rename, FIELD_H, window, cx);
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let gid = grp.id.clone();
        let gname = grp.name.clone();
        let total_rules = grp.patterns.len();
        let filtered_rules = self.bound_rule_rows.len();
        let query = self.rule_filter_query.trim().to_string();
        let scope_ix = match self.rule_scope {
            RuleScope::All => 0,
            RuleScope::Active => 1,
        };
        // Steady viewport keyed to the total (4..=6 rows) so filtering never shifts the layout.
        let list_h = (total_rules.clamp(4, 6) as f32) * BOUND_RULE_ROW_HEIGHT + 8.0;
        let mut tag = format!(
            "{} {} · {total_rules} {}",
            self.bound_active_count,
            tf(lang, "运行中", "ACTIVE"),
            tf(lang, "共计", "TOTAL")
        );
        if !query.is_empty() {
            tag = format!("{tag} · {filtered_rules} {}", tf(lang, "匹配", "SHOWN"));
        }
        let undo_shown = self.last_removed_rule.as_ref().is_some_and(|(rgid, _)| rgid == &grp.id);
        // Mounted while shown, then while it leaves over LEAVE after Undo / dismiss.
        let undo_t = motion::leaving("cpu-undo-presence", undo_shown, motion::dur::LEAVE, window, cx);
        let undo_gid = grp.id.clone();
        let palette = swatch_palette(ef);

        let swatches = GROUP_SWATCH_HUES.iter().copied().enumerate().fold(
            EfPlate::new("cpu-swatch", tf(lang, "分组色标", "SWATCH")).size(PlateSize::Compact),
            |plate, (ix, hue)| {
                plate.cluster(
                    EfSwatch::new(("cpu-hue", ix), palette[ix])
                        .selected((grp.hue - hue).abs() < 4.0)
                        .on_click(listener(view, move |this, _, _, cx| this.set_selected_hue(hue, cx))),
                )
            },
        );
        let priority = EfPlate::new("cpu-priority", tf(lang, "进程优先级", "PRIORITY CLASS"))
            .size(PlateSize::Compact)
            .cluster(
                EfDropdown::new(
                    "cpu-priority-dd",
                    PRIORITY_OPTIONS
                        .iter()
                        .map(|&(_, zh, en)| SharedString::from(tf(lang, zh, en)))
                        .collect(),
                    priority_index(grp.priority),
                )
                .width(160.0)
                .on_change(value_listener(view, |this, ix: usize, _, cx| {
                    if let Some(&(prio, _, _)) = PRIORITY_OPTIONS.get(ix) {
                        this.set_selected_priority(prio, cx);
                    }
                })),
            );

        let empty_msg: SharedString = if query.is_empty() {
            tf(lang, "当前暂无运行中的已绑定进程", "No bound processes currently running").into()
        } else {
            format!("{}「{query}」", tf(lang, "未匹配到", "No matches for")).into()
        };
        let rules_body = if filtered_rules == 0 {
            v_flex()
                .size_full()
                .gap(px(8.))
                .items_center()
                .justify_center()
                .child(ef_text(EfText::Caption, empty_msg, ef.ink_secondary, cx))
                .child(
                    EfButton::new("cpu-rule-clear-filter", tf(lang, "清空筛选", "Clear Filter"), ButtonKind::Text)
                        .on_click(listener(view, |this, _, window, cx| {
                            this.clear_rule_filter(window, cx);
                        })),
                )
                .into_any_element()
        } else {
            v_virtual_list(
                entity.clone(),
                "cpu-bound-rules-vlist",
                self.bound_rule_sizes.clone(),
                |this, range, _, cx| range.map(|ix| this.render_bound_rule_row(ix, cx)).collect(),
            )
            .track_scroll(&self.rule_scroll)
            .size_full()
            .into_any_element()
        };
        // G3 insert / remove (and user filtering): the list re-enters through a parent swap. Only the
        // current key renders: the virtual list cannot be drawn twice.
        let rules_body = Cell::new(Some(rules_body));
        let rules_epoch = self.rules_epoch;
        let rules_body = motion::swap(
            "cpu-rules",
            rules_epoch,
            SwapDir::None,
            move |k, _, _| if k == rules_epoch { rules_body.take() } else { None },
            window,
            cx,
        );
        let list_box = div()
            .relative()
            .w_full()
            .h(px(list_h))
            .py(px(4.))
            .flex_none()
            .bg(ef.well)
            .child(rules_body)
            .when(filtered_rules > 0, |list| list.child(Scrollbar::vertical(&self.rule_scroll)));

        EfPanel::new()
            .child(
                EfSectionTitle::new(tf(lang, "当前分组配置", "SELECTED GROUP"))
                    .action(
                        EfButton::new(
                            "cpu-grp-rename-btn",
                            if self.editing_rename {
                                tf(lang, "保存", "Save")
                            } else {
                                tf(lang, "重命名", "Rename")
                            },
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .on_click(listener(view, |this, _, window, cx| {
                            if this.editing_rename {
                                this.commit_rename(window, cx);
                            } else {
                                this.start_rename(window, cx);
                            }
                        })),
                    )
                    .when(grp.builtin != Some(true), |title| {
                        title.action(
                            EfButton::new("cpu-grp-delete-btn", tf(lang, "删除", "Delete"), ButtonKind::Danger)
                                .size(ButtonSize::Small)
                                .on_click(listener(view, move |this, _, _, cx| {
                                    this.confirm_delete_group.set(Some((gid.clone(), gname.clone())));
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(rename_h > 0.0, |panel| {
                panel.child(
                    expand_row(rename_h).child(motion::enter(
                        div().child(
                            EfInput::new("cpu-rename-input", &self.rename_input)
                                .placeholder(tf(lang, "输入分组名称", "Group name")),
                        ),
                        "cpu-rename-in",
                        (0.0, motion::ENTER_RISE),
                        0,
                        cx,
                    )),
                )
            })
            .child(swatches)
            .child(priority)
            .child(EfDivider::new())
            .child(
                EfSectionTitle::new(tf(lang, "已绑定进程规则", "BOUND PROCESS RULES"))
                    .tag(tag)
                    .action(
                        EfButton::new(
                            "cpu-apply",
                            if self.applying_affinity {
                                tf(lang, "应用中…", "Applying…")
                            } else {
                                tf(lang, "立即应用", "Apply Now")
                            },
                            ButtonKind::Primary,
                        )
                        .size(ButtonSize::Small)
                        .busy(self.applying_affinity)
                        .on_click(listener(view, |this, _, _, cx| this.apply_selected_group_now(cx))),
                    ),
            )
            .when_some(undo_t, |panel, t| {
                // Keyed by the removal so a second removal replays the banner entrance.
                panel.child(
                    EfHazardBanner::new(
                        ("cpu-undo", self.undo_seq),
                        format!("{} {}", tf(lang, "已移除", "Removed"), self.undo_text),
                    )
                    .presence(t)
                    .collapse(true)
                    .action(
                        EfButton::new("cpu-rule-undo-btn", tf(lang, "撤销", "Undo"), ButtonKind::Text)
                            .on_click(listener(view, move |this, _, _, cx| {
                                if !this.last_removed_rule.as_ref().is_some_and(|(rgid, _)| rgid == &undo_gid) {
                                    return;
                                }
                                this.undo_last_removed_rule(cx);
                            })),
                    )
                    .on_dismiss(listener(view, |this, _, _, cx| {
                        this.last_removed_rule = None;
                        cx.notify();
                    })),
                )
            })
            .when(total_rules == 0, |panel| {
                panel.child(EfEmpty::new(tf(
                    lang,
                    "暂无绑定规则 — 可在右侧「进程」页分配",
                    "No bound rules — assign processes in the right 'PROCS' tab",
                )))
            })
            .when(total_rules > 0, |panel| {
                panel
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    EfInput::new("cpu-rule-filter", &self.rule_filter_input)
                                        .placeholder(tf(lang, "筛选已绑定进程…", "Filter bound rules…"))
                                        .cleanable(true),
                                ),
                            )
                            .child(
                                EfSegmented::new(
                                    "cpu-rule-scope-seg",
                                    vec![tf(lang, "全部", "All").into(), tf(lang, "运行中", "Active").into()],
                                    scope_ix,
                                )
                                .on_change(value_listener(view, |this, ix: usize, _, cx| {
                                    let next = if ix == 1 { RuleScope::Active } else { RuleScope::All };
                                    if this.rule_scope != next {
                                        this.rule_scope = next;
                                        this.rule_scroll.set_offset(point(px(0.), px(0.)));
                                        this.rules_epoch = this.rules_epoch.wrapping_add(1);
                                        this.rebuild_bound_rule_rows();
                                        cx.notify();
                                    }
                                })),
                            ),
                    )
                    .child(list_box)
            })
            .into_any_element()
    }

    /// Sub-view 1 (R7): settable process matrix with the virtualized per-exe table and batch bar.
    fn render_processes_wing(
        &self,
        view: &WeakEntity<Self>,
        entity: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let picker_h = motion::expand("cpu-batch-picker", self.batch_picker_open, PICKER_H, window, cx);
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let row_count = self.filtered_rows.len();
        let topo_total = self.topo.logical_count.max(1);
        let selected_count = self.selected_exes.len();
        let all_visible_selected = row_count > 0
            && self
                .filtered_rows
                .iter()
                .all(|r| self.selected_exes.contains(&r.name_lc));
        let group_ids: Vec<String> = self.groups.groups.iter().map(|g| g.id.clone()).collect();
        let group_names: Vec<SharedString> = self
            .groups
            .groups
            .iter()
            .map(|g| SharedString::from(g.name.clone()))
            .collect();
        let selected_id = self.selected_group_id();
        let target_ix = group_ids
            .iter()
            .position(|id| Some(id) == selected_id.as_ref())
            .unwrap_or(group_ids.len());
        let sorted_col = SORT_COLUMNS
            .iter()
            .position(|k| *k == Some(self.sort_key))
            .unwrap_or(0);

        let tab_ids = group_ids.clone();
        let controls = v_flex()
            .gap(px(8.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(ef_text(EfText::LabelCjk, tf(lang, "目标:", "TARGET:"), ef.ink_secondary, cx))
                    .child(
                        EfTabs::new(
                            "cpu-target",
                            TabsKind::Capsule,
                            group_names.iter().cloned().map(EfTab::new).collect(),
                            target_ix,
                        )
                        .on_select(value_listener(view, move |this, ix: usize, _, cx| {
                            if let Some(gid) = tab_ids.get(ix) {
                                // With In Group on, a new target replaces the list contents.
                                if this.only_in_group && this.selected_group_id().as_ref() != Some(gid) {
                                    this.list_epoch = this.list_epoch.wrapping_add(1);
                                }
                                this.select_group(gid.clone(), cx);
                            }
                        })),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().child(
                            EfInput::new("cpu-proc-search", &self.search_input)
                                .placeholder(tf(
                                    lang,
                                    "搜索进程名 / 描述 / PID...",
                                    "Search process / desc / PID...",
                                ))
                                .cleanable(true),
                        ),
                    )
                    .child(ef_text(EfText::LabelCjk, tf(lang, "仅当前分组", "In Group"), ef.ink_secondary, cx))
                    .child(EfToggle::new("cpu-proc-only-grp", self.only_in_group).on_change(value_listener(
                        view,
                        |this, _: bool, _, cx| {
                            this.only_in_group = !this.only_in_group;
                            this.list_epoch = this.list_epoch.wrapping_add(1);
                            this.rebuild_proc_rows();
                            cx.notify();
                        },
                    )))
                    .child(
                        EfButton::new(
                            "cpu-proc-reset-all-affinity",
                            if self.resetting_affinity {
                                tf(lang, "恢复中…", "Resetting…")
                            } else {
                                tf(lang, "全部恢复全核", "Reset All Cores")
                            },
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .busy(self.resetting_affinity)
                        .on_click(listener(view, |this, _, _, cx| this.reset_all_affinities_now(cx))),
                    ),
            )
            .when_some(self.feedback.clone(), |col, (msg, ok)| {
                col.child(
                    EfHazardBanner::new(("cpu-proc-feedback", self.feedback_seq), msg)
                        .tone(if ok { EfTone::Ok } else { EfTone::Danger }),
                )
            });

        let head = div()
            .relative()
            .child(
                EfTableHead::new(vec![
                    EfColumn::fixed("", 28.0),
                    EfColumn::flex(tf(lang, "进程", "PROCESS"), 1.0).sortable(),
                    EfColumn::fixed(tf(lang, "实占 / 上限", "USED / CAP"), 114.0).right().sortable(),
                    EfColumn::fixed("CPU", 46.0).right().sortable(),
                    EfColumn::fixed("GPU", 42.0).right().sortable(),
                    EfColumn::fixed(tf(lang, "内存", "RAM"), 50.0).right().sortable(),
                    EfColumn::fixed(tf(lang, "功耗", "PWR"), 46.0).right().sortable(),
                    EfColumn::fixed(tf(lang, "分组", "GROUP"), 128.0).right().sortable(),
                ])
                .sorted(sorted_col, !self.sort_desc)
                .on_sort(value_listener(view, |this, col: usize, _, cx| {
                    if let Some(Some(key)) = SORT_COLUMNS.get(col).copied() {
                        this.toggle_sort(key, cx);
                    }
                })),
            )
            // ponytail: EfTableHead cells take labels only, so the select-all box sits over column 0.
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(12.))
                    .child(EfCheckbox::new("cpu-proc-select-all", all_visible_selected).on_change(
                        value_listener(view, |this, _: bool, _, cx| this.toggle_select_all(cx)),
                    )),
            );

        // User search / In-Group / target changes replace the contents: the list re-enters through a
        // swap. Only the current key renders: the virtual list cannot be drawn twice.
        let rows = Cell::new(Some(
            v_virtual_list(
                entity.clone(),
                "cpu-settable-procs-vlist",
                Rc::clone(&self.row_sizes),
                |this, range, _, cx| {
                    range
                        .filter_map(|ix| this.filtered_rows.get(ix).map(|row| this.render_proc_row(row, cx)))
                        .collect()
                },
            )
            .track_scroll(&self.list_scroll)
            .size_full()
            .into_any_element(),
        ));
        let list_epoch = self.list_epoch;
        let rows = motion::swap(
            "cpu-proc-list",
            list_epoch,
            SwapDir::None,
            move |k, _, _| if k == list_epoch { rows.take() } else { None },
            window,
            cx,
        );
        let list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(rows)
            .vertical_scrollbar(&self.list_scroll);

        let batch_bar = (selected_count > 0).then(|| {
            let picked_ids = group_ids.clone();
            let bar = v_flex()
                .w_full()
                .px(px(12.))
                .bg(ef.band)
                .child(
                    h_flex()
                        .h(px(48.))
                        .gap(px(8.))
                        .child(ef_text(
                            EfText::StatValue,
                            format!(
                                "{} {selected_count} {}",
                                tf(lang, "已选", "Selected"),
                                tf(lang, "项", "items")
                            ),
                            ef.on_dark,
                            cx,
                        ))
                        .child(div().flex_1())
                        .child(
                            EfButton::new(
                                "cpu-batch-add-btn",
                                format!("{} ({selected_count})", tf(lang, "添加到分组", "Add to Group")),
                                ButtonKind::Secondary,
                            )
                            .size(ButtonSize::Small)
                            .selected(self.batch_picker_open)
                            .on_click(listener(view, |this, _, _, cx| {
                                this.batch_picker_open = !this.batch_picker_open;
                                cx.notify();
                            })),
                        )
                        .child(
                            EfButton::new(
                                "cpu-batch-rm-btn",
                                format!("{} ({selected_count})", tf(lang, "移出分组", "Remove")),
                                ButtonKind::Secondary,
                            )
                            .size(ButtonSize::Small)
                            .on_click(listener(view, |this, _, _, cx| {
                                let exes: Vec<String> = this.selected_exes.iter().cloned().collect();
                                this.remove_exes_from_groups(exes, None, cx);
                            })),
                        )
                        .child(
                            EfButton::new("cpu-batch-clear-btn", tf(lang, "清除选择", "Clear"), ButtonKind::Secondary)
                                .size(ButtonSize::Small)
                                .on_click(listener(view, |this, _, _, cx| this.clear_selection(cx))),
                        ),
                )
                // G3 expand / collapse: the picker row grows with `motion::expand`, content enters.
                .when(picker_h > 0.0, |bar| {
                    bar.child(
                        div()
                            .h(px(picker_h))
                            .opacity(picker_h / PICKER_H)
                            .when(picker_h < PICKER_H, |row| row.overflow_hidden())
                            .child(motion::enter(
                                h_flex()
                                    .h(px(PICKER_H))
                                    .gap(px(8.))
                                    .pb(px(12.))
                                    .child(ef_text(
                                        EfText::LabelCjk,
                                        tf(lang, "选择目标分组:", "ASSIGN TO:"),
                                        ef.on_dark_secondary,
                                        cx,
                                    ))
                                    // No preselection: an out-of-range index makes every pick fire `on_change`.
                                    .child(
                                        EfDropdown::new("cpu-batch-group", group_names.clone(), group_names.len())
                                            .width(200.0)
                                            .on_change(value_listener(view, move |this, ix: usize, _, cx| {
                                                if let Some(gid) = picked_ids.get(ix) {
                                                    let exes: Vec<String> =
                                                        this.selected_exes.iter().cloned().collect();
                                                    this.assign_exes_to_group(gid.clone(), exes, cx);
                                                }
                                            })),
                                    ),
                                "cpu-batch-picker-in",
                                (0.0, motion::ENTER_RISE),
                                0,
                                cx,
                            )),
                    )
                });
            motion::enter(bar, "cpu-batch-bar", (0.0, 14.0), 0, cx)
        });

        v_flex()
            .size_full()
            .child(
                EfPanel::new()
                    .title(tf(lang, "可调度进程分配矩阵", "SETTABLE PROCESS MATRIX"))
                    .code(format!(
                        "{row_count} {} · {:.1}/{topo_total}T · {} {}",
                        tf(lang, "进程", "PROCS"),
                        self.proc_used_hw.min(topo_total as f32),
                        self.proc_pinned_count,
                        tf(lang, "已限核", "PINNED"),
                    ))
                    .fill()
                    // The spec's body gap is 8; EfPanel's own body gap is 12.
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .gap(px(8.))
                            .child(controls)
                            .child(head)
                            .child(list)
                            .children(batch_bar),
                    ),
            )
            .into_any_element()
    }

    fn render_proc_row(&self, row: &ExeProcRow, cx: &Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let view = cx.weak_entity();
        // Keyed by the exe, not the slot: rows re-sort on every tick and the selection, check and
        // press state must follow the process.
        let key = Arc::new(ElementId::Name(SharedString::from(row.name_lc.clone())));
        let part = |name: &'static str| ElementId::NamedChild(Arc::clone(&key), SharedString::new_static(name));
        let is_checked = self.selected_exes.contains(&row.name_lc);
        let exe_check = row.name_lc.clone();
        let exe_click = row.name_lc.clone();
        let exe_toggle = row.name_lc.clone();
        let row_ctx = row.clone();
        let inst_count = row.pids.len();
        let is_pinned = row.hw_allowed > 0 && row.hw_allowed < row.hw_total;
        let cap_t = if row.hw_allowed > 0 {
            row.hw_allowed
        } else {
            row.hw_total
        };
        let used_hw = if row.running {
            ((row.cpu.max(0.0) / 100.0) * (row.hw_total.max(1) as f32)).min(cap_t as f32)
        } else {
            0.0
        };
        let active_heavy = row.running && used_hw >= 0.5;
        let cluster_badge: Option<SharedString> = match row.hw_cluster {
            HwClusterKind::Vcache(id) | HwClusterKind::Freq(id) | HwClusterKind::Standard(id) => {
                Some(format!("CCD{id}").into())
            }
            HwClusterKind::PCore(_) => Some(tf(lang, "P核", "P-C").into()),
            HwClusterKind::ECore(_) => Some(tf(lang, "E核", "E-C").into()),
            HwClusterKind::Mixed => Some(tf(lang, "跨簇", "MIX").into()),
            HwClusterKind::Custom => Some(tf(lang, "自定", "CUST").into()),
            HwClusterKind::All | HwClusterKind::Unknown => None,
        };
        let dash = || SharedString::from("—");
        let used_str: SharedString = if row.running {
            format!("{used_hw:.1}").into()
        } else {
            dash()
        };
        let cpu_str: SharedString = if row.running {
            format!("{:.1}%", row.cpu).into()
        } else {
            dash()
        };
        let gpu_str: SharedString = if !row.running {
            dash()
        } else if row.gpu >= 0.05 {
            format!("{:.1}%", row.gpu).into()
        } else {
            "0.0%".into()
        };
        let mem_str: SharedString = if row.running {
            format!("{}M", row.mem_mb).into()
        } else {
            dash()
        };
        let pwr_str: SharedString = if !row.running || row.power_w < 0.05 {
            dash()
        } else {
            format!("{:.1}W", row.power_w).into()
        };
        let value = |text: SharedString, width: f32, color: Hsla| {
            h_flex()
                .w(px(width))
                .flex_none()
                .justify_end()
                .child(ef_text(EfText::Body, text, color, cx))
        };

        let name_cell = v_flex()
            .id(part("sel"))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_select_exe(exe_click.clone(), cx)))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(4.))
                    .child(ef_text(EfText::Body, row.name.clone(), ef.ink, cx).min_w_0().truncate())
                    .when(inst_count > 1, |r| {
                        r.child(EfChip::new(part("inst"), format!("×{inst_count}"), ChipKind::Code))
                    })
                    .when(!row.running, |r| {
                        r.child(EfChip::new(
                            part("stopped"),
                            tf(lang, "未运行", "STOPPED"),
                            ChipKind::Status,
                        ))
                    }),
            )
            .when_some(row.description.clone(), |c, desc| {
                c.child(ef_text(EfText::RowSub, desc, ef.ink_secondary, cx).truncate())
            });

        let used_cell = h_flex()
            .w(px(114.))
            .flex_none()
            .justify_end()
            .gap(px(4.))
            .child(ef_text(
                EfText::Body,
                used_str,
                if active_heavy || is_pinned { ef.ink } else { ef.ink_body },
                cx,
            ))
            .child(ef_text(
                EfText::Body,
                format!("/{cap_t}T"),
                if is_pinned { ef.ink_body } else { ef.ink_secondary },
                cx,
            ))
            .when_some(cluster_badge, |c, tag| {
                c.child(EfChip::new(part("cluster"), tag, ChipKind::Code))
            });

        let group_cell = h_flex()
            .w(px(128.))
            .flex_none()
            .justify_end()
            .gap(px(4.))
            .when_some(row.assigned_group_name.clone(), |c, gname| {
                c.child(
                    div()
                        .min_w_0()
                        .max_w(px(74.))
                        .overflow_hidden()
                        .child(EfChip::new(part("group"), gname, ChipKind::Code)),
                )
            })
            .child(
                EfButton::new(
                    part("bind"),
                    if row.in_selected {
                        tf(lang, "移出", "Drop")
                    } else {
                        tf(lang, "+ 加入", "+ Add")
                    },
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .selected(row.in_selected)
                .busy(self.affinity_busy.contains(&row.name_lc))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_pattern_in_selected(exe_toggle.clone(), cx);
                })),
            );

        div()
            .when(!row.running, |d| d.opacity(0.62))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_proc_ctx_menu(&row_ctx, ev.position, cx);
                }),
            )
            .child(
                EfTableRow::new((*key).clone())
                    .height(PROC_ROW_HEIGHT)
                    .selected(is_checked)
                    .child(
                        h_flex().w(px(28.)).flex_none().child(
                            EfCheckbox::new(part("chk"), is_checked).on_change(value_listener(
                                &view,
                                move |this, _: bool, _, cx| this.toggle_select_exe(exe_check.clone(), cx),
                            )),
                        ),
                    )
                    .child(name_cell)
                    .child(used_cell)
                    .child(value(
                        cpu_str,
                        46.0,
                        if row.cpu > 25.0 { ef.ink } else { ef.ink_body },
                    ))
                    .child(value(
                        gpu_str,
                        42.0,
                        if row.gpu >= 20.0 {
                            ef.ink
                        } else if row.gpu >= 0.1 {
                            ef.ink_body
                        } else {
                            ef.ink_secondary
                        },
                    ))
                    .child(value(mem_str, 50.0, ef.ink_secondary))
                    .child(value(
                        pwr_str,
                        46.0,
                        if row.power_w >= 15.0 { ef.ink } else { ef.ink_secondary },
                    ))
                    .child(group_cell),
            )
            .into_any_element()
    }

    /// Right-click menu (R8) as an `EfMenu` at the pointer, clamped into the viewport; `t` is its
    /// presence, and a menu that is no longer `shown` (leaving) is inert.
    fn render_proc_context_menu(
        &self,
        menu: &ProcContextMenu,
        window: &mut Window,
        cx: &Context<Self>,
        t: f32,
        shown: bool,
    ) -> AnyElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let stage_orig = self.stage_bounds.get().origin;
        let ox: f32 = stage_orig.x.into();
        let oy: f32 = stage_orig.y.into();
        let mx_raw: f32 = menu.pos.x.into();
        let my_raw: f32 = menu.pos.y.into();
        let menu_w = 220.0_f32;
        let est_h = (250.0 + self.groups.groups.len() as f32 * 26.0).min(420.0);
        let local_x = (mx_raw - ox).max(8.0).min((vp_w - ox - menu_w - 16.0).max(8.0));
        let local_y = (my_raw - oy).max(8.0).min((vp_h - oy - est_h - 16.0).max(8.0));

        let mut entries: Vec<(EfMenuItem, Option<CtxAction>)> = Vec::new();
        if let Some(path) = &menu.exe_path {
            entries.push((
                EfMenuItem::new(tf(lang, "在资源管理器中显示", "Reveal in Explorer")).icon(EndfieldIcon::Folder),
                Some(CtxAction::Reveal(path.clone())),
            ));
            entries.push((
                EfMenuItem::new(tf(lang, "复制路径", "Copy Path")).icon(EndfieldIcon::Layers),
                Some(CtxAction::Copy(path.clone(), "已复制可执行文件路径", "Executable path copied")),
            ));
        }
        entries.push((
            EfMenuItem::new(tf(lang, "复制进程名", "Copy Process Name")).icon(EndfieldIcon::Layers),
            Some(CtxAction::Copy(menu.name.clone(), "已复制进程名", "Process name copied")),
        ));
        if let Some(pid) = menu.primary_pid {
            entries.push((
                EfMenuItem::new(format!("{} ({pid})", tf(lang, "复制 PID", "Copy PID"))).icon(EndfieldIcon::Cpu),
                Some(CtxAction::Copy(pid.to_string(), "已复制 PID", "PID copied")),
            ));
        }
        entries.push((EfMenuItem::separator(), None));
        entries.push((EfMenuItem::heading(tf(lang, "分配到分组…", "ASSIGN TO GROUP…")), None));
        for g in &self.groups.groups {
            let is_cur = menu.assigned_group_id.as_deref() == Some(g.id.as_str());
            entries.push((
                EfMenuItem::new(g.name.clone()).checked(is_cur),
                Some(CtxAction::Assign(g.id.clone())),
            ));
        }
        if let Some(gid) = &menu.assigned_group_id {
            let gname = menu.assigned_group_name.clone().unwrap_or_default();
            entries.push((
                EfMenuItem::new(format!("{} ({gname})", tf(lang, "移出分组", "Remove from Group"))),
                Some(CtxAction::Remove(gid.clone())),
            ));
        }
        if let Some(pid) = menu.primary_pid.filter(|_| menu.running) {
            entries.push((EfMenuItem::separator(), None));
            entries.push((
                EfMenuItem::new(tf(lang, "结束进程", "End Task"))
                    .icon(EndfieldIcon::Power)
                    .danger(true),
                Some(CtxAction::Kill(pid, menu.name.clone())),
            ));
        }
        let (items, actions): (Vec<EfMenuItem>, Vec<Option<CtxAction>>) = entries.into_iter().unzip();
        let label = match menu.primary_pid {
            Some(pid) => format!("{} · PID {pid}", menu.name),
            None => menu.name.clone(),
        };
        let exe = menu.name_lc.clone();
        let on_pick = value_listener(&cx.weak_entity(), move |this, ix: usize, _, cx| {
            if !shown || !this.proc_ctx_menu.shown() {
                return;
            }
            let Some(Some(action)) = actions.get(ix) else {
                return;
            };
            match action.clone() {
                CtxAction::Reveal(path) => this.reveal_exe_path(path, cx),
                CtxAction::Copy(text, zh, en) => this.copy_text(text, zh, en, cx),
                CtxAction::Assign(gid) => this.assign_exes_to_group(gid, vec![exe.clone()], cx),
                CtxAction::Remove(gid) => this.remove_exes_from_groups(vec![exe.clone()], Some(gid), cx),
                CtxAction::Kill(pid, name) => {
                    this.proc_ctx_menu.set(None);
                    this.pending_kill.set(Some((pid, name)));
                    cx.notify();
                }
            }
        });

        div()
            .id("cpu-proc-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.proc_ctx_menu.set(None);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.proc_ctx_menu.set(None);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(local_x))
                    .top(px(local_y))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        EfMenu::new("cpu-proc-ctx", items)
                            .label(label)
                            .width(menu_w)
                            .presence(t)
                            .inert(!shown)
                            .on_pick(on_pick),
                    ),
            )
            .into_any_element()
    }
}

impl Render for HwCpuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let ctx_t = motion::leaving(
            "cpu-proc-ctx-presence",
            self.proc_ctx_menu.shown(),
            motion::dur::LEAVE,
            window,
            cx,
        );
        if ctx_t.is_none() && !self.proc_ctx_menu.shown() {
            self.proc_ctx_menu.clear();
        }
        let del_group_t = motion::leaving(
            "cpu-confirm-del-group-presence",
            self.confirm_delete_group.shown(),
            motion::dur::BAND_OUT,
            window,
            cx,
        );
        if del_group_t.is_none() && !self.confirm_delete_group.shown() {
            self.confirm_delete_group.clear();
        }
        let del_group = del_group_t.zip(self.confirm_delete_group.get().cloned());
        let kill_t = motion::leaving(
            "cpu-confirm-end-task-presence",
            self.pending_kill.shown(),
            motion::dur::BAND_OUT,
            window,
            cx,
        );
        if kill_t.is_none() && !self.pending_kill.shown() {
            self.pending_kill.clear();
        }
        let kill = kill_t.zip(self.pending_kill.get().cloned());
        if lang != self.matrix_lang {
            self.matrix_lang = lang;
            self.matrix = matrix::Matrix::new(&self.topo, lang);
            self.refresh_formatted(cx);
        }
        let mask = self.selected_group().map_or(0, |g| g.mask);
        self.matrix.sync(self.last_metrics_gen, &self.metrics.per_core, mask);
        let panel_style = || StyleRefinement::default().size_full();
        let stage = div()
            .relative()
            .flex_1()
            .min_h(px(236.))
            .w_full()
            .child(AnyView::from(self.stage_panel.clone()).cached(panel_style()));
        let mask_picker = self.render_mask_picker(cx);
        let ctx_shown = self.proc_ctx_menu.shown();
        let ctx_menu = ctx_t
            .zip(self.proc_ctx_menu.get())
            .map(|(t, m)| self.render_proc_context_menu(m, window, cx, t, ctx_shown));

        let sub_view = self.sub_view;
        let wing = AnyView::from(self.details_panel.clone()).cached(panel_style());
        // 420 in sub-view 0, 728 in sub-view 1; the reflow moves over PAGE instead of jumping.
        let wide = motion::toward("cpu-wing-w", sub_view == 1, motion::dur::PAGE, window, cx);
        let wing_extra = (f32::from(window.viewport_size().width) - 954.).clamp(0., 308.);

        div()
            .relative()
            .size_full()
            .child(
                h_flex()
                    .size_full()
                    .items_stretch()
                    .gap(px(16.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap(px(12.))
                            .id("cpu-matrix-scroll")
                            .overflow_y_scrollbar()
                            .child(motion::enter_staggered(
                                stage,
                                "cpu-hero-in",
                                0,
                                (0.0, motion::ENTER_RISE),
                                120,
                                cx,
                            ))
                            .child(motion::enter_staggered(
                                div().flex_none().child(mask_picker),
                                "cpu-mask-in",
                                1,
                                (0.0, motion::ENTER_RISE),
                                120,
                                cx,
                            )),
                    )
                    .child(motion::enter_staggered(
                        div()
                            .h_full()
                            .flex_none()
                            .w(px(420. + wing_extra * wide))
                            .child(wing),
                        "cpu-wing-in",
                        2,
                        (0.0, motion::ENTER_RISE),
                        120,
                        cx,
                    )),
            )
            .children(ctx_menu)
            .when_some(del_group, |root, (t, (gid, gname))| {
                root.child(
                    EfConfirmBar::new(
                        "cpu-confirm-del-group",
                        format!("{} 「{gname}」？", tf(lang, "确认删除亲和性分组", "Delete affinity group")),
                    )
                    .presence(t)
                    .desc(tf(
                        lang,
                        "删除后该分组绑定的进程规则将被清除，且当前运行中的匹配进程将自动恢复为全核运行。",
                        "Process rules in this group will be removed, and currently running matching PIDs will be restored to all cores.",
                    ))
                    .danger(true)
                    .cancel_label(tf(lang, "取消", "Cancel"))
                    .confirm_label(tf(lang, "确认删除", "Delete"))
                    .on_cancel(cx.listener(|this, _, _, cx| {
                        this.confirm_delete_group.set(None);
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(move |this, _, _, cx| {
                        if !this.confirm_delete_group.shown() {
                            return;
                        }
                        this.delete_group_confirmed(gid.clone(), cx);
                    })),
                )
            })
            .when_some(kill, |root, (t, (pid, name))| {
                root.child(
                    EfConfirmBar::new(
                        "cpu-confirm-end-task",
                        format!("{} {name} (PID {pid})？", tf(lang, "强制结束进程", "Terminate process")),
                    )
                    .presence(t)
                    .desc(tf(
                        lang,
                        "未保存的数据将会丢失。系统关键进程已自动受保护。",
                        "Unsaved work will be lost. Critical Windows processes are protected.",
                    ))
                    .danger(true)
                    .cancel_label(tf(lang, "取消", "Cancel"))
                    .confirm_label(tf(lang, "结束进程", "End Task"))
                    .on_cancel(cx.listener(|this, _, _, cx| {
                        this.pending_kill.set(None);
                        cx.notify();
                    }))
                    .on_confirm(cx.listener(move |this, _, _, cx| {
                        if !this.pending_kill.shown() {
                            return;
                        }
                        this.kill_pid_confirmed(pid, name.clone(), cx);
                    })),
                )
            })
    }
}

/// `Context::listener` for elements built inside `motion::swap`, where only `&mut App` is at hand.
fn listener<E: ?Sized>(
    view: &WeakEntity<HwCpuView>,
    f: impl Fn(&mut HwCpuView, &E, &mut Window, &mut Context<HwCpuView>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |event, window, cx| {
        view.update(cx, |this, cx| f(this, event, window, cx)).ok();
    }
}

/// `listener` for ef handlers that pass their value by copy (`bool`, `usize`).
fn value_listener<A: 'static>(
    view: &WeakEntity<HwCpuView>,
    f: impl Fn(&mut HwCpuView, A, &mut Window, &mut Context<HwCpuView>) + 'static,
) -> impl Fn(A, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |value, window, cx| {
        view.update(cx, |this, cx| f(this, value, window, cx)).ok();
    }
}

/// What a context-menu row does when picked (separators and headings carry none).
#[derive(Clone)]
enum CtxAction {
    Reveal(String),
    Copy(String, &'static str, &'static str),
    Assign(String),
    Remove(String),
    Kill(u32, String),
}

/// Height of the expandable rename / import field rows (`EfInput` height).
const FIELD_H: f32 = 32.0;
/// Gap between the expandable rows and their neighbours (`EfPanel` body gap).
const PANEL_GAP: f32 = 12.0;
/// `EfPanel` body padding per side and the gap between `EfCells` cells.
const PANEL_PAD: f32 = 16.0;
const CELL_GAP: f32 = 4.0;
/// Batch picker row height: the 30 px dropdown plus its 12 px bottom padding.
const PICKER_H: f32 = 42.0;

/// Clip for an expanding `FIELD_H` row inside an `EfPanel` body at height `h`: the negative top
/// margin folds the body gap in with the height (no 12 px pop) and the content fades with it.
fn expand_row(h: f32) -> Div {
    let open = (h / FIELD_H).clamp(0.0, 1.0);
    div()
        .h(px(h))
        .mt(px(-PANEL_GAP * (1.0 - open)))
        .opacity(open)
        .overflow_hidden()
}

/// A wide process inspector can narrow the matrix to around 400 logical px.
/// Keep a 16-thread CCD together where the digits fit. For bigger clusters
/// spread threads across balanced rows instead of stranding one at the end.
fn mask_columns(width: f32, count: usize, three_digits: bool) -> usize {
    if !width.is_finite() || width <= 0. || count == 0 {
        return count.max(1);
    }
    let min_width = if three_digits { 25. } else { 18. };
    let capacity = ((width - 2. * PANEL_PAD + CELL_GAP) / (min_width + CELL_GAP)) as usize;
    count.div_ceil(count.div_ceil(capacity.max(1)))
}

/// Mask cell width (spec 44) shrunk so a cluster row of `columns` cells fits the left column `col_w`.
fn mask_cell_width(col_w: f32, columns: usize) -> f32 {
    if !col_w.is_finite() || col_w <= 0.0 || columns == 0 {
        return 44.0;
    }
    let n = columns as f32;
    ((col_w - 2.0 * PANEL_PAD - (n - 1.0) * CELL_GAP) / n).clamp(0.0, 44.0)
}
const LEADER_DOT: f32 = 2.0;
const LEADER_GAP: f32 = 3.5;

/// Table column → sort key (column 0 is the select-all checkbox).
const SORT_COLUMNS: [Option<CoreSortKey>; 8] = [
    None,
    Some(CoreSortKey::Name),
    Some(CoreSortKey::Hw),
    Some(CoreSortKey::Cpu),
    Some(CoreSortKey::Gpu),
    Some(CoreSortKey::Mem),
    Some(CoreSortKey::Power),
    Some(CoreSortKey::Group),
];

/// Priority dropdown rows: value + `tf` label pair.
const PRIORITY_OPTIONS: [(Option<u32>, &str, &str); 7] = [
    (None, "保持默认", "Unchanged"),
    (Some(PRIORITY_LOW), "低", "Low"),
    (Some(PRIORITY_BELOW_NORMAL), "低于正常", "Below"),
    (Some(PRIORITY_NORMAL), "正常", "Normal"),
    (Some(PRIORITY_ABOVE_NORMAL), "高于正常", "Above"),
    (Some(PRIORITY_HIGH), "高", "High"),
    (Some(PRIORITY_REALTIME), "实时", "Realtime"),
];

/// Dropdown index of `priority`; custom classes map past the end so nothing shows as picked.
fn priority_index(priority: Option<u32>) -> usize {
    PRIORITY_OPTIONS
        .iter()
        .position(|&(value, _, _)| value == priority)
        .unwrap_or(PRIORITY_OPTIONS.len())
}

/// Hues stored on `GroupRule::hue` by the swatch picker, in swatch order.
const GROUP_SWATCH_HUES: [f64; 5] = [50.0, 212.0, 30.0, 148.0, 205.0];

fn swatch_palette(ef: &Ef) -> [Hsla; 5] {
    [ef.yellow_bar, ef.tick, ef.notice, ef.ok, ef.data]
}

/// Swatch slot nearest to `hue` on the hue circle, so seeded and legacy hues still get a token.
fn swatch_index(hue: f64) -> usize {
    let distance = |swatch: f64| {
        let d = (hue - swatch).rem_euclid(360.0);
        d.min(360.0 - d)
    };
    (0..GROUP_SWATCH_HUES.len())
        .min_by(|&a, &b| distance(GROUP_SWATCH_HUES[a]).total_cmp(&distance(GROUP_SWATCH_HUES[b])))
        .unwrap_or(0)
}

fn group_color(ef: &Ef, hue: f64) -> Hsla {
    swatch_palette(ef)[swatch_index(hue)]
}

/// Model area centered at 46 % of the stage width.
fn cpu_model_area(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    // In short windows keep the entire model below the numeral. Taller stages
    // have room beside its raised connector. Picking and painting use this same box.
    let top_pad = (84. - (h - 236.).max(0.) * 1.2).clamp(36., 84.);
    let bottom_pad = 20.0;
    let side_pad = (w * 0.02).clamp(6.0, 18.0);
    Bounds::new(
        point(px(ox + side_pad), px(oy + top_pad)),
        size(
            px((w * 0.92 - 2.0 * side_pad).max(32.0)),
            px((h - top_pad - bottom_pad).max(32.0)),
        ),
    )
}

fn hit_test_cpu_die(bounds: Bounds<Pixels>, pos: Point<Pixels>) -> Option<u8> {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 64.0 || h < 64.0 {
        return None;
    }
    let meta = cpu_meta();
    let dst = compute_fitted_bounds(
        cpu_model_area(bounds),
        meta.width as f32,
        meta.height as f32,
    );
    if compute_subrect_bounds(dst, meta.ccd0_box).contains(&pos) {
        return Some(0);
    }
    if compute_subrect_bounds(dst, meta.ccd1_box).contains(&pos) {
        return Some(1);
    }
    None
}

fn resolve_slot_cpu_id(topo: &CpuTopology, slot_ix: usize) -> Option<u32> {
    if topo.ccds.len() >= 2 {
        let (ccd_ix, local_ix) = if slot_ix < 16 {
            (0usize, slot_ix)
        } else {
            (1usize, slot_ix - 16)
        };
        if let Some(ccd) = topo.ccds.get(ccd_ix) {
            return ccd.logical_cpus.get(local_ix).copied();
        }
    }
    if (slot_ix as u32) < topo.logical_count {
        Some(slot_ix as u32)
    } else {
        None
    }
}

/// Paints the model sprite, the hovered-die corner marks (selection), the per-core pillars
/// (`slots[i]` = load % and mask membership 0..1; progress / warning / structure) and the dotted
/// leaders. `die_hover[d]` is the 0..1 hover transition of die `d`.
fn paint_cpu_stage(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    ef: &Ef,
    model_img: Option<Arc<RenderImage>>,
    slots: &[Option<(f32, f32)>],
    die_hover: [f32; 2],
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 64.0 || h < 64.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let meta = cpu_meta();
    let model_area = cpu_model_area(bounds);
    let dst = match model_img {
        Some(img) => paint_fitted_model(window, model_area, img, meta.width as f32, meta.height as f32),
        None => compute_fitted_bounds(model_area, meta.width as f32, meta.height as f32),
    };
    let dst_w: f32 = dst.size.width.into();
    let dst_h: f32 = dst.size.height.into();

    for (hover, die_box) in die_hover.into_iter().zip([meta.ccd0_box, meta.ccd1_box]) {
        if hover > 0.0 {
            let rect = compute_subrect_bounds(dst, die_box);
            let short: f32 = rect.size.width.min(rect.size.height).into();
            let mark = ef.yellow_line.opacity(hover);
            // Focus snaps inward as the matching connector reaches its label.
            // Both follow the existing finite hover curve, including Eco motion.
            let arm = (short * 0.28).clamp(6.0, 18.0);
            shape::paint_corner_marks(window, rect, arm, 2.0, (1.0 - hover) * 5.0, mark);
        }
    }

    // Back-to-front by screen v, sorted once.
    static CPU_SLOT_ORDER: OnceLock<Vec<usize>> = OnceLock::new();
    let order = CPU_SLOT_ORDER.get_or_init(|| {
        let mut ord: Vec<usize> = (0..meta.core_slots.len()).collect();
        ord.sort_by(|&a, &b| meta.core_slots[a][1].total_cmp(&meta.core_slots[b][1]));
        ord
    });
    let pillar_w = (dst_w * meta.slot_u_step * 0.42).clamp(3.0, 8.5);
    let pad_h = (dst_h * meta.slot_v_step * 0.22).clamp(1.5, 3.6);
    let max_pillar_h = (dst_h * 0.115).clamp(20.0, 52.0);
    for &slot_ix in order {
        let Some(Some((load, in_mask))) = slots.get(slot_ix).copied() else {
            continue;
        };
        let base = project_uv(dst, meta.core_slots[slot_ix]);
        let bx: f32 = base.x.into();
        let by: f32 = base.y.into();
        let ph = 2.8 + load / 100.0 * max_pillar_h;
        // G4: a saturated core is a warning (notice); danger is reserved for critical values.
        let pillar = if load >= 92.0 {
            ef.notice
        } else {
            motion::mix(ef.ring_line, ef.yellow_bar, in_mask)
        };
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx - pillar_w * 0.52), px(by - pad_h * 0.5)),
                size(px(pillar_w * 1.04), px(pad_h)),
            ),
            ef.ring_line,
        ));
        window.paint_quad(fill(
            Bounds::new(point(px(bx - pillar_w * 0.5), px(by - ph)), size(px(pillar_w), px(ph))),
            pillar,
        ));
    }

    // Terminate beside the load/clock/group labels, never through their text.
    let base_y = f32::from(model_area.origin.y).max(oy + 70.);
    let leaders = [
        (meta.anchors.ccd0, (ox + w * 0.21, base_y + 14.), (ox + w * 0.155, base_y + 14.), die_hover[0]),
        (meta.anchors.iod, (ox + w * 0.39, base_y - 23.), (ox + w * 0.35, base_y - 23.), 0.0),
        (meta.anchors.ccd1, (ox + w * 0.69, base_y + 4.), (ox + w * 0.745, base_y + 4.), die_hover[1]),
    ];
    for (anchor, (ex, ey), (tx, ty), lit) in leaders {
        let color = motion::mix(ef.ring_line, ef.yellow_line, lit);
        let elbow = point(px(ex), px(ey));
        let origin = project_uv(dst, anchor);
        let end = point(px(tx), px(ty));
        shape::paint_dotted_line(window, origin, elbow, LEADER_DOT, LEADER_GAP, color);
        shape::paint_dotted_line(window, elbow, end, LEADER_DOT, LEADER_GAP, color);
        if lit > 0.0 {
            let (a, b, t) = if lit < 0.75 {
                (origin, elbow, lit / 0.75)
            } else {
                (elbow, end, (lit - 0.75) * 4.)
            };
            let x = a.x + (b.x - a.x) * t;
            let y = a.y + (b.y - a.y) * t;
            let dot = Bounds::new(point(x - px(2.5), y - px(2.5)), size(px(5.), px(5.)));
            window.paint_quad(fill(dot, ef.yellow_line.opacity(lit)));
        }
    }
}

fn full_cpu_mask(logical_count: u32) -> u64 {
    let n = logical_count.clamp(1, 64);
    if n >= 64 {
        u64::MAX
    } else {
        (1u64 << n) - 1
    }
}

fn priority_label(prio: Option<u32>, lang: Lang) -> &'static str {
    match prio {
        None => tf(lang, "默认 KEEP", "DEFAULT"),
        Some(PRIORITY_REALTIME) => tf(lang, "实时 RT", "REALTIME"),
        Some(PRIORITY_HIGH) => tf(lang, "高 HIGH", "HIGH"),
        Some(PRIORITY_ABOVE_NORMAL) => tf(lang, "高于正常 ABV", "ABOVE"),
        Some(PRIORITY_NORMAL) => tf(lang, "正常 NORM", "NORMAL"),
        Some(PRIORITY_BELOW_NORMAL) => tf(lang, "低于正常 BLW", "BELOW"),
        Some(PRIORITY_LOW) => tf(lang, "低 LOW", "LOW"),
        Some(_) => tf(lang, "自定 CUST", "CUSTOM"),
    }
}

fn summarize_mask(mask: u64, topo: &CpuTopology, lang: Lang) -> SharedString {
    let total = topo.logical_count;
    let ones = mask.count_ones();
    let full = full_cpu_mask(total);
    if mask == 0 || mask == full {
        return format!("{} ({total}T)", tf(lang, "全核", "All Cores")).into();
    }
    for ccd in &topo.ccds {
        if ccd.mask == mask {
            return match ccd.kind.as_str() {
                "pcore" => format!("{} ({ones}T)", tf(lang, "性能核 P-Core", "P-Cores")).into(),
                "ecore" => format!("{} ({ones}T)", tf(lang, "能效核 E-Core", "E-Cores")).into(),
                _ => format!("CCD{} {} ({ones}T)", ccd.ccd_id, ccd.label).into(),
            };
        }
    }
    format!("{ones}/{total}T · {mask:#X}").into()
}

fn cmp_ascii_ci(a: &str, b: &str) -> std::cmp::Ordering {
    for (ba, bb) in a.bytes().zip(b.bytes()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// The isolated Windows preview can return a paired zero even on a busy CPU.
/// Treat just this pair as unavailable in the display. A zero in either
/// channel alone is not evidence that the other sensor is unavailable.
fn package_readings(temp: Option<f32>, power: Option<f32>) -> (Option<f32>, Option<f32>) {
    if temp == Some(0.) && power == Some(0.) {
        return (None, None);
    }
    (temp.filter(|t| t.is_finite()), power.filter(|w| w.is_finite()))
}

/// Temperature of each die, `(die index from 0, °C)`, from the helper's deep CPU sensors.
/// LibreHardwareMonitor names them "CCD1 (Tdie)", "CCD2 (Tdie)" (from 1); the page counts
/// dies from 0 like the topology does. "CCDs Max" / "CCDs Average" are not dies.
fn ccd_temps(sensors: &[corepilot_core::sensors::CpuSensor]) -> Vec<(u32, f32)> {
    let mut out: Vec<(u32, f32)> = sensors
        .iter()
        .filter(|s| s.kind == "Temperature")
        .filter_map(|s| {
            let rest = s.name.strip_prefix("CCD")?;
            let (digits, tail) = rest.split_at(rest.find(|c: char| !c.is_ascii_digit())?);
            let die = digits.parse::<u32>().ok()?.checked_sub(1)?;
            let t = s.value.filter(|v| v.is_finite())?;
            tail.starts_with(" (").then_some((die, t))
        })
        .collect();
    out.sort_by_key(|(die, _)| *die);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_zero_pair_is_not_shown_as_two_valid_measurements() {
        assert_eq!(package_readings(Some(0.), Some(0.)), (None, None));
        assert_eq!(package_readings(Some(0.), Some(52.)), (Some(0.), Some(52.)));
        assert_eq!(package_readings(Some(61.), Some(0.)), (Some(61.), Some(0.)));
        assert_eq!(package_readings(Some(f32::NAN), Some(8.)), (None, Some(8.)));
        assert_eq!(package_readings(Some(86.), None), (Some(86.), None));
    }

    #[test]
    fn die_temperatures_come_from_the_ccd_sensors_only() {
        let s = |name: &str, kind: &str, value: Option<f32>| corepilot_core::sensors::CpuSensor {
            name: name.into(),
            kind: kind.into(),
            value,
        };
        let sensors = [
            s("Core (Tctl/Tdie)", "Temperature", Some(71.0)),
            s("CCD2 (Tdie)", "Temperature", Some(58.5)),
            s("CCD1 (Tdie)", "Temperature", Some(63.0)),
            s("CCDs Max (Tdie)", "Temperature", Some(63.0)),
            s("CCD1 (Tdie)", "Power", Some(40.0)),
            s("CCD3 (Tdie)", "Temperature", None),
        ];
        assert_eq!(ccd_temps(&sensors), vec![(0, 63.0), (1, 58.5)]);
    }

    #[test]
    fn swatch_index_snaps_stored_hues_to_the_nearest_swatch() {
        for (ix, hue) in GROUP_SWATCH_HUES.iter().enumerate() {
            assert_eq!(swatch_index(*hue), ix);
        }
        assert_eq!(swatch_index(165.0), 3);
        assert_eq!(swatch_index(220.0), 1);
        assert_eq!(swatch_index(355.0), 2);
        assert_eq!(swatch_index(-310.0), 0);
        assert_eq!(swatch_index(f64::NAN), 0);
    }

    #[test]
    fn priority_index_maps_known_classes_and_hides_custom_ones() {
        assert_eq!(priority_index(None), 0);
        assert_eq!(priority_index(Some(PRIORITY_LOW)), 1);
        assert_eq!(priority_index(Some(PRIORITY_HIGH)), 5);
        assert_eq!(priority_index(Some(PRIORITY_REALTIME)), 6);
        assert_eq!(priority_index(Some(0x1234)), PRIORITY_OPTIONS.len());
    }

    #[test]
    fn sort_columns_hold_every_key_once_after_the_checkbox_column() {
        assert_eq!(SORT_COLUMNS[0], None);
        for key in [
            CoreSortKey::Name,
            CoreSortKey::Hw,
            CoreSortKey::Cpu,
            CoreSortKey::Gpu,
            CoreSortKey::Mem,
            CoreSortKey::Power,
            CoreSortKey::Group,
        ] {
            assert_eq!(SORT_COLUMNS.iter().filter(|k| **k == Some(key)).count(), 1);
        }
    }

    #[test]
    fn model_clears_the_readouts_even_at_minimum_height() {
        let bounds = Bounds::new(point(px(20.), px(30.)), size(px(428.), px(236.)));
        let area = cpu_model_area(bounds);
        assert!(area.origin.y >= bounds.origin.y + px(82.));
        assert!(area.origin.y + area.size.height <= bounds.origin.y + bounds.size.height - px(18.));
        assert_eq!(hit_test_cpu_die(bounds, point(px(205.), px(70.))), None);
    }

    #[test]
    fn cpu_stage_preserves_both_die_targets_as_the_tower_grows() {
        let meta = cpu_meta();
        for (w, h) in [(380., 236.), (424., 284.), (708., 448.), (900., 505.)] {
            let bounds = Bounds::new(point(px(90.), px(127.)), size(px(w), px(h)));
            let area = cpu_model_area(bounds);
            assert!(area.origin.y >= bounds.origin.y + px(36.));
            assert!(area.origin.y + area.size.height <= bounds.origin.y + px(h - 20.));
            if h >= 284. {
                assert!(area.size.height >= px(h - 57.));
            }
            let dst = compute_fitted_bounds(area, meta.width as f32, meta.height as f32);
            for (index, rect) in [(0, meta.ccd0_box), (1, meta.ccd1_box)] {
                let hit = compute_subrect_bounds(dst, rect);
                let middle = point(
                    hit.origin.x + hit.size.width * 0.5,
                    hit.origin.y + hit.size.height * 0.5,
                );
                assert_eq!(hit_test_cpu_die(bounds, middle), Some(index));
            }
            for y in [12., 30., h - 9.] {
                assert_eq!(hit_test_cpu_die(bounds, point(px(90. + w * 0.5), px(127. + y))), None);
            }
        }
    }

    #[test]
    fn model_area_is_centered_at_46_percent_of_the_stage() {
        let area = cpu_model_area(Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(600.))));
        let x: f32 = area.origin.x.into();
        let w: f32 = area.size.width.into();
        assert!((x + w / 2.0 - 460.0).abs() < 0.01);
    }

    #[test]
    fn narrow_process_views_do_not_strand_one_core_per_cluster() {
        assert_eq!(mask_columns(400., 16, false), 16);
        assert_eq!(mask_columns(360., 16, false), 8);
        assert_eq!(mask_columns(400., 16, true), 8);
        for count in 1..=128 {
            for width in [200., 320., 400., 528., 768., 1024.] {
                let cols = mask_columns(width, count, false);
                assert!((1..=count).contains(&cols));
                assert!(mask_cell_width(width, cols) >= 18.);
            }
        }
    }

    #[test]
    fn mask_cells_fit_the_column_and_cap_at_44() {
        // 16 cells in a 600 px column: (600 - 32 - 15 * 4) / 16 = 31.75, and the row fits.
        let w = mask_cell_width(600.0, 16);
        assert!((w - 31.75).abs() < 0.01);
        assert!(16.0 * w + 15.0 * CELL_GAP + 2.0 * PANEL_PAD <= 600.0 + 0.01);
        assert_eq!(mask_cell_width(2000.0, 16), 44.0);
        assert_eq!(mask_cell_width(0.0, 16), 44.0);
    }
}
