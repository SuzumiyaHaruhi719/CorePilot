//! Control Nexus, sections 02 and 03: grouped process table and flat details table.
//!
//! - Rows stay virtualized (`v_virtual_list`, uniform 36 px slots), so a frame costs only the
//!   visible rows even with 800+ processes.
//! - `EfTableHead` and every row share one column spec (widths, gap spacers, scrollbar gutter).
//! - Filtering, grouping and sorting run only in `rebuild_rows`, never inside `render`.
//! - Native 16 px process icons are decoded off the UI thread in batches of 12 into a 256-entry
//!   LRU cache.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use corepilot_core::process::ProcInfo;
use corepilot_core::sampler;
use corepilot_core::store::{GroupRule, ListKind, OsdTarget};
use corepilot_core::topology::CpuTopology;
use corepilot_core::win_util;
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfCells, EfChip, EfColumn, EfConfirmBar,
    EfEmpty, EfHue, EfIconButton, EfInput, EfMenu, EfMenuItem, EfPanel, EfScrim, EfSparkline,
    EfStat, EfTab, EfTableHead, EfTableRow, EfTabs, EfText, EfTone, IconButtonKind, TabsKind,
    ef_text, shape,
};
use corepilot_theme::{EndfieldIcon, Lang, endfield_icon, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, ElementId, Entity, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, RenderImage, SharedString, Size, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, canvas, div, img, px, relative, size,
};

use crate::app_model::{CorePilotGlobal, HardwareUnit, NavTarget};

/// Uniform virtual-list slot height.
const ROW_HEIGHT_PX: f32 = 36.0;
/// Right gutter on the header and every row slot, kept clear for the overlay scrollbar.
const SCROLLBAR_GUTTER_PX: f32 = 12.0;
const MAX_ICON_CACHE: usize = 256;
const ICON_BATCH_SIZE: usize = 12;
/// Process icon size in rows and in the inspector.
const ICON_PX: f32 = 16.0;
/// Leading slot of the name cell in grouped mode (holds the group expand mark).
const LEAD_SLOT_PX: f32 = 16.0;
/// Extra indent of child rows under an expanded group.
const CHILD_INDENT_PX: f32 = 16.0;
/// Gap between name cell items.
const NAME_GAP_PX: f32 = 6.0;
/// Column chooser height (one row of 20 px chips).
const CHOOSER_H_PX: f32 = 20.0;
/// Context menu footprint used to clamp it inside the window.
const MENU_W_PX: f32 = 204.0;
const MENU_H_PX: f32 = 264.0;
/// Blinks of the flicker on a load value that leaves the ok level (G3: threshold crossed).
const LOAD_BLINKS: u8 = 3;
/// Length of that flicker.
const LOAD_FLICKER_MS: u64 = 2 * LOAD_BLINKS as u64 * dur::BLINK;

// Column widths shared by `EfTableHead` and every row.
const COL_W_PID: f32 = 54.0;
const COL_W_USER: f32 = 80.0;
const COL_W_CPU: f32 = 72.0;
const COL_W_TIME: f32 = 64.0;
const COL_W_MEM: f32 = 78.0;
const COL_W_GPU: f32 = 68.0;
const COL_W_ENGINE: f32 = 88.0;
const COL_W_VRAM: f32 = 68.0;
const COL_W_POWER: f32 = 58.0;
const COL_W_HDL: f32 = 52.0;
const COL_W_THR: f32 = 46.0;
const COL_W_ARCH: f32 = 46.0;
const COL_W_ACT: f32 = 136.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ProcCol {
    Pid,
    User,
    Cpu,
    CpuTime,
    Mem,
    Gpu,
    Engine,
    Vram,
    Power,
    Handles,
    Threads,
    Platform,
}

impl ProcCol {
    const ALL: [Self; 12] = [
        Self::Pid,
        Self::User,
        Self::Cpu,
        Self::CpuTime,
        Self::Mem,
        Self::Gpu,
        Self::Engine,
        Self::Vram,
        Self::Power,
        Self::Handles,
        Self::Threads,
        Self::Platform,
    ];

    const fn width(self) -> f32 {
        match self {
            Self::Pid => COL_W_PID,
            Self::User => COL_W_USER,
            Self::Cpu => COL_W_CPU,
            Self::CpuTime => COL_W_TIME,
            Self::Mem => COL_W_MEM,
            Self::Gpu => COL_W_GPU,
            Self::Engine => COL_W_ENGINE,
            Self::Vram => COL_W_VRAM,
            Self::Power => COL_W_POWER,
            Self::Handles => COL_W_HDL,
            Self::Threads => COL_W_THR,
            Self::Platform => COL_W_ARCH,
        }
    }

    const fn sort_col(self) -> Option<SortCol> {
        match self {
            Self::Pid => Some(SortCol::Pid),
            Self::User => Some(SortCol::User),
            Self::Cpu => Some(SortCol::Cpu),
            Self::CpuTime => Some(SortCol::CpuTime),
            Self::Mem => Some(SortCol::Mem),
            Self::Gpu => Some(SortCol::Gpu),
            Self::Engine => None,
            Self::Vram => Some(SortCol::GpuMem),
            Self::Power => Some(SortCol::Power),
            Self::Handles => Some(SortCol::Handles),
            Self::Threads => Some(SortCol::Threads),
            Self::Platform => Some(SortCol::Platform),
        }
    }

    const fn right_aligned(self) -> bool {
        !matches!(self, Self::User | Self::Engine | Self::Platform)
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Pid => "pid",
            Self::User => "user",
            Self::Cpu => "cpu",
            Self::CpuTime => "cpuTime",
            Self::Mem => "mem",
            Self::Gpu => "gpu",
            Self::Engine => "engine",
            Self::Vram => "vram",
            Self::Power => "power",
            Self::Handles => "handles",
            Self::Threads => "threads",
            Self::Platform => "platform",
        }
    }

    fn from_key(s: &str) -> Option<Self> {
        match s {
            "pid" => Some(Self::Pid),
            "user" => Some(Self::User),
            "cpu" => Some(Self::Cpu),
            "cpuTime" => Some(Self::CpuTime),
            "mem" => Some(Self::Mem),
            "gpu" => Some(Self::Gpu),
            "engine" => Some(Self::Engine),
            "vram" => Some(Self::Vram),
            "power" => Some(Self::Power),
            "handles" => Some(Self::Handles),
            "threads" => Some(Self::Threads),
            "platform" => Some(Self::Platform),
            _ => None,
        }
    }

    const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Pid, _) => "PID",
            (Self::User, Lang::Zh) => "用户",
            (Self::User, Lang::En) => "USER",
            (Self::Cpu, _) => "CPU",
            (Self::CpuTime, Lang::Zh) => "CPU时间",
            (Self::CpuTime, Lang::En) => "CPU TIME",
            (Self::Mem, Lang::Zh) => "内存",
            (Self::Mem, Lang::En) => "MEM",
            (Self::Gpu, _) => "GPU",
            (Self::Engine, Lang::Zh) => "GPU引擎",
            (Self::Engine, Lang::En) => "ENGINE",
            (Self::Vram, Lang::Zh) => "显存",
            (Self::Vram, Lang::En) => "VRAM",
            (Self::Power, Lang::Zh) => "功耗",
            (Self::Power, Lang::En) => "PWR",
            (Self::Handles, Lang::Zh) => "句柄",
            (Self::Handles, Lang::En) => "HDL",
            (Self::Threads, Lang::Zh) => "线程",
            (Self::Threads, Lang::En) => "THR",
            (Self::Platform, Lang::Zh) => "平台",
            (Self::Platform, Lang::En) => "ARCH",
        }
    }
}

fn default_grouped_cols() -> Vec<ProcCol> {
    vec![
        ProcCol::Cpu,
        ProcCol::Gpu,
        ProcCol::Engine,
        ProcCol::Mem,
        ProcCol::Power,
        ProcCol::Threads,
    ]
}

fn default_details_cols() -> Vec<ProcCol> {
    vec![
        ProcCol::Pid,
        ProcCol::User,
        ProcCol::Cpu,
        ProcCol::Gpu,
        ProcCol::CpuTime,
        ProcCol::Mem,
        ProcCol::Vram,
        ProcCol::Power,
        ProcCol::Handles,
        ProcCol::Threads,
        ProcCol::Platform,
    ]
}

// Windows priority class constants matching `affinity::set_priority`.
const PRIORITY_LOW: u32 = 0x0000_0040;
const PRIORITY_BELOW_NORMAL: u32 = 0x0000_4000;
const PRIORITY_NORMAL: u32 = 0x0000_0020;
const PRIORITY_ABOVE_NORMAL: u32 = 0x0000_8000;
const PRIORITY_HIGH: u32 = 0x0000_0080;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProcViewMode {
    /// Section 02: Grouped by friendly description / exe name with expandable children.
    Grouped,
    /// Section 03: Flat 11-column sortable Details table.
    Details,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProcQuickFilter {
    All,
    HighLoad,
    GpuActive,
    AffinityManaged,
}

impl ProcQuickFilter {
    const ALL: [Self; 4] = [
        Self::All,
        Self::HighLoad,
        Self::GpuActive,
        Self::AffinityManaged,
    ];

    const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::All, Lang::Zh) => "全部",
            (Self::All, Lang::En) => "ALL",
            (Self::HighLoad, Lang::Zh) => "高负载",
            (Self::HighLoad, Lang::En) => "HIGH CPU",
            (Self::GpuActive, Lang::Zh) => "游戏/GPU",
            (Self::GpuActive, Lang::En) => "GPU",
            (Self::AffinityManaged, Lang::Zh) => "已绑定核",
            (Self::AffinityManaged, Lang::En) => "AFFINITY",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SortCol {
    Name,
    Pid,
    User,
    Cpu,
    CpuTime,
    Mem,
    Gpu,
    GpuMem,
    Power,
    Handles,
    Threads,
    Platform,
}

#[derive(Clone)]
struct RowContextMenu {
    pos: Point<Pixels>,
    src: RowSrc,
}

/// What a row stands for, shared by its handlers and its context menu (refcount bumps, no string copies).
#[derive(Clone)]
enum RowSrc {
    /// Process `.1` of roster snapshot `.0`.
    Proc(Arc<Vec<ProcInfo>>, usize),
    Group(Rc<GroupHeaderData>),
}

impl RowSrc {
    fn pid(&self) -> u32 {
        match self {
            Self::Proc(procs, ix) => procs[*ix].pid,
            Self::Group(g) => g.primary_pid,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Proc(procs, ix) => &procs[*ix].name,
            Self::Group(g) => &g.primary_name,
        }
    }

    fn user(&self) -> Option<&str> {
        match self {
            Self::Proc(procs, ix) => procs[*ix].user.as_deref(),
            Self::Group(g) => g.primary_user.as_deref(),
        }
    }

    fn exe_path(&self) -> Option<&str> {
        match self {
            Self::Proc(procs, ix) => procs[*ix].exe_path.as_deref(),
            Self::Group(g) => g.exe_path.as_deref(),
        }
    }

    fn settable(&self) -> bool {
        match self {
            Self::Proc(procs, ix) => procs[*ix].settable,
            Self::Group(g) => g.settable,
        }
    }

    /// Group key and expanded flag on group rows.
    fn group(&self) -> Option<(&str, bool)> {
        match self {
            Self::Proc(..) => None,
            Self::Group(g) => Some((&g.group_key, g.expanded)),
        }
    }
}

/// Async mutation in flight; the matching inspector button shows `.busy(true)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BusyKind {
    Restart,
    End,
    /// Priority class being applied.
    Prio(u32),
    Aff,
    Reveal,
}

struct GroupHeaderData {
    group_key: String,
    /// Stable element-id key derived from `group_key` (the primary PID changes with the sort).
    row_key: u64,
    label: SharedString,
    primary_pid: u32,
    primary_name: String,
    primary_user: Option<String>,
    exe_path: Option<String>,
    gpu_engine: Option<String>,
    gpu_engines: Vec<(String, f32)>,
    affinity_badge: Option<SharedString>,
    count: usize,
    expanded: bool,
    settable: bool,
    cpu: f32,
    cpu_time: u64,
    gpu: f32,
    gpu_mem: Option<u64>,
    mem: u64,
    power: f32,
    handles: u32,
    threads: u32,
    platform: Option<String>,
}

enum DisplayRow {
    GroupHeader(Rc<GroupHeaderData>),
    Process {
        proc_idx: usize,
        affinity_badge: Option<SharedString>,
        indented: bool,
        parent_group: Option<String>,
    },
}

#[derive(Clone)]
struct PendingConfirm {
    pid: u32,
    name: String,
    is_restart: bool,
    is_system_account: bool,
}

pub struct NexusProcsView {
    mode: ProcViewMode,
    search_input: Entity<InputState>,
    search_query: String,
    quick_filter: ProcQuickFilter,
    sort_col: SortCol,
    sort_asc: bool,

    /// Configurable visible columns per mode (`procCols` column chooser!).
    grouped_cols: Vec<ProcCol>,
    details_cols: Vec<ProcCol>,
    col_chooser_open: bool,

    topo: CpuTopology,
    raw_procs: Arc<Vec<ProcInfo>>,
    last_proc_gen: u64,
    total_groups: usize,
    expanded_groups: HashSet<String>,
    /// When each group was last expanded; its children `enter` only within `dur::ENTER` of it.
    group_expanded_at: HashMap<String, Instant>,
    /// Load level (see `load_level`) of each visible row's CPU (`false`) and GPU (`true`) value.
    load_levels: HashMap<(u64, bool), u8>,
    /// Values that just crossed out of the ok level; their text flickers once (G3).
    load_flash: HashMap<(u64, bool), Instant>,

    /// Cached lowercase exe -> affinity rule badge name (updated only on init & `StoreSection::Groups`).
    affinity_map: HashMap<String, SharedString>,
    /// Cached affinity groups (synced on init & `StoreSection::Groups`; zero lock in `render_inspector`).
    cached_groups: Vec<GroupRule>,
    /// Cached lowercase OSD-whitelisted exe names (synced on init, add & `StoreSection::OsdTargets`).
    cached_osd_white: HashSet<String>,

    /// Pre-filtered, pre-sorted virtualized display rows (never rebuilt inside `render`).
    rows: Vec<DisplayRow>,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    scroll_handle: VirtualListScrollHandle,

    /// Swap direction of the list for the last quick-filter change (G3 tab switch).
    filter_dir: SwapDir,

    selected_pid: Option<u32>,
    /// Previously inspected process and when it was deselected; it leaves over `dur::LEAVE`.
    inspector_prev: Option<(ProcInfo, Instant)>,
    /// 60-sample rolling CPU% trace for the currently selected PID.
    selected_cpu_trace: VecDeque<f32>,
    /// The trace as handed to the sparkline; rebuilt only when a sample lands (keeps its plot cache).
    trace_points: Arc<[f32]>,
    /// Draft affinity mask edited in the per-CPU grid inside the inspector.
    affinity_draft: Option<(u32, u64)>,
    context_menu: motion::Lingering<RowContextMenu>,
    pending_confirm: motion::Lingering<PendingConfirm>,
    action_feedback: Option<(SharedString, bool)>,
    /// Bumped with every feedback message so its chip flickers in again, even for a repeated text.
    feedback_epoch: u64,

    /// Active async mutation `(pid, kind)`.
    busy_action: Option<(u32, BusyKind)>,

    // Bounded 256-entry native 16x16 process icon cache (decoded off UI thread), with the
    // `icon_tick` of the list frame that last showed each icon for LRU eviction.
    icon_cache: HashMap<String, (Option<Arc<RenderImage>>, u64)>,
    icon_tick: u64,
    icon_queued: HashSet<String>,
    icon_pending_queue: VecDeque<String>,
    pending_drop_images: Vec<Arc<RenderImage>>,
    icon_task: Option<Task<()>>,

    _subscriptions: Vec<Subscription>,
}

impl NexusProcsView {
    pub fn new(initial_mode: ProcViewMode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx));

        let sub = cx.subscribe_in(&search_input, window, |this, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let next = state.read(cx).value().to_string();
                if this.search_query != next {
                    this.search_query = next;
                    this.rebuild_rows();
                    cx.notify();
                }
            }
        });

        let raw_procs = sampler::proc_snapshot_cached();
        let last_proc_gen = sampler::proc_generation();
        let affinity_map = build_affinity_map(cx);
        let rt = CorePilotGlobal::runtime(cx);
        let cached_groups = rt.groups().groups;
        let cached_osd_white: HashSet<String> = rt
            .osd_targets()
            .targets
            .into_iter()
            .filter(|t| t.list == ListKind::White)
            .map(|t| t.name.to_lowercase())
            .collect();
        let topo = win_util::get_topology(&rt.app_state());
        let saved_cols: Vec<ProcCol> = rt
            .settings()
            .proc_cols
            .iter()
            .filter_map(|k| ProcCol::from_key(k))
            .collect();
        let grouped_cols = if saved_cols.is_empty() {
            default_grouped_cols()
        } else {
            saved_cols
        };

        let mut view = Self {
            mode: initial_mode,
            search_input,
            search_query: String::new(),
            quick_filter: ProcQuickFilter::All,
            sort_col: SortCol::Cpu,
            sort_asc: false,
            grouped_cols,
            details_cols: default_details_cols(),
            col_chooser_open: false,
            topo,
            raw_procs,
            last_proc_gen,
            total_groups: 0,
            expanded_groups: HashSet::new(),
            group_expanded_at: HashMap::new(),
            load_levels: HashMap::new(),
            load_flash: HashMap::new(),
            affinity_map,
            cached_groups,
            cached_osd_white,
            rows: Vec::new(),
            row_sizes: Rc::new(Vec::new()),
            scroll_handle: VirtualListScrollHandle::new(),
            filter_dir: SwapDir::Forward,
            selected_pid: None,
            inspector_prev: None,
            selected_cpu_trace: VecDeque::with_capacity(60),
            trace_points: Arc::from([]),
            affinity_draft: None,
            context_menu: motion::Lingering::new(),
            pending_confirm: motion::Lingering::new(),
            action_feedback: None,
            feedback_epoch: 0,
            busy_action: None,
            icon_cache: HashMap::with_capacity(64),
            icon_tick: 0,
            icon_queued: HashSet::with_capacity(32),
            icon_pending_queue: VecDeque::new(),
            pending_drop_images: Vec::new(),
            icon_task: None,
            _subscriptions: vec![sub],
        };
        view.rebuild_rows();
        view
    }

    pub fn reload_affinity_rules(&mut self, cx: &mut Context<Self>) {
        let affinity_map = build_affinity_map(cx);
        let groups = CorePilotGlobal::runtime(cx).groups().groups;
        // `assign_exe_to_group` already applied its own write; skip the echo of that change.
        if affinity_map == self.affinity_map && groups == self.cached_groups {
            return;
        }
        self.affinity_map = affinity_map;
        self.cached_groups = groups;
        self.rebuild_rows();
        cx.notify();
    }

    pub fn reload_osd_targets(&mut self, cx: &mut Context<Self>) {
        let next: HashSet<String> = CorePilotGlobal::runtime(cx)
            .osd_targets()
            .targets
            .into_iter()
            .filter(|t| t.list == ListKind::White)
            .map(|t| t.name.to_lowercase())
            .collect();
        if self.cached_osd_white != next {
            self.cached_osd_white = next;
            cx.notify();
        }
    }

    pub fn set_mode(&mut self, mode: ProcViewMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.rebuild_rows();
            cx.notify();
        }
    }

    /// Receive a fresh process roster snapshot when `proc_generation` increments.
    pub fn update_snapshot(&mut self, procs: Arc<Vec<ProcInfo>>, gen: u64, cx: &mut Context<Self>) {
        if gen == self.last_proc_gen && !self.raw_procs.is_empty() {
            return;
        }
        self.raw_procs = procs;
        self.last_proc_gen = gen;
        if let Some(sel) = self.selected_pid {
            let cpu = self
                .raw_procs
                .iter()
                .find(|p| p.pid == sel)
                .map(|p| p.cpu)
                .unwrap_or(0.0);
            if self.selected_cpu_trace.len() >= 60 {
                self.selected_cpu_trace.pop_front();
            }
            self.selected_cpu_trace.push_back(cpu);
            self.refresh_trace();
        }
        self.rebuild_rows();
        self.track_load_levels(cx.background_executor().now());
        cx.notify();
    }

    /// Records CPU/GPU values of the visible rows that left the ok level since the last
    /// snapshot (rows absent from the last snapshot never flash).
    fn track_load_levels(&mut self, now: Instant) {
        let window = Duration::from_millis(LOAD_FLICKER_MS);
        self.load_flash
            .retain(|_, at| now.saturating_duration_since(*at) < window);
        let mut levels = HashMap::with_capacity(self.rows.len() * 2);
        for row in &self.rows {
            let (key, cpu, gpu) = match row {
                DisplayRow::GroupHeader(hdr) => (hdr.row_key, hdr.cpu, hdr.gpu),
                DisplayRow::Process { proc_idx, .. } => match self.raw_procs.get(*proc_idx) {
                    Some(p) => (u64::from(p.pid), p.cpu, p.gpu),
                    None => continue,
                },
            };
            for (is_gpu, pct) in [(false, cpu), (true, gpu)] {
                let level = load_level(pct);
                if level > 0 && self.load_levels.get(&(key, is_gpu)) == Some(&0) {
                    self.load_flash.insert((key, is_gpu), now);
                }
                levels.insert((key, is_gpu), level);
            }
        }
        self.load_levels = levels;
    }

    /// Rebuilds the sparkline points from the trace (a lone sample is drawn as a flat line).
    fn refresh_trace(&mut self) {
        self.trace_points = match self.selected_cpu_trace.len() {
            1 => Arc::from([self.selected_cpu_trace[0]; 2]),
            _ => self.selected_cpu_trace.iter().copied().collect(),
        };
    }

    fn select_pid(&mut self, pid: Option<u32>, cx: &mut Context<Self>) {
        if self.selected_pid != pid {
            self.remember_inspected(cx);
            self.selected_pid = pid;
            self.selected_cpu_trace.clear();
            self.affinity_draft = None;
            if let Some(p_id) = pid {
                if let Some(p) = self.raw_procs.iter().find(|p| p.pid == p_id) {
                    self.selected_cpu_trace.push_back(p.cpu);
                    self.affinity_draft = Some((p_id, p.affinity));
                }
            }
            self.refresh_trace();
        }
        self.context_menu.set(None);
        cx.notify();
    }

    /// Keeps the process being deselected so the inspector can play its leave.
    fn remember_inspected(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        self.inspector_prev = self.selected_proc().map(|p| (p.clone(), now));
    }

    fn active_cols(&self) -> &[ProcCol] {
        match self.mode {
            ProcViewMode::Grouped => &self.grouped_cols,
            ProcViewMode::Details => &self.details_cols,
        }
    }

    fn toggle_col(&mut self, col: ProcCol, cx: &mut Context<Self>) {
        let list = match self.mode {
            ProcViewMode::Grouped => &mut self.grouped_cols,
            ProcViewMode::Details => &mut self.details_cols,
        };
        if let Some(pos) = list.iter().position(|&c| c == col) {
            if list.len() > 1 {
                list.remove(pos);
            }
        } else {
            let mut next = Vec::with_capacity(list.len() + 1);
            for c in ProcCol::ALL {
                if c == col || list.contains(&c) {
                    next.push(c);
                }
            }
            *list = next;
        }
        if matches!(self.mode, ProcViewMode::Grouped) {
            let persisted: Vec<String> = self
                .grouped_cols
                .iter()
                .map(|c| c.key().to_string())
                .collect();
            CorePilotGlobal::runtime(cx).update_settings(|s| {
                s.proc_cols = persisted;
            });
        }
        cx.notify();
    }

    fn assign_exe_to_group(&mut self, exe_name: String, group_id: String, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let exe = exe_name.trim().to_lowercase();
        if exe.is_empty() {
            return;
        }
        let mut group_title = String::new();
        rt.update_groups(|st| {
            for g in &mut st.groups {
                if g.id == group_id {
                    group_title = g.name.clone();
                    if !g.patterns.iter().any(|p| p.eq_ignore_ascii_case(&exe)) {
                        g.patterns.push(exe.clone());
                    }
                } else {
                    g.patterns.retain(|p| !p.eq_ignore_ascii_case(&exe));
                }
            }
        });
        self.affinity_map = build_affinity_map(cx);
        self.cached_groups = CorePilotGlobal::runtime(cx).groups().groups;
        self.rebuild_rows();
        self.set_feedback(
            format!(
                "{} 「{}」: {exe}",
                tf(lang, "已分配至核心分组", "Assigned to group"),
                group_title
            ),
            true,
        );
        cx.notify();
    }

    fn set_feedback(&mut self, msg: impl Into<SharedString>, ok: bool) {
        self.action_feedback = Some((msg.into(), ok));
        self.feedback_epoch = self.feedback_epoch.wrapping_add(1);
    }

    fn toggle_sort(&mut self, col: SortCol, cx: &mut Context<Self>) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = matches!(col, SortCol::Name | SortCol::User | SortCol::Platform);
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn toggle_group(&mut self, key: String, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let enter = Duration::from_millis(dur::ENTER);
        self.group_expanded_at
            .retain(|_, at| now.saturating_duration_since(*at) < enter);
        if !self.expanded_groups.remove(&key) {
            self.expanded_groups.insert(key.clone());
            self.group_expanded_at.insert(key, now);
        }
        self.rebuild_rows();
        cx.notify();
    }

    /// Whether the CPU and GPU values of row `key` are inside their threshold flicker.
    fn flash_of(&self, key: u64, now: Instant) -> (bool, bool) {
        let window = Duration::from_millis(LOAD_FLICKER_MS);
        let on = |gpu: bool| {
            self.load_flash
                .get(&(key, gpu))
                .is_some_and(|at| now.saturating_duration_since(*at) < window)
        };
        (on(false), on(true))
    }

    #[inline]
    fn affinity_badge_for(&self, exe_name: &str) -> Option<SharedString> {
        if self.affinity_map.is_empty() {
            return None;
        }
        self.affinity_map.get(&exe_name.to_lowercase()).cloned()
    }

    fn rebuild_rows(&mut self) {
        let q = self.search_query.trim().to_lowercase();
        let qf = self.quick_filter;
        let q_pid: Option<u32> = if !q.is_empty() && q.bytes().all(|b| b.is_ascii_digit()) {
            q.parse::<u32>().ok()
        } else {
            None
        };

        let filtered: Vec<(usize, &ProcInfo)> = self
            .raw_procs
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                let q_ok = q.is_empty()
                    || contains_ignore_ascii_case(&p.name, &q)
                    || q_pid == Some(p.pid)
                    || (q.bytes().all(|b| b.is_ascii_digit()) && p.pid.to_string().contains(&q))
                    || p.description
                        .as_deref()
                        .is_some_and(|d| contains_ignore_ascii_case(d, &q))
                    || p.user
                        .as_deref()
                        .is_some_and(|u| contains_ignore_ascii_case(u, &q));
                if !q_ok {
                    return false;
                }
                match qf {
                    ProcQuickFilter::All => true,
                    ProcQuickFilter::HighLoad => p.cpu >= 1.5 || p.mem >= 512 * 1024 * 1024,
                    ProcQuickFilter::GpuActive => {
                        p.gpu >= 0.5 || p.gpu_mem.is_some_and(|b| b >= 32 * 1024 * 1024)
                    }
                    ProcQuickFilter::AffinityManaged => {
                        !self.affinity_map.is_empty()
                            && self.affinity_map.contains_key(&p.name.to_lowercase())
                    }
                }
            })
            .collect();

        self.rows.clear();

        match self.mode {
            ProcViewMode::Details => {
                let mut list = filtered;
                let col = self.sort_col;
                let asc = self.sort_asc;
                list.sort_by(|(_, a), (_, b)| compare_procs(a, b, col, asc));
                self.total_groups = list.len();
                self.rows.reserve(list.len());
                for (proc_idx, p) in list {
                    let badge = self.affinity_badge_for(&p.name);
                    self.rows.push(DisplayRow::Process {
                        proc_idx,
                        affinity_badge: badge,
                        indented: false,
                        parent_group: None,
                    });
                }
            }
            ProcViewMode::Grouped => {
                struct GroupAcc<'a> {
                    key: String,
                    label: String,
                    items: Vec<(usize, &'a ProcInfo)>,
                    cpu: f32,
                    cpu_time: u64,
                    gpu: f32,
                    gpu_mem: u64,
                    mem: u64,
                    power: f32,
                    handles: u32,
                    threads: u32,
                    settable: bool,
                    exe_path: Option<String>,
                    gpu_engine: Option<String>,
                    platform: Option<String>,
                    affinity_badge: Option<SharedString>,
                }

                let mut map: HashMap<String, usize> = HashMap::with_capacity(filtered.len() / 2 + 8);
                let mut groups: Vec<GroupAcc<'_>> = Vec::with_capacity(filtered.len() / 2 + 8);

                // Group by executable name (origin/main parity) while showing friendly description!
                for (proc_idx, p) in filtered {
                    let key = p.name.to_lowercase();
                    let display = p
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(p.name.as_str());
                    let badge = if self.affinity_map.is_empty() {
                        None
                    } else {
                        self.affinity_map.get(&key).cloned()
                    };
                    if let Some(&idx) = map.get(&key) {
                        let g = &mut groups[idx];
                        g.cpu += p.cpu;
                        g.cpu_time = g.cpu_time.saturating_add(p.cpu_time);
                        g.gpu += p.gpu;
                        g.gpu_mem = g.gpu_mem.saturating_add(p.gpu_mem.unwrap_or(0));
                        g.mem = g.mem.saturating_add(p.mem);
                        g.power += p.power;
                        g.handles = g.handles.saturating_add(p.handles);
                        g.threads = g.threads.saturating_add(p.threads);
                        g.settable |= p.settable;
                        if g.exe_path.is_none() && p.exe_path.is_some() {
                            g.exe_path = p.exe_path.clone();
                        }
                        if g.gpu_engine.is_none() && p.gpu_engine.is_some() {
                            g.gpu_engine = p.gpu_engine.clone();
                        }
                        if g.platform.is_none() && p.platform.is_some() {
                            g.platform = p.platform.clone();
                        }
                        if g.affinity_badge.is_none() && badge.is_some() {
                            g.affinity_badge = badge;
                        }
                        g.items.push((proc_idx, p));
                    } else {
                        let idx = groups.len();
                        map.insert(key.clone(), idx);
                        groups.push(GroupAcc {
                            key,
                            label: display.to_string(),
                            cpu: p.cpu,
                            cpu_time: p.cpu_time,
                            gpu: p.gpu,
                            gpu_mem: p.gpu_mem.unwrap_or(0),
                            mem: p.mem,
                            power: p.power,
                            handles: p.handles,
                            threads: p.threads,
                            settable: p.settable,
                            exe_path: p.exe_path.clone(),
                            gpu_engine: p.gpu_engine.clone(),
                            platform: p.platform.clone(),
                            affinity_badge: badge,
                            items: vec![(proc_idx, p)],
                        });
                    }
                }

                self.total_groups = groups.len();

                let col = self.sort_col;
                let asc = self.sort_asc;
                groups.sort_by(|a, b| {
                    let ord = match col {
                        SortCol::Name => cmp_ignoring_case(&a.label, &b.label),
                        SortCol::Pid => a.items[0].1.pid.cmp(&b.items[0].1.pid),
                        SortCol::User => cmp_ignoring_case(
                            a.items[0].1.user.as_deref().unwrap_or(""),
                            b.items[0].1.user.as_deref().unwrap_or(""),
                        ),
                        SortCol::Cpu => a.cpu.total_cmp(&b.cpu),
                        SortCol::CpuTime => a.cpu_time.cmp(&b.cpu_time),
                        SortCol::Gpu => a.gpu.total_cmp(&b.gpu),
                        SortCol::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
                        SortCol::Mem => a.mem.cmp(&b.mem),
                        SortCol::Power => a.power.total_cmp(&b.power),
                        SortCol::Handles => a.handles.cmp(&b.handles),
                        SortCol::Threads => a.threads.cmp(&b.threads),
                        SortCol::Platform => a
                            .platform
                            .as_deref()
                            .unwrap_or("")
                            .cmp(b.platform.as_deref().unwrap_or("")),
                    };
                    let directed = if asc { ord } else { ord.reverse() };
                    directed.then_with(|| a.key.cmp(&b.key))
                });

                let auto_expand_search = !q.is_empty();
                for mut g in groups {
                    if g.items.len() == 1 {
                        let (proc_idx, p0) = g.items[0];
                        let badge = self.affinity_badge_for(&p0.name);
                        self.rows.push(DisplayRow::Process {
                            proc_idx,
                            affinity_badge: badge,
                            indented: false,
                            parent_group: None,
                        });
                    } else {
                        // Sort children inside each group by the active sort column!
                        g.items.sort_by(|(_, a), (_, b)| compare_procs(a, b, col, asc));
                        let primary = g.items[0].1;
                        let expanded = auto_expand_search || self.expanded_groups.contains(&g.key);
                        let merged_engines = merge_gpu_engines(&g.items);
                        self.rows.push(DisplayRow::GroupHeader(Rc::new(GroupHeaderData {
                            row_key: group_row_key(&g.key),
                            group_key: g.key.clone(),
                            label: SharedString::from(g.label),
                            primary_pid: primary.pid,
                            primary_name: primary.name.clone(),
                            primary_user: primary.user.clone(),
                            exe_path: g.exe_path,
                            gpu_engine: g.gpu_engine,
                            gpu_engines: merged_engines,
                            affinity_badge: g.affinity_badge,
                            count: g.items.len(),
                            expanded,
                            settable: g.settable,
                            cpu: g.cpu.min(100.0),
                            cpu_time: g.cpu_time,
                            gpu: g.gpu.min(100.0),
                            gpu_mem: (g.gpu_mem > 0).then_some(g.gpu_mem),
                            mem: g.mem,
                            power: g.power,
                            handles: g.handles,
                            threads: g.threads,
                            platform: g.platform,
                        })));
                        if expanded {
                            for (proc_idx, child) in g.items {
                                let badge = self.affinity_badge_for(&child.name);
                                self.rows.push(DisplayRow::Process {
                                    proc_idx,
                                    affinity_badge: badge,
                                    indented: true,
                                    parent_group: Some(g.key.clone()),
                                });
                            }
                        }
                    }
                }
            }
        }

        let sizes = vec![size(px(0.), px(ROW_HEIGHT_PX)); self.rows.len()];
        self.row_sizes = Rc::new(sizes);
    }

    fn enqueue_icons(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let mut added = false;
        for path in paths {
            if !self.icon_cache.contains_key(&path) && self.icon_queued.insert(path.clone()) {
                self.icon_pending_queue.push_back(path);
                added = true;
            }
        }
        if added && self.icon_task.is_none() {
            self.pump_icon_queue(cx);
        }
    }

    fn pump_icon_queue(&mut self, cx: &mut Context<Self>) {
        if self.icon_pending_queue.is_empty() {
            self.icon_task = None;
            return;
        }
        let mut batch = Vec::with_capacity(ICON_BATCH_SIZE);
        for _ in 0..ICON_BATCH_SIZE {
            if let Some(p) = self.icon_pending_queue.pop_front() {
                batch.push(p);
            } else {
                break;
            }
        }
        if batch.is_empty() {
            self.icon_task = None;
            return;
        }

        self.icon_task = Some(cx.spawn(async move |this, cx| {
            let decoded: Vec<(String, Option<Arc<RenderImage>>)> = cx
                .background_spawn(async move {
                    batch
                        .into_iter()
                        .map(|path| {
                            let img = corepilot_core::process_icon::process_icon_rgba(&path)
                                .and_then(|(w, h, rgba)| rgba_to_render_image(w, h, rgba));
                            (path, img)
                        })
                        .collect()
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.icon_task = None;
                for (path, icon) in decoded {
                    this.icon_queued.remove(&path);
                    this.insert_icon_cache(path, icon);
                }
                cx.notify();
                if !this.icon_pending_queue.is_empty() {
                    this.pump_icon_queue(cx);
                }
            });
        }));
    }

    fn insert_icon_cache(&mut self, path: String, icon: Option<Arc<RenderImage>>) {
        if self.icon_cache.contains_key(&path) {
            return;
        }
        if self.icon_cache.len() >= MAX_ICON_CACHE {
            // ponytail: O(n) scan of 256 stamps per insert; a linked LRU if the cap grows.
            let oldest = self
                .icon_cache
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone());
            if let Some((Some(evicted), _)) = oldest.and_then(|k| self.icon_cache.remove(&k)) {
                self.pending_drop_images.push(evicted);
            }
        }
        self.icon_cache.insert(path, (icon, self.icon_tick));
    }

    fn selected_proc(&self) -> Option<&ProcInfo> {
        let pid = self.selected_pid?;
        self.raw_procs.iter().find(|p| p.pid == pid)
    }

    fn request_action(
        &mut self,
        pid: u32,
        name: String,
        user: Option<&str>,
        is_restart: bool,
        cx: &mut Context<Self>,
    ) {
        self.context_menu.set(None);
        self.pending_confirm.set(Some(PendingConfirm {
            pid,
            name,
            is_restart,
            is_system_account: is_system_service_user(user),
        }));
        cx.notify();
    }

    fn execute_confirmed_action(&mut self, cx: &mut Context<Self>) {
        if !self.pending_confirm.shown() {
            return;
        }
        let Some(confirm) = self.pending_confirm.get().cloned() else {
            return;
        };
        self.pending_confirm.set(None);
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let pid = confirm.pid;
        let name = confirm.name;
        let is_restart = confirm.is_restart;
        let busy = (pid, if is_restart { BusyKind::Restart } else { BusyKind::End });
        self.busy_action = Some(busy);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = if is_restart {
                let handle = rt.spawn_bg(async move { win_util::restart_task(pid).await });
                match handle.await {
                    Ok(r) => r,
                    Err(e) => Err(corepilot_core::CoreError::Msg(e.to_string())),
                }
            } else {
                cx.background_spawn(async move { win_util::end_task(pid) })
                    .await
            };

            let _ = this.update(cx, |this, cx| {
                this.finish_busy(busy);
                match res {
                    Ok(()) => {
                        let msg = if is_restart {
                            format!(
                                "{}: {} (PID {})",
                                tf(lang, "已重启任务", "Restarted"),
                                name,
                                pid
                            )
                        } else {
                            format!(
                                "{}: {} (PID {})",
                                tf(lang, "已结束任务", "Terminated"),
                                name,
                                pid
                            )
                        };
                        this.set_feedback(msg, true);
                        if !is_restart && this.selected_pid == Some(pid) {
                            this.remember_inspected(cx);
                            this.selected_pid = None;
                        }
                    }
                    Err(err) => this.set_feedback(err.to_string(), false),
                }
                sampler::touch_proc_demand(&rt.app_state());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Clears the busy mark unless a later action has replaced it.
    fn finish_busy(&mut self, busy: (u32, BusyKind)) {
        if self.busy_action == Some(busy) {
            self.busy_action = None;
        }
    }

    fn apply_priority(&mut self, pid: u32, class: u32, label: &'static str, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let busy = (pid, BusyKind::Prio(class));
        self.busy_action = Some(busy);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { win_util::set_priority(pid, class) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_busy(busy);
                match res {
                    Ok(()) => this.set_feedback(
                        format!(
                            "{} (PID {pid} → {label})",
                            tf(lang, "优先级已应用", "Priority updated")
                        ),
                        true,
                    ),
                    Err(e) => this.set_feedback(e.to_string(), false),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_affinity(&mut self, pid: u32, mask: u64, label: String, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let busy = (pid, BusyKind::Aff);
        self.busy_action = Some(busy);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { win_util::set_affinity(pid, mask) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_busy(busy);
                match res {
                    Ok(()) => this.set_feedback(
                        format!(
                            "{} (PID {pid} → {label})",
                            tf(lang, "CPU 亲和已应用", "Affinity updated")
                        ),
                        true,
                    ),
                    Err(e) => this.set_feedback(e.to_string(), false),
                }
                sampler::touch_proc_demand(&rt.app_state());
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal_path(&mut self, pid: u32, path: String, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let busy = (pid, BusyKind::Reveal);
        self.busy_action = Some(busy);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let handle = rt.spawn_bg(async move { win_util::reveal_in_explorer(path).await });
            let res = match handle.await {
                Ok(r) => r,
                Err(e) => Err(corepilot_core::CoreError::Msg(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                this.finish_busy(busy);
                match res {
                    Ok(()) => this.set_feedback(
                        tf(lang, "已在资源管理器打开位置", "Revealed in Explorer"),
                        true,
                    ),
                    Err(err) => this.set_feedback(err.to_string(), false),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_to_osd_whitelist(&mut self, exe_name: String, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let norm = exe_name.trim().to_lowercase();
        if norm.is_empty() {
            return;
        }
        rt.update_osd_targets(|st| {
            if let Some(existing) = st
                .targets
                .iter_mut()
                .find(|t| t.name.eq_ignore_ascii_case(&norm))
            {
                existing.list = ListKind::White;
            } else {
                st.targets.push(OsdTarget {
                    name: norm.clone(),
                    list: ListKind::White,
                    config: None,
                });
            }
        });
        self.cached_osd_white.insert(norm.clone());
        self.set_feedback(
            format!(
                "{}: {norm}",
                tf(lang, "已加入游戏 OSD 白名单", "Added to OSD whitelist")
            ),
            true,
        );
        cx.notify();
    }

    fn col_gap(&self) -> f32 {
        match self.mode {
            ProcViewMode::Grouped => 8.0,
            ProcViewMode::Details => 6.0,
        }
    }

    /// 16 px process icon (R4#2–4), no frame.
    fn process_icon(&self, exe_path: Option<&str>, ef: &Ef) -> AnyElement {
        match exe_path {
            Some(path) => match self.icon_cache.get(path) {
                Some((Some(image), _)) => img(image.clone())
                    .size(px(ICON_PX))
                    .flex_none()
                    .into_any_element(),
                _ => endfield_icon(EndfieldIcon::Processes, ICON_PX, ef.ink_secondary).into_any_element(),
            },
            None => endfield_icon(EndfieldIcon::Processes, ICON_PX, ef.ink_muted).into_any_element(),
        }
    }

    /// Name cell: lead slot, child indent, icon, name, then the code chips.
    fn name_cell(
        &self,
        lead: Option<AnyElement>,
        indent: bool,
        exe_path: Option<&str>,
        name: SharedString,
        tags: Vec<EfChip>,
        cx: &App,
    ) -> Div {
        let ef = Ef::of(cx);
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(NAME_GAP_PX))
            .when(indent, |cell| cell.pl(px(CHILD_INDENT_PX)))
            .children(lead)
            .child(self.process_icon(exe_path, ef))
            .child(ef_text(EfText::Body, name, ef.ink, cx).min_w_0().truncate())
            .children(tags)
    }

    /// R6: affinity jump, inspect toggle, reveal, end task.
    fn render_actions(kind: RowKind, key: u64, src: &RowSrc, cx: &mut Context<Self>) -> Div {
        let [aff, insp, rev, end] = kind.action_ids();
        let pid = src.pid();
        let has_path = src.exe_path().is_some();
        let src_rev = src.clone();
        let src_end = src.clone();
        h_flex()
            .flex_none()
            .w(px(COL_W_ACT))
            .justify_end()
            .gap(px(4.))
            .child(
                EfIconButton::new((aff, key), EndfieldIcon::Cpu, IconButtonKind::Dark).on_click(
                    cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                        CorePilotGlobal::navigate(cx, NavTarget::Hardware(HardwareUnit::CpuCores));
                    }),
                ),
            )
            .child(
                EfIconButton::new((insp, key), EndfieldIcon::Sliders, IconButtonKind::Dark).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let next = if this.selected_pid == Some(pid) {
                            None
                        } else {
                            Some(pid)
                        };
                        this.select_pid(next, cx);
                    }),
                ),
            )
            .child(
                // A disabled icon button drops its handlers; swallow the press so it does not
                // select the row underneath (the old disabled button did the same).
                div()
                    .flex_none()
                    .when(!has_path, |slot| {
                        slot.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    })
                    .child(
                        EfIconButton::new((rev, key), EndfieldIcon::Folder, IconButtonKind::Dark)
                            .disabled(!has_path)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(p) = src_rev.exe_path() {
                                    this.reveal_path(pid, p.to_owned(), cx);
                                }
                            })),
                    ),
            )
            .child(
                EfIconButton::new((end, key), EndfieldIcon::Power, IconButtonKind::Dark).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.request_action(pid, src_end.name().to_owned(), src_end.user(), false, cx);
                    }),
                ),
            )
    }

    /// Shared row body: name cell, active column cells, actions; select on click, menu on right click.
    fn assemble_row(
        &self,
        parts: RowParts<'_>,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let RowParts {
            kind,
            row_key,
            name,
            cells,
            actions,
            src,
        } = parts;
        let pid = src.pid();
        let mut line = h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(self.col_gap()))
            .child(name);
        for &col in self.active_cols() {
            line = line.child(render_cell(col, &cells, row_key, lang, window, cx));
        }
        let row = EfTableRow::new((kind.row_prefix(), row_key))
            .height(ROW_HEIGHT_PX)
            .selected(self.selected_pid == Some(pid))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_pid(Some(pid), cx);
            }))
            .child(line.child(actions));
        // O1: the menu opens on the right button press, at the press position.
        let row = div()
            .w_full()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.col_chooser_open = false;
                    this.context_menu.set(Some(RowContextMenu {
                        pos: ev.position,
                        src: src.clone(),
                    }));
                    cx.notify();
                }),
            )
            .child(row);
        div().w_full().pr(px(SCROLLBAR_GUTTER_PX)).child(row)
    }

    fn render_row(&self, ix: usize, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else {
            return div().h(px(ROW_HEIGHT_PX)).into_any_element();
        };
        let ef = Ef::of(cx);
        let now = cx.background_executor().now();
        match row {
            DisplayRow::GroupHeader(hdr) => {
                let row_key = hdr.row_key;
                let toggled = hdr.clone();
                let lead = lead_slot()
                    .id(("proc-grp-exp", row_key))
                    .cursor_pointer()
                    .child(disclosure(hdr.expanded, ef.ink_secondary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_group(toggled.group_key.clone(), cx);
                    }))
                    .into_any_element();
                let mut tags = vec![EfChip::new(
                    ("proc-count", row_key),
                    hdr.count.to_string(),
                    ChipKind::Code,
                )];
                if let Some(badge) = hdr.affinity_badge.clone() {
                    tags.push(EfChip::new(("proc-badge", row_key), badge, ChipKind::Code));
                }
                let name = self.name_cell(
                    Some(lead),
                    false,
                    hdr.exe_path.as_deref(),
                    hdr.label.clone(),
                    tags,
                    cx,
                );
                let src = RowSrc::Group(hdr.clone());
                let actions = Self::render_actions(RowKind::Group, row_key, &src, cx);
                let parts = RowParts {
                    kind: RowKind::Group,
                    row_key,
                    name,
                    cells: CellData::of_group(hdr, self.flash_of(row_key, now)),
                    actions,
                    src,
                };
                self.assemble_row(parts, lang, window, cx).into_any_element()
            }
            DisplayRow::Process {
                proc_idx,
                affinity_badge,
                indented,
                parent_group,
            } => {
                let Some(proc) = self.raw_procs.get(*proc_idx) else {
                    return div().h(px(ROW_HEIGHT_PX)).into_any_element();
                };
                let pid = proc.pid;
                let row_key = u64::from(pid);
                let details = self.mode == ProcViewMode::Details;
                let kind = if details {
                    RowKind::Details
                } else {
                    RowKind::Single
                };
                let label = if details {
                    SharedString::from(proc.name.clone())
                } else if *indented {
                    SharedString::from(format!("{}  (PID {})", proc.name, pid))
                } else {
                    SharedString::from(
                        proc.description
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(proc.name.as_str())
                            .to_string(),
                    )
                };
                let lead = (!details && !*indented).then(|| lead_slot().into_any_element());
                let tags = affinity_badge
                    .clone()
                    .map(|badge| EfChip::new(("proc-badge", row_key), badge, ChipKind::Code))
                    .into_iter()
                    .collect();
                let name = self.name_cell(lead, *indented, proc.exe_path.as_deref(), label, tags, cx);
                let src = RowSrc::Proc(self.raw_procs.clone(), *proc_idx);
                let actions = Self::render_actions(kind, row_key, &src, cx);
                let parts = RowParts {
                    kind,
                    row_key,
                    name,
                    cells: CellData::of_proc(proc, self.flash_of(row_key, now)),
                    actions,
                    src,
                };
                let slot = self.assemble_row(parts, lang, window, cx);
                // Children of a just-expanded group enter (G3: inserted list item); only while that
                // entrance runs, so rows scrolled back into view later do not replay it.
                let entering = parent_group
                    .as_ref()
                    .filter(|_| *indented)
                    .and_then(|g| self.group_expanded_at.get(g))
                    .is_some_and(|at| now.saturating_duration_since(*at) < Duration::from_millis(dur::ENTER));
                if entering {
                    motion::enter(slot, ("proc-child-in", row_key), (0.0, 8.0), 0, cx)
                } else {
                    slot.into_any_element()
                }
            }
        }
    }

    /// R1#3–8: search, quick filter, feedback, column chooser toggle, counter.
    fn render_toolbar(&self, lang: Lang, cx: &mut Context<Self>) -> Div {
        let qf_ix = ProcQuickFilter::ALL
            .iter()
            .position(|&f| f == self.quick_filter)
            .unwrap_or(0);
        let tabs = ProcQuickFilter::ALL
            .iter()
            .map(|f| EfTab::new(f.label(lang)))
            .collect();
        let view = cx.entity();
        let total_procs = self.raw_procs.len();
        let counter = match self.mode {
            ProcViewMode::Grouped => format!(
                "{} {} · {} {}",
                self.total_groups,
                tf(lang, "分组", "GROUPS"),
                total_procs,
                tf(lang, "进程", "PROCS")
            ),
            ProcViewMode::Details => format!(
                "{} / {total_procs} {}",
                self.rows.len(),
                tf(lang, "进程", "PROCS")
            ),
        };
        let feedback = self.action_feedback.clone().map(|(msg, ok)| {
            let chip = EfChip::new("procs-feedback-chip", msg, ChipKind::Status).tone(if ok {
                EfTone::Ok
            } else {
                EfTone::Danger
            });
            motion::flicker(
                div().flex_none().max_w(px(240.)).overflow_hidden().child(chip),
                ("procs-feedback", self.feedback_epoch),
                2,
                0,
                cx,
            )
        });
        h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(
                EfInput::new("procs-search", &self.search_input)
                    .placeholder(tf(lang, "搜索进程名、PID、用户或描述…", "Filter name, PID, user…"))
                    .leading(EndfieldIcon::Crosshair)
                    .width(320.0)
                    .cleanable(true),
            )
            .child(
                EfTabs::new("procs-filter", TabsKind::Capsule, tabs, qf_ix).on_select(move |ix, _, cx| {
                    if let Some(&next) = ProcQuickFilter::ALL.get(ix) {
                        view.update(cx, |this, cx| {
                            if this.quick_filter != next {
                                this.filter_dir = if ix > qf_ix {
                                    SwapDir::Forward
                                } else {
                                    SwapDir::Back
                                };
                                this.quick_filter = next;
                                this.rebuild_rows();
                                cx.notify();
                            }
                        });
                    }
                }),
            )
            .children(feedback)
            .child(div().flex_1())
            .child(
                EfButton::new("procs-cols", tf(lang, "显示列", "Cols"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .icon(EndfieldIcon::Sliders)
                    .selected(self.col_chooser_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.context_menu.set(None);
                        this.col_chooser_open = !this.col_chooser_open;
                        cx.notify();
                    })),
            )
            .child(EfChip::new("procs-counter", counter, ChipKind::Code))
    }

    /// R1#9–21: column toggles, expanding open and closed while the content enters (G3).
    fn render_chooser(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let h = motion::expand("procs-cols-expand", self.col_chooser_open, CHOOSER_H_PX, window, cx);
        if h <= 0.0 {
            return None;
        }
        let ef = Ef::of(cx);
        let active = self.active_cols();
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(ef_text(
                EfText::LabelCjk,
                tf(lang, "可见数据列:", "COLUMNS:"),
                ef.ink_secondary,
                cx,
            ));
        for c in ProcCol::ALL {
            row = row.child(
                EfChip::new(("proc-col-tog", c as usize), c.label(lang), ChipKind::Filter)
                    .selected(active.contains(&c))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_col(c, cx);
                    })),
            );
        }
        Some(
            div()
                .w_full()
                .flex_none()
                .when(h < CHOOSER_H_PX, |slot| slot.h(px(h)).overflow_hidden())
                .child(motion::enter(row, "procs-cols-in", (0.0, motion::ENTER_RISE), 0, cx)),
        )
    }

    /// R2: sortable column head, aligned with the rows beside the scrollbar gutter.
    fn render_head(&self, lang: Lang, cx: &mut Context<Self>) -> Div {
        let cols: Vec<ProcCol> = self.active_cols().to_vec();
        let name_label = match self.mode {
            ProcViewMode::Grouped => tf(lang, "进程 / 应用分组", "PROCESS / GROUP"),
            ProcViewMode::Details => tf(lang, "名称", "NAME"),
        };
        let mut columns = Vec::with_capacity(cols.len() + 2);
        columns.push(EfColumn::flex(name_label, 1.0).sortable());
        for &c in &cols {
            let mut column = EfColumn::fixed(c.label(lang), c.width());
            if c.right_aligned() {
                column = column.right();
            }
            if c.sort_col().is_some() {
                column = column.sortable();
            }
            columns.push(column);
        }
        columns.push(EfColumn::fixed(tf(lang, "操作", "ACTIONS"), COL_W_ACT).right());
        let mut head = EfTableHead::new(spaced_columns(columns, self.col_gap()));
        if let Some(ix) = sorted_head(self.sort_col, &cols) {
            head = head.sorted(ix, self.sort_asc);
        }
        let view = cx.entity();
        let head = head.on_sort(move |h, _, cx| {
            if let Some(sort) = head_sort(h, &cols) {
                view.update(cx, |this, cx| this.toggle_sort(sort, cx));
            }
        });
        div()
            .w_full()
            .flex_none()
            .pr(px(SCROLLBAR_GUTTER_PX))
            .child(head)
    }

    /// R3: the virtualized row list, or the empty state; a quick-filter switch swaps it (G3).
    fn render_list(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let key = self.quick_filter as u64;
        // The previous filter's rows are gone after `rebuild_rows`, so only the new list enters.
        let body = Cell::new(Some(self.list_body(lang, cx)));
        div().relative().flex_1().min_h_0().w_full().child(motion::swap(
            "procs-list",
            key,
            self.filter_dir,
            move |k, _, _| if k == key { body.take() } else { None },
            window,
            cx,
        ))
    }

    fn list_body(&self, lang: Lang, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            let text = if self.raw_procs.is_empty() {
                tf(lang, "正在采集进程矩阵…", "Sampling process matrix…")
            } else {
                tf(lang, "无匹配进程", "No matching processes")
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(EfEmpty::new(text))
                .into_any_element();
        }
        let list_id = match self.mode {
            ProcViewMode::Grouped => "nexus-procs-grouped-vlist",
            ProcViewMode::Details => "nexus-procs-details-vlist",
        };
        div()
            .relative()
            .size_full()
            .child(
                v_virtual_list(
                    cx.entity().clone(),
                    list_id,
                    self.row_sizes.clone(),
                    move |view, visible_range, window, cx| {
                        let mut missing = Vec::new();
                        let mut rendered = Vec::with_capacity(visible_range.len());
                        view.icon_tick = view.icon_tick.wrapping_add(1);
                        let tick = view.icon_tick;
                        for ix in visible_range {
                            if let Some(row) = view.rows.get(ix) {
                                let path = match row {
                                    DisplayRow::GroupHeader(hdr) => hdr.exe_path.as_deref(),
                                    DisplayRow::Process { proc_idx, .. } => view
                                        .raw_procs
                                        .get(*proc_idx)
                                        .and_then(|p| p.exe_path.as_deref()),
                                };
                                if let Some(p) = path {
                                    if let Some((_, used)) = view.icon_cache.get_mut(p) {
                                        *used = tick;
                                    } else if !view.icon_queued.contains(p) {
                                        missing.push(p.to_string());
                                    }
                                }
                            }
                            rendered.push(view.render_row(ix, lang, window, cx));
                        }
                        if !missing.is_empty() {
                            view.enqueue_icons(missing, cx);
                        }
                        rendered
                    },
                )
                .track_scroll(&self.scroll_handle),
            )
            .child(Scrollbar::vertical(&self.scroll_handle))
            .into_any_element()
    }

    /// R7: docked inspector; the body swaps per PID, the previous process leaving, and a closed
    /// inspector fades out over `dur::LEAVE` (MASTER: remove = leave).
    fn render_inspector(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = cx.background_executor().now();
        let leave = Duration::from_millis(dur::LEAVE);
        // The swap times its leave from its own render, a moment after the deselect: keep the old
        // body around for twice as long so it is there for the whole leave.
        let prev = self
            .inspector_prev
            .as_ref()
            .map(|(p, at)| (p, now.saturating_duration_since(*at)))
            .filter(|(_, elapsed)| motion::motion_on(cx) && *elapsed < 2 * leave);
        let Some(proc) = self.selected_proc() else {
            let (proc, elapsed) = prev.filter(|(_, elapsed)| *elapsed < leave)?;
            window.request_animation_frame();
            let p = motion::EASE.sample(elapsed.as_secs_f32() / leave.as_secs_f32());
            let body = self.inspector_body(proc, lang, window, cx);
            return Some(
                div()
                    .w_full()
                    .flex_none()
                    .relative()
                    .top(px(-0.6 * motion::ENTER_RISE * p))
                    .opacity(1.0 - p)
                    .child(inspector_panel(proc, body))
                    .into_any_element(),
            );
        };
        let key = u64::from(proc.pid);
        let body = Cell::new(Some(self.inspector_body(proc, lang, window, cx)));
        let old = prev.map(|(p, _)| p).filter(|p| p.pid != proc.pid);
        let old_key = old.map(|p| u64::from(p.pid));
        let old_body = Cell::new(old.map(|p| self.inspector_body(p, lang, window, cx)));
        let swapped = motion::swap(
            "procs-inspector",
            key,
            SwapDir::Up,
            move |k, _, _| {
                if k == key {
                    body.take()
                } else if Some(k) == old_key {
                    old_body.take()
                } else {
                    None
                }
            },
            window,
            cx,
        );
        Some(motion::enter(
            div().w_full().flex_none().child(inspector_panel(proc, swapped)),
            "procs-inspector-in",
            (0.0, motion::ENTER_RISE),
            0,
            cx,
        ))
    }

    fn inspector_body(&self, proc: &ProcInfo, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let pid = proc.pid;
        let name = proc.name.clone();
        let user = proc.user.clone();
        let exe_path = proc.exe_path.clone();
        let settable = proc.settable;
        let schedulable =
            settable && !corepilot_core::process::is_scheduling_protected_name(&proc.name);

        let exe_lower = proc.name.to_lowercase();
        let in_osd_white = self.cached_osd_white.contains(&exe_lower);
        let groups = &self.cached_groups;
        let active_group_id = groups
            .iter()
            .find(|g| g.patterns.iter().any(|p| p.eq_ignore_ascii_case(&exe_lower)))
            .map(|g| g.id.clone());

        let busy_kind = self
            .busy_action
            .filter(|(p, _)| *p == pid)
            .map(|(_, k)| k);
        let busy_prio = matches!(busy_kind, Some(BusyKind::Prio(_)));
        let busy_aff = busy_kind == Some(BusyKind::Aff);
        let busy_reveal = busy_kind == Some(BusyKind::Reveal);
        let busy_restart = busy_kind == Some(BusyKind::Restart);
        let busy_end = busy_kind == Some(BusyKind::End);

        let draft_mask = self
            .affinity_draft
            .filter(|(p, _)| *p == pid)
            .map(|(_, m)| m)
            .unwrap_or(proc.affinity);
        let n_cpus = self.topo.logical_count.min(64);
        let all_mask: u64 = if n_cpus >= 64 {
            u64::MAX
        } else if n_cpus == 0 {
            0
        } else {
            (1u64 << n_cpus) - 1
        };
        let active_cpu_count = if n_cpus == 0 {
            0
        } else {
            (draft_mask & all_mask).count_ones()
        };

        // The trace belongs to the selection; a leaving body draws its last value flat.
        let trace_data: Arc<[f32]> = if self.selected_pid != Some(pid) || self.trace_points.is_empty() {
            Arc::from([proc.cpu; 2])
        } else {
            self.trace_points.clone()
        };
        let trace_max = trace_data
            .iter()
            .copied()
            .fold(10.0_f32, f32::max)
            .mul_add(1.15, 0.0)
            .min(100.0);

        let eng_summary = format_gpu_engines(&proc.gpu_engines, proc.gpu_engine.as_deref(), lang);
        let gpu_desc = match (eng_summary != "—", &proc.gpu_adapter) {
            (true, Some(a)) => format!("{eng_summary} ({a})"),
            (true, None) => eng_summary,
            (false, Some(a)) => a.clone(),
            (false, None) => "—".into(),
        };

        let kv_items: [(&'static str, String); 8] = [
            (tf(lang, "内存", "RAM"), format_mem_bytes(proc.mem)),
            (
                "VRAM",
                proc.gpu_mem
                    .filter(|&b| b > 0)
                    .map(format_mem_bytes)
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                tf(lang, "功耗指数", "POWER"),
                if proc.power >= 0.1 {
                    format!("{:.1}", proc.power)
                } else {
                    "—".into()
                },
            ),
            (
                tf(lang, "线程/句柄", "THR/HDL"),
                format!("{} / {}", proc.threads, proc.handles),
            ),
            (tf(lang, "CPU时间", "CPU TIME"), format_cpu_time(proc.cpu_time)),
            (
                tf(lang, "用户", "USER"),
                proc.user.clone().unwrap_or_else(|| "—".into()),
            ),
            (
                tf(lang, "平台/父PID", "ARCH/PPID"),
                format!(
                    "{} · {}",
                    proc.platform.as_deref().unwrap_or("—"),
                    if proc.parent_pid > 0 {
                        proc.parent_pid.to_string()
                    } else {
                        "—".into()
                    }
                ),
            ),
            (tf(lang, "GPU引擎", "GPU ENG"), gpu_desc),
        ];

        // 1. Identity: icon, description, protected chip, path, close.
        let identity = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(self.process_icon(exe_path.as_deref(), ef))
            .when_some(
                proc.description.as_deref().filter(|d| !d.trim().is_empty()),
                |row, desc| row.child(ef_text(EfText::Body, desc.to_string(), ef.ink_body, cx).min_w_0().truncate()),
            )
            .when(!settable, |row| {
                row.child(
                    EfChip::new(
                        "proc-insp-protected",
                        tf(lang, "受保护进程 · 无法修改调度", "Protected · Read-only"),
                        ChipKind::Status,
                    )
                    .tone(EfTone::Notice),
                )
            })
            .child(
                ef_text(
                    EfText::Caption,
                    exe_path
                        .clone()
                        .unwrap_or_else(|| tf(lang, "受保护路径", "Protected path").into()),
                    ef.ink_secondary,
                    cx,
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .child(
                EfButton::new("proc-insp-close", tf(lang, "收起", "Close"), ButtonKind::Text)
                    .size(ButtonSize::Small)
                    .icon(EndfieldIcon::Close)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_pid(None, cx);
                    })),
            );

        // 2. Live trace box and the 4×2 stat grid; numerals glide on each tick (G3).
        let cpu_shown = motion::glide(("procs-insp-cpu", u64::from(pid)), proc.cpu, window, cx);
        let trace_box = v_flex()
            .flex_none()
            .w(px(244.))
            .h(px(56.))
            .p(px(6.))
            .bg(ef.band)
            .justify_between()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(ef_text(EfText::Label, "CPU 60s", ef.on_dark_secondary, cx))
                    .child(ef_text(
                        EfText::Counter,
                        format!("{cpu_shown:.1}%"),
                        ef.on_dark,
                        cx,
                    )),
            )
            .child(
                EfSparkline::new("procs-trace", trace_data, EfHue::Cpu)
                    .range(0.0, trace_max)
                    .size(232.0, 28.0),
            );
        let mut stats = v_flex().flex_1().min_w_0().gap(px(8.));
        for (row, chunk) in kv_items.chunks(4).enumerate() {
            let mut line = h_flex().w_full().gap(px(24.));
            for (col, (label, value)) in chunk.iter().enumerate() {
                line = line.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(EfStat::new(*label, value.clone()).glide(("proc-insp-stat", row * 4 + col))),
                );
            }
            stats = stats.child(line);
        }
        let telemetry = h_flex()
            .w_full()
            .items_start()
            .gap(px(24.))
            .child(trace_box)
            .child(stats);

        // 3. Affinity presets, per-CPU cells, apply.
        let affinity = (n_cpus > 0).then(|| {
            let logical_ids: Vec<u32> = self.topo.logical.iter().map(|l| l.id).take(32).collect();
            let labels: Arc<[SharedString]> = logical_ids
                .iter()
                .map(|id| SharedString::from(id.to_string()))
                .collect();
            let selected: Arc<[bool]> = logical_ids
                .iter()
                .map(|&id| draft_mask & cpu_bit(id) != 0)
                .collect();
            let zeros: Arc<[f32]> = logical_ids.iter().map(|_| 0.0).collect();
            let mut cells = EfCells::new("procs-affinity", zeros, EfHue::Cpu)
                .columns(self.topo.logical_count as usize)
                .cell(26.0, 22.0)
                .labels(labels)
                .selected(selected);
            if schedulable {
                let view = cx.entity();
                cells = cells.on_click(move |ix, _, cx| {
                    let Some(&cpu_id) = logical_ids.get(ix) else {
                        return;
                    };
                    let bit = cpu_bit(cpu_id);
                    view.update(cx, |this, cx| {
                        let cur = this
                            .affinity_draft
                            .filter(|(p, _)| *p == pid)
                            .map(|(_, m)| m)
                            .unwrap_or(draft_mask);
                        let next = cur ^ bit;
                        if next != 0 {
                            this.affinity_draft = Some((pid, next));
                            cx.notify();
                        }
                    });
                });
            }
            let mut row = h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ef_text(
                    EfText::LabelCjk,
                    format!(
                        "{} ({active_cpu_count}/{n_cpus})",
                        tf(lang, "CPU 亲和", "AFFINITY")
                    ),
                    ef.ink_secondary,
                    cx,
                ))
                .child(
                    EfButton::new("proc-aff-all", tf(lang, "全部核心", "All"), ButtonKind::Secondary)
                        .size(ButtonSize::Small)
                        .selected(draft_mask == all_mask)
                        .disabled(!schedulable)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.affinity_draft = Some((pid, all_mask));
                            cx.notify();
                        })),
                );
            for ccd in &self.topo.ccds {
                let ccd_mask = ccd.mask;
                let label = if ccd.label.is_empty() {
                    format!("CCD{}", ccd.ccd_id)
                } else {
                    format!("CCD{} {}", ccd.ccd_id, ccd.label)
                };
                row = row.child(
                    EfButton::new(("proc-aff-ccd", ccd.ccd_id as usize), label, ButtonKind::Secondary)
                        .size(ButtonSize::Small)
                        .selected(draft_mask == ccd_mask)
                        .disabled(!schedulable)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.affinity_draft = Some((pid, ccd_mask));
                            cx.notify();
                        })),
                );
            }
            row.child(cells).child(
                EfButton::new("proc-aff-apply", tf(lang, "应用亲和", "Apply"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .busy(busy_aff)
                    .disabled(!schedulable || draft_mask == 0 || busy_aff)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_affinity(pid, draft_mask, format!("0x{draft_mask:X}"), cx);
                    })),
            )
        });

        // 4. Affinity group membership.
        let membership = (n_cpus > 0 && !groups.is_empty()).then(|| {
            let mut row = h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(ef_text(
                    EfText::LabelCjk,
                    tf(lang, "分组:", "GRP:"),
                    ef.ink_secondary,
                    cx,
                ));
            for (g_ix, g) in groups.iter().enumerate() {
                let is_cur = active_group_id.as_deref() == Some(g.id.as_str());
                let mut chip = EfChip::new(("proc-grp-assign", g_ix), g.name.clone(), ChipKind::Filter)
                    .selected(is_cur);
                if schedulable {
                    let gid = g.id.clone();
                    let exe = proc.name.clone();
                    chip = chip.on_click(cx.listener(move |this, _, _, cx| {
                        this.assign_exe_to_group(exe.clone(), gid.clone(), cx);
                    }));
                }
                row = row.child(chip);
            }
            row
        });

        // 5. Priority, then location / OSD / copy, then restart and end.
        let priorities = [
            ("proc-prio-low", tf(lang, "低", "Low"), PRIORITY_LOW, "LOW"),
            ("proc-prio-below", tf(lang, "较低", "Below"), PRIORITY_BELOW_NORMAL, "BELOW"),
            ("proc-prio-norm", tf(lang, "正常", "Norm"), PRIORITY_NORMAL, "NORMAL"),
            ("proc-prio-above", tf(lang, "较高", "Above"), PRIORITY_ABOVE_NORMAL, "ABOVE"),
            ("proc-prio-high", tf(lang, "高", "High"), PRIORITY_HIGH, "HIGH"),
        ];
        let mut actions = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(ef_text(
                EfText::LabelCjk,
                tf(lang, "优先级", "PRIO"),
                ef.ink_secondary,
                cx,
            ));
        for (id, label, class, tag) in priorities {
            actions = actions.child(
                EfButton::new(id, label, ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .busy(busy_kind == Some(BusyKind::Prio(class)))
                    .disabled(!schedulable || busy_prio)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_priority(pid, class, tag, cx);
                    })),
            );
        }
        let path_reveal = exe_path.clone();
        let path_copy = exe_path.clone();
        let name_osd = name.clone();
        let name_copy = name.clone();
        let name_rst = name.clone();
        let user_rst = user.clone();
        let actions = actions
            .child(div().flex_1())
            .child(
                EfButton::new(
                    "proc-insp-reveal",
                    tf(lang, "打开文件位置", "Open Location"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .icon(EndfieldIcon::Folder)
                .busy(busy_reveal)
                .disabled(path_reveal.is_none() || busy_reveal)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = path_reveal.clone() {
                        this.reveal_path(pid, p, cx);
                    }
                })),
            )
            .child(
                EfButton::new(
                    "proc-insp-osd",
                    if in_osd_white {
                        tf(lang, "已在 OSD 白名单", "In OSD Whitelist")
                    } else {
                        tf(lang, "加入游戏 OSD", "Add to OSD")
                    },
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .selected(in_osd_white)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.add_to_osd_whitelist(name_osd.clone(), cx);
                })),
            )
            .child(
                EfButton::new("proc-insp-copy-name", tf(lang, "复制名", "Copy Name"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                        this.set_feedback(
                            format!("{}: {name_copy}", tf(lang, "已复制进程名", "Copied name")),
                            true,
                        );
                        cx.notify();
                    })),
            )
            .child(
                EfButton::new("proc-insp-copy-path", tf(lang, "复制路径", "Copy Path"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .disabled(path_copy.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = path_copy.clone() {
                            cx.write_to_clipboard(ClipboardItem::new_string(p));
                            this.set_feedback(tf(lang, "已复制路径", "Path copied"), true);
                            cx.notify();
                        }
                    })),
            )
            .child(
                EfButton::new("proc-insp-copy-pid", tf(lang, "复制 PID", "Copy PID"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(pid.to_string()));
                        this.set_feedback(format!("{}: {pid}", tf(lang, "已复制 PID", "Copied PID")), true);
                        cx.notify();
                    })),
            )
            .child(
                EfButton::new("proc-insp-restart", tf(lang, "重启进程", "Restart"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .icon(EndfieldIcon::Reset)
                    .busy(busy_restart)
                    .disabled(busy_restart || busy_end)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_action(pid, name_rst.clone(), user_rst.as_deref(), true, cx);
                    })),
            )
            .child(
                EfButton::new("proc-insp-end", tf(lang, "结束进程", "End Task"), ButtonKind::Danger)
                    .size(ButtonSize::Small)
                    .icon(EndfieldIcon::Power)
                    .busy(busy_end)
                    .disabled(busy_restart || busy_end)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_action(pid, name.clone(), user.as_deref(), false, cx);
                    })),
            );

        v_flex()
            .w_full()
            .gap(px(10.))
            .child(identity)
            .child(telemetry)
            .children(affinity)
            .children(membership)
            .child(actions)
            .into_any_element()
    }

    /// R8: right-click menu at the pointer, closed by any click outside it; `t` is its presence,
    /// and a menu that is no longer `shown` (leaving) is inert.
    fn render_menu(
        &self,
        menu: &RowContextMenu,
        lang: Lang,
        window: &Window,
        cx: &mut Context<Self>,
        t: f32,
        shown: bool,
    ) -> AnyElement {
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let mx: f32 = menu.pos.x.into();
        let my: f32 = menu.pos.y.into();
        let left = mx.min((vw - MENU_W_PX - 16.0).max(8.0)).max(8.0);
        let top = my.min((vh - MENU_H_PX - 16.0).max(8.0)).max(8.0);
        let src = &menu.src;
        let has_path = src.exe_path().is_some();

        let mut entries: Vec<(EfMenuItem, Option<MenuAction>)> = Vec::with_capacity(9);
        if let Some((_, expanded)) = src.group() {
            let (label, icon) = if expanded {
                (tf(lang, "收起分组", "Collapse Group"), EndfieldIcon::ChevronUp)
            } else {
                (tf(lang, "展开分组", "Expand Group"), EndfieldIcon::ChevronDown)
            };
            entries.push((EfMenuItem::new(label).icon(icon), Some(MenuAction::ToggleGroup)));
        }
        entries.extend([
            (
                EfMenuItem::new(tf(lang, "详细信息与亲和调度", "Inspect & Scheduling")).icon(EndfieldIcon::Sliders),
                Some(MenuAction::Inspect),
            ),
            (
                EfMenuItem::new(tf(lang, "在资源管理器中显示", "Show in Explorer"))
                    .icon(EndfieldIcon::Folder)
                    .disabled(!has_path),
                Some(MenuAction::Reveal),
            ),
            (
                EfMenuItem::new(tf(lang, "复制完整路径", "Copy Path"))
                    .icon(EndfieldIcon::Layers)
                    .disabled(!has_path),
                Some(MenuAction::CopyPath),
            ),
            (
                EfMenuItem::new(tf(lang, "复制进程名", "Copy Name")).icon(EndfieldIcon::Processes),
                Some(MenuAction::CopyName),
            ),
            (
                EfMenuItem::new(tf(lang, "复制 PID", "Copy PID")).icon(EndfieldIcon::Crosshair),
                Some(MenuAction::CopyPid),
            ),
            (EfMenuItem::separator(), None),
            (
                EfMenuItem::new(tf(lang, "重启进程", "Restart Task"))
                    .icon(EndfieldIcon::Reset)
                    .disabled(!src.settable()),
                Some(MenuAction::Restart),
            ),
            (
                EfMenuItem::new(tf(lang, "结束进程", "End Task"))
                    .icon(EndfieldIcon::Power)
                    .danger(true),
                Some(MenuAction::End),
            ),
        ]);
        let (items, actions): (Vec<EfMenuItem>, Vec<Option<MenuAction>>) = entries.into_iter().unzip();

        let view = cx.entity();
        let target = src.clone();
        let pid = src.pid();
        let panel = EfMenu::new(("proc-ctx-menu", u64::from(pid)), items)
            .label(format!("{} · PID {pid}", src.name()))
            .width(MENU_W_PX)
            .presence(t)
            .inert(!shown)
            .on_pick(move |ix, _, cx| {
                if let Some(Some(action)) = actions.get(ix).copied() {
                    view.update(cx, |this, cx| {
                        if shown && this.context_menu.shown() {
                            this.run_menu_action(action, &target, lang, cx);
                        }
                    });
                }
            });

        // EfMenu occludes its own panel, so only the outside-click backdrop is built here.
        div()
            .id("proc-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.context_menu.set(None);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.context_menu.set(None);
                    cx.notify();
                }),
            )
            .child(div().absolute().left(px(left)).top(px(top)).child(panel))
            .into_any_element()
    }

    fn run_menu_action(&mut self, action: MenuAction, src: &RowSrc, lang: Lang, cx: &mut Context<Self>) {
        let pid = src.pid();
        match action {
            MenuAction::ToggleGroup => {
                if let Some((key, _)) = src.group() {
                    self.context_menu.set(None);
                    self.toggle_group(key.to_owned(), cx);
                }
            }
            MenuAction::Inspect => self.select_pid(Some(pid), cx),
            MenuAction::Reveal => {
                self.context_menu.set(None);
                if let Some(p) = src.exe_path() {
                    self.reveal_path(pid, p.to_owned(), cx);
                }
            }
            MenuAction::CopyPath => {
                self.context_menu.set(None);
                if let Some(p) = src.exe_path() {
                    cx.write_to_clipboard(ClipboardItem::new_string(p.to_owned()));
                    self.set_feedback(tf(lang, "已复制路径", "Path copied"), true);
                    cx.notify();
                }
            }
            MenuAction::CopyName => {
                self.context_menu.set(None);
                cx.write_to_clipboard(ClipboardItem::new_string(src.name().to_owned()));
                self.set_feedback(format!("{}: {}", tf(lang, "已复制", "Copied"), src.name()), true);
                cx.notify();
            }
            MenuAction::CopyPid => {
                self.context_menu.set(None);
                cx.write_to_clipboard(ClipboardItem::new_string(pid.to_string()));
                self.set_feedback(format!("PID {pid} {}", tf(lang, "已复制", "copied")), true);
                cx.notify();
            }
            MenuAction::Restart => self.request_action(pid, src.name().to_owned(), None, true, cx),
            MenuAction::End => self.request_action(pid, src.name().to_owned(), None, false, cx),
        }
    }

    /// O2: end / restart confirmation; `t` is its presence, shared by the bar and its scrim.
    fn render_confirm(&self, confirm: &PendingConfirm, lang: Lang, cx: &mut Context<Self>, t: f32) -> AnyElement {
        let title = if confirm.is_restart {
            format!(
                "{} {} (PID {}) ?",
                tf(lang, "确认重启进程", "Confirm restart"),
                confirm.name,
                confirm.pid
            )
        } else {
            format!(
                "{} {} (PID {}) ?",
                tf(lang, "确认结束进程", "Confirm end task"),
                confirm.name,
                confirm.pid
            )
        };
        let detail = if confirm.is_restart {
            tf(
                lang,
                "将终止原实例并按原可执行路径与启动参数重新启动。系统服务宿主进程将被安全保护拒绝重启。",
                "Terminates this process and relaunches it with its original executable & arguments. Windows service hosts are safeguarded.",
            )
        } else if confirm.is_system_account {
            tf(
                lang,
                "警告：该进程运行在系统服务账户下，强行结束可能引起桌面或系统组件异常；受保护的关键内核进程将自动被拦截。",
                "Warning: running under a system account. Ending may disrupt Windows components; critical kernel processes are automatically blocked.",
            )
        } else {
            tf(
                lang,
                "未保存的数据将会丢失。受保护的 Windows 关键系统进程将自动被内核保护拦截。",
                "Unsaved data will be lost. Critical Windows system processes are automatically protected.",
            )
        };
        let bar = EfConfirmBar::new("proc-confirm-bar", title)
            .presence(t)
            .desc(detail)
            .danger(true)
            .cancel_label(tf(lang, "取消", "Cancel"))
            .confirm_label(if confirm.is_restart {
                tf(lang, "重启进程", "Restart")
            } else {
                tf(lang, "结束进程", "End Task")
            })
            .on_cancel(cx.listener(|this, _, _, cx| {
                this.pending_confirm.set(None);
                cx.notify();
            }))
            .on_confirm(cx.listener(|this, _, _, cx| {
                this.execute_confirmed_action(cx);
            }));
        // O2 is modal: a scrim blocks the page and an outside click cancels; the band places and
        // occludes itself.
        EfScrim::new("proc-confirm-scrim")
            .free()
            .presence(t)
            .on_click(cx.listener(|this, _, _, cx| {
                this.pending_confirm.set(None);
                cx.notify();
            }))
            .child(bar)
            .into_any_element()
    }
}

impl Render for NexusProcsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for evicted in self.pending_drop_images.drain(..) {
            let _ = window.drop_image(evicted);
        }
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let menu_t = motion::leaving(
            "proc-ctx-menu-presence",
            self.context_menu.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if menu_t.is_none() && !self.context_menu.shown() {
            self.context_menu.clear();
        }
        let confirm_t = motion::leaving(
            "proc-confirm-bar-presence",
            self.pending_confirm.shown(),
            dur::BAND_OUT,
            window,
            cx,
        );
        if confirm_t.is_none() && !self.pending_confirm.shown() {
            self.pending_confirm.clear();
        }

        let toolbar = self.render_toolbar(lang, cx);
        let chooser = self.render_chooser(lang, window, cx);
        let head = self.render_head(lang, cx);
        let list = self.render_list(lang, window, cx);
        let inspector = self.render_inspector(lang, window, cx);
        let menu_shown = self.context_menu.shown();
        let menu = menu_t
            .zip(self.context_menu.get())
            .map(|(t, menu)| self.render_menu(menu, lang, window, cx, t, menu_shown));
        let confirm = confirm_t
            .zip(self.pending_confirm.get())
            .map(|(t, confirm)| self.render_confirm(confirm, lang, cx, t));

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .relative()
                    .w_full()
                    .h_full()
                    .min_h_0()
                    .max_w(px(1280.))
                    .mx_auto()
                    .gap(px(8.))
                    .child(toolbar)
                    .children(chooser)
                    .child(head)
                    .child(list)
                    .children(inspector),
            )
            .children(menu)
            .children(confirm)
    }
}

fn build_affinity_map(cx: &gpui_kit::App) -> HashMap<String, SharedString> {
    let rt = CorePilotGlobal::runtime(cx);
    let groups = rt.groups();
    let mut map = HashMap::new();
    for rule in groups.groups {
        let label = SharedString::from(rule.name);
        for pat in rule.patterns {
            map.insert(pat.to_lowercase(), label.clone());
        }
    }
    map
}

fn merge_gpu_engines(items: &[(usize, &ProcInfo)]) -> Vec<(String, f32)> {
    let mut totals: HashMap<String, f32> = HashMap::new();
    for (_, p) in items {
        for (eng, val) in &p.gpu_engines {
            *totals.entry(eng.clone()).or_insert(0.0) += *val;
        }
    }
    let mut out: Vec<(String, f32)> = totals
        .into_iter()
        .map(|(e, v)| (e, v.min(100.0)))
        .filter(|(_, v)| *v >= 0.5)
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

fn format_gpu_engines(engines: &[(String, f32)], fallback: Option<&str>, lang: Lang) -> String {
    let mut active = String::new();
    for (e, v) in engines.iter().filter(|(_, v)| *v >= 0.5).take(2) {
        if !active.is_empty() {
            active.push_str(" · ");
        }
        let _ = write!(active, "{} {v:.0}%", localize_gpu_engine(e, lang));
    }
    if !active.is_empty() {
        active
    } else if let Some(e) = fallback {
        localize_gpu_engine(e, lang).to_string()
    } else {
        "—".into()
    }
}

fn localize_gpu_engine(engine: &str, lang: Lang) -> &'static str {
    match (engine, lang) {
        ("3D", _) => "3D",
        ("Video Encode", Lang::Zh) => "视频编码",
        ("Video Encode", Lang::En) => "Encode",
        ("Video Decode", Lang::Zh) => "视频解码",
        ("Video Decode", Lang::En) => "Decode",
        ("Video Processing", Lang::Zh) => "视频处理",
        ("Video Processing", Lang::En) => "VidProc",
        ("Compute", Lang::Zh) => "计算",
        ("Compute", Lang::En) => "Compute",
        ("Copy", Lang::Zh) => "复制",
        ("Copy", Lang::En) => "Copy",
        ("Security", Lang::Zh) => "安全",
        ("Security", Lang::En) => "Security",
        (_, Lang::Zh) => "GPU",
        (_, Lang::En) => "GPU",
    }
}

/// Order of `a` and `b` with case ignored, as `a.to_lowercase().cmp(&b.to_lowercase())` gives it
/// (UTF-8 bytes order like code points), without building the two strings: a sort of a few
/// hundred processes asks this some thousands of times, once a second, on the UI thread.
fn cmp_ignoring_case(a: &str, b: &str) -> std::cmp::Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

fn compare_procs(a: &ProcInfo, b: &ProcInfo, col: SortCol, asc: bool) -> std::cmp::Ordering {
    let ord = match col {
        SortCol::Name => cmp_ignoring_case(&a.name, &b.name),
        SortCol::Pid => a.pid.cmp(&b.pid),
        SortCol::User => cmp_ignoring_case(
            a.user.as_deref().unwrap_or(""),
            b.user.as_deref().unwrap_or(""),
        ),
        SortCol::Cpu => a.cpu.total_cmp(&b.cpu),
        SortCol::CpuTime => a.cpu_time.cmp(&b.cpu_time),
        SortCol::Mem => a.mem.cmp(&b.mem),
        SortCol::Gpu => a.gpu.total_cmp(&b.gpu),
        SortCol::GpuMem => a.gpu_mem.unwrap_or(0).cmp(&b.gpu_mem.unwrap_or(0)),
        SortCol::Power => a.power.total_cmp(&b.power),
        SortCol::Handles => a.handles.cmp(&b.handles),
        SortCol::Threads => a.threads.cmp(&b.threads),
        SortCol::Platform => a
            .platform
            .as_deref()
            .unwrap_or("")
            .cmp(b.platform.as_deref().unwrap_or("")),
    };
    let directed = if asc { ord } else { ord.reverse() };
    directed.then_with(|| a.pid.cmp(&b.pid))
}

fn is_system_service_user(user: Option<&str>) -> bool {
    let Some(u) = user else {
        return false;
    };
    let upper = u.trim().to_ascii_uppercase();
    upper == "SYSTEM"
        || upper == "LOCAL SERVICE"
        || upper == "NETWORK SERVICE"
        || upper.ends_with("\\SYSTEM")
        || upper.ends_with("\\LOCAL SERVICE")
        || upper.ends_with("\\NETWORK SERVICE")
}

/// Zero-allocation ASCII case-insensitive substring match (falls back to Unicode lowercase
/// only when either input contains non-ASCII characters).
#[inline]
fn contains_ignore_ascii_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h
            .windows(n.len())
            .any(|w| w.iter().zip(n.iter()).all(|(&a, &b)| a.to_ascii_lowercase() == b));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn format_mem_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else {
        format!("{mb:.1} MB")
    }
}

fn format_cpu_time(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Construct a GPUI [`RenderImage`] directly from raw RGBA8 pixels (in-place RGBA → BGRA swap,
/// zero PNG encode/decode roundtrip and zero extra pixel-buffer allocation).
pub(crate) fn rgba_to_render_image(
    width: u32,
    height: u32,
    mut rgba: Vec<u8>,
) -> Option<Arc<RenderImage>> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return None;
    }
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let buf = image::RgbaImage::from_raw(width, height, rgba)?;
    Some(Arc::new(RenderImage::new(smallvec::smallvec![
        image::Frame::new(buf)
    ])))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowKind {
    Group,
    Single,
    Details,
}

impl RowKind {
    const fn row_prefix(self) -> &'static str {
        match self {
            Self::Group => "proc-grp",
            Self::Single => "proc-sgl",
            Self::Details => "proc-det",
        }
    }

    /// Affinity, inspect, reveal and end button id prefixes (R6).
    const fn action_ids(self) -> [&'static str; 4] {
        match self {
            Self::Group => ["proc-grp-aff", "proc-grp-insp", "proc-grp-rev", "proc-grp-end"],
            Self::Single => ["proc-sgl-aff", "proc-sgl-insp", "proc-sgl-rev", "proc-sgl-end"],
            Self::Details => ["proc-det-aff", "proc-det-insp", "proc-det-rev", "proc-det-end"],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuAction {
    ToggleGroup,
    Inspect,
    Reveal,
    CopyPath,
    CopyName,
    CopyPid,
    Restart,
    End,
}

/// Values behind the column cells of one row (`pid` / `user` are `None` on group rows).
struct CellData<'a> {
    pid: Option<u32>,
    user: Option<&'a str>,
    cpu: f32,
    cpu_time: u64,
    mem: u64,
    gpu: f32,
    gpu_engine: Option<&'a str>,
    gpu_engines: &'a [(String, f32)],
    gpu_mem: Option<u64>,
    power: f32,
    handles: u32,
    threads: u32,
    platform: Option<&'a str>,
    /// CPU and GPU values inside their threshold flicker.
    flash: (bool, bool),
}

impl<'a> CellData<'a> {
    fn of_group(h: &'a GroupHeaderData, flash: (bool, bool)) -> Self {
        Self {
            flash,
            pid: None,
            user: None,
            cpu: h.cpu,
            cpu_time: h.cpu_time,
            mem: h.mem,
            gpu: h.gpu,
            gpu_engine: h.gpu_engine.as_deref(),
            gpu_engines: &h.gpu_engines,
            gpu_mem: h.gpu_mem,
            power: h.power,
            handles: h.handles,
            threads: h.threads,
            platform: h.platform.as_deref(),
        }
    }

    fn of_proc(p: &'a ProcInfo, flash: (bool, bool)) -> Self {
        Self {
            flash,
            pid: Some(p.pid),
            user: p.user.as_deref(),
            cpu: p.cpu,
            cpu_time: p.cpu_time,
            mem: p.mem,
            gpu: p.gpu,
            gpu_engine: p.gpu_engine.as_deref(),
            gpu_engines: &p.gpu_engines,
            gpu_mem: p.gpu_mem,
            power: p.power,
            handles: p.handles,
            threads: p.threads,
            platform: p.platform.as_deref(),
        }
    }
}

struct RowParts<'a> {
    kind: RowKind,
    /// Element-id key of the row and its cells: the PID, or the group's stable key.
    row_key: u64,
    name: Div,
    cells: CellData<'a>,
    actions: Div,
    src: RowSrc,
}

/// R5 cell: value right-aligned, `—` when absent; CPU and GPU get a load bar.
fn render_cell(
    col: ProcCol,
    data: &CellData<'_>,
    row_key: u64,
    lang: Lang,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let text = match col {
        ProcCol::Cpu => {
            let ids = (("proc-cpu-bar", row_key), ("proc-cpu-x", row_key));
            return load_cell(col.width(), data.cpu, EfHue::Cpu, ids, data.flash.0, window, cx);
        }
        ProcCol::Gpu => {
            let ids = (("proc-gpu-bar", row_key), ("proc-gpu-x", row_key));
            return load_cell(col.width(), data.gpu, EfHue::Gpu, ids, data.flash.1, window, cx);
        }
        ProcCol::Pid => data.pid.map_or_else(|| "—".into(), |pid| pid.to_string()),
        ProcCol::User => data.user.unwrap_or("—").to_string(),
        ProcCol::CpuTime => {
            if data.cpu_time > 0 {
                format_cpu_time(data.cpu_time)
            } else {
                "—".into()
            }
        }
        ProcCol::Mem => format_mem_bytes(data.mem),
        ProcCol::Engine => format_gpu_engines(data.gpu_engines, data.gpu_engine, lang),
        ProcCol::Vram => data
            .gpu_mem
            .filter(|&b| b > 0)
            .map_or_else(|| "—".into(), format_mem_bytes),
        ProcCol::Power => {
            if data.power >= 0.1 {
                format!("{:.1}", data.power)
            } else {
                "—".into()
            }
        }
        ProcCol::Handles => {
            if data.handles > 0 {
                data.handles.to_string()
            } else {
                "—".into()
            }
        }
        ProcCol::Threads => data.threads.to_string(),
        ProcCol::Platform => data.platform.unwrap_or("—").to_string(),
    };
    let ef = Ef::of(cx);
    h_flex()
        .flex_none()
        .w(px(col.width()))
        .justify_end()
        .child(ef_text(EfText::Body, text, ef.ink_body, cx).min_w_0().truncate())
        .into_any_element()
}

/// Load value over a 2 px bar; both glide (in percent, so the spring's 0.35 epsilon is a third of a
/// percent rather than a third of the bar). `flash` plays the threshold-crossed flicker on the value.
fn load_cell(
    width: f32,
    pct: f32,
    hue: EfHue,
    (glide_id, flash_id): (impl Into<ElementId>, impl Into<ElementId>),
    flash: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let shown = motion::glide(glide_id, pct, window, cx);
    let fraction = load_fraction(shown);
    let ef = Ef::of(cx);
    let value = ef_text(EfText::Body, format!("{shown:.1}%"), load_color(pct, ef), cx);
    let value = if flash {
        motion::flicker(value, flash_id, LOAD_BLINKS, 0, cx)
    } else {
        value.into_any_element()
    };
    v_flex()
        .flex_none()
        .w(px(width))
        .items_end()
        .gap(px(2.))
        .child(value)
        .child(
            div()
                .w_full()
                .h(px(2.))
                .child(div().h_full().w(relative(fraction)).bg(ef.hue(hue))),
        )
        .into_any_element()
}

/// 16 px slot ahead of the icon (disclosure on group rows, blank on single rows).
fn lead_slot() -> Div {
    div()
        .flex_none()
        .w(px(LEAD_SLOT_PX))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
}

/// 6×10 play triangle when collapsed, 10×6 caret when expanded.
fn disclosure(expanded: bool, color: Hsla) -> impl IntoElement {
    let (w, h) = if expanded { (10.0, 6.0) } else { (6.0, 10.0) };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let path = if expanded {
                shape::caret_path(bounds)
            } else {
                shape::play_path(bounds)
            };
            if let Some(path) = path {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(w))
    .h(px(h))
}

/// R7 panel: exe name title, PID code, then `body`.
fn inspector_panel(proc: &ProcInfo, body: impl IntoElement) -> EfPanel {
    EfPanel::new()
        .title(proc.name.clone())
        .code(format!("PID {}", proc.pid))
        .child(body)
}

/// Element-id key of a group row: a hash of its group key with the top bit set, so it never
/// meets a PID key and does not move when the group's primary process changes.
fn group_row_key(group_key: &str) -> u64 {
    let mut h = DefaultHasher::new();
    group_key.hash(&mut h);
    (1 << 63) | (h.finish() >> 1)
}

/// 0 below the `notice` threshold, 1 from `notice`, 2 from `danger` (the `load_color` steps).
fn load_level(pct: f32) -> u8 {
    u8::from(pct >= 5.0) + u8::from(pct >= 70.0)
}

/// Interleaves `gap`-wide spacer columns so head cells line up with the row gaps.
fn spaced_columns(columns: Vec<EfColumn>, gap: f32) -> Vec<EfColumn> {
    let mut out = Vec::with_capacity(columns.len() * 2);
    for (ix, column) in columns.into_iter().enumerate() {
        if ix > 0 {
            out.push(EfColumn::fixed("", gap));
        }
        out.push(column);
    }
    out
}

/// Head index of data column `column` in a [`spaced_columns`] header.
const fn head_index(column: usize) -> usize {
    column * 2
}

/// Data column of head index `head` in a [`spaced_columns`] header (`None` for spacers).
fn column_of_head(head: usize) -> Option<usize> {
    head.is_multiple_of(2).then_some(head / 2)
}

/// Sort key of head index `head`: name first, then the active columns, then actions (none).
fn head_sort(head: usize, cols: &[ProcCol]) -> Option<SortCol> {
    match column_of_head(head)? {
        0 => Some(SortCol::Name),
        c => cols.get(c - 1)?.sort_col(),
    }
}

/// Head index showing the sort arrow for `sort`, if that column is visible.
fn sorted_head(sort: SortCol, cols: &[ProcCol]) -> Option<usize> {
    if sort == SortCol::Name {
        return Some(head_index(0));
    }
    cols.iter()
        .position(|c| c.sort_col() == Some(sort))
        .map(|ix| head_index(ix + 1))
}

/// Load percent as a 0..=1 bar fraction (0 when not finite).
fn load_fraction(pct: f32) -> f32 {
    if pct.is_finite() {
        (pct / 100.0).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Load value color: `danger` from 70 %, `notice` from 5 %, else `ink_body`.
fn load_color(pct: f32, ef: &Ef) -> Hsla {
    if pct >= 70.0 {
        ef.danger
    } else if pct >= 5.0 {
        ef.notice
    } else {
        ef.ink_body
    }
}

/// Affinity mask bit of logical CPU `id` (0 beyond the 64-bit mask).
fn cpu_bit(id: u32) -> u64 {
    1u64.checked_shl(id).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmp_ignoring_case_orders_like_lowercased_strings() {
        let names = ["chrome.exe", "Chrome.exe", "DCS.exe", "dwm.exe", "", "a", "B", "搜狗输入法", "Éclair", "éclair2"];
        for a in names {
            for b in names {
                assert_eq!(
                    cmp_ignoring_case(a, b),
                    a.to_lowercase().cmp(&b.to_lowercase()),
                    "{a:?} against {b:?}"
                );
            }
        }
    }

    #[test]
    fn direct_rgba_to_render_image_swaps_to_bgra_without_png_roundtrip() {
        let mut pixels = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            pixels.extend_from_slice(&[0x10, 0x20, 0x30, 0xFF]); // R=0x10, G=0x20, B=0x30, A=0xFF
        }
        let img = rgba_to_render_image(16, 16, pixels).expect("valid RenderImage");
        let bytes = img.as_bytes(0).expect("frame 0 bytes");
        assert_eq!(bytes.len(), 16 * 16 * 4);
        assert_eq!(&bytes[0..4], &[0x30, 0x20, 0x10, 0xFF]); // BGRA
    }

    #[test]
    fn spaced_columns_interleave_gap_spacers() {
        let cols = spaced_columns(
            vec![
                EfColumn::flex("A", 1.0).sortable(),
                EfColumn::fixed("B", 40.0),
                EfColumn::fixed("C", 20.0).right(),
            ],
            8.0,
        );
        assert_eq!(cols.len(), 5);
        assert_eq!(cols[0].label.as_ref(), "A");
        assert_eq!(cols[1].label.as_ref(), "");
        assert_eq!(cols[1].width, Some(8.0));
        assert_eq!(cols[2].label.as_ref(), "B");
        assert_eq!(cols[4].label.as_ref(), "C");
    }

    #[test]
    fn head_index_round_trips_and_skips_spacers() {
        for column in 0..6 {
            assert_eq!(column_of_head(head_index(column)), Some(column));
        }
        assert_eq!(column_of_head(1), None);
        assert_eq!(column_of_head(7), None);
    }

    #[test]
    fn head_sort_maps_name_columns_and_skips_engine_and_actions() {
        let cols = [ProcCol::Pid, ProcCol::Engine, ProcCol::Cpu];
        assert_eq!(head_sort(head_index(0), &cols), Some(SortCol::Name));
        assert_eq!(head_sort(head_index(1), &cols), Some(SortCol::Pid));
        assert_eq!(head_sort(head_index(2), &cols), None);
        assert_eq!(head_sort(head_index(3), &cols), Some(SortCol::Cpu));
        assert_eq!(head_sort(head_index(4), &cols), None);
        assert_eq!(head_sort(1, &cols), None);
    }

    #[test]
    fn sorted_head_round_trips_through_head_sort() {
        let cols = [ProcCol::Pid, ProcCol::Mem, ProcCol::Gpu];
        for sort in [SortCol::Name, SortCol::Pid, SortCol::Mem, SortCol::Gpu] {
            let head = sorted_head(sort, &cols).expect("visible column");
            assert_eq!(head_sort(head, &cols), Some(sort));
        }
        assert_eq!(sorted_head(SortCol::Threads, &cols), None);
    }

    #[test]
    fn load_fraction_clamps_and_rejects_non_finite() {
        assert_eq!(load_fraction(50.0), 0.5);
        assert_eq!(load_fraction(250.0), 1.0);
        assert_eq!(load_fraction(-3.0), 0.0);
        assert_eq!(load_fraction(f32::NAN), 0.0);
        assert_eq!(load_fraction(f32::INFINITY), 0.0);
    }

    #[test]
    fn load_color_uses_inventoried_thresholds() {
        let ef = Ef::dark();
        assert_eq!(load_color(70.0, ef), ef.danger);
        assert_eq!(load_color(69.9, ef), ef.notice);
        assert_eq!(load_color(5.0, ef), ef.notice);
        assert_eq!(load_color(4.9, ef), ef.ink_body);
        assert_eq!(load_color(f32::NAN, ef), ef.ink_body);
    }

    #[test]
    fn load_level_steps_with_load_color() {
        assert_eq!(load_level(4.9), 0);
        assert_eq!(load_level(5.0), 1);
        assert_eq!(load_level(69.9), 1);
        assert_eq!(load_level(70.0), 2);
        assert_eq!(load_level(f32::NAN), 0);
    }

    #[test]
    fn group_row_key_is_stable_and_never_a_pid() {
        assert_eq!(group_row_key("chrome.exe"), group_row_key("chrome.exe"));
        assert_ne!(group_row_key("chrome.exe"), group_row_key("code.exe"));
        assert!(group_row_key("chrome.exe") > u64::from(u32::MAX));
    }

    #[test]
    fn format_gpu_engines_joins_two_active_engines_or_falls_back() {
        let engines = vec![
            ("3D".to_string(), 40.0),
            ("Copy".to_string(), 0.2),
            ("Compute".to_string(), 3.0),
            ("Video Decode".to_string(), 2.0),
        ];
        assert_eq!(format_gpu_engines(&engines, None, Lang::En), "3D 40% · Compute 3%");
        assert_eq!(format_gpu_engines(&[], Some("Copy"), Lang::En), "Copy");
        assert_eq!(format_gpu_engines(&[], None, Lang::En), "—");
    }

    #[test]
    fn cpu_bit_covers_the_mask_and_drops_overflow() {
        assert_eq!(cpu_bit(0), 1);
        assert_eq!(cpu_bit(5), 0b10_0000);
        assert_eq!(cpu_bit(63), 1u64 << 63);
        assert_eq!(cpu_bit(64), 0);
    }

    #[test]
    fn row_and_action_ids_are_unique() {
        let mut seen = HashSet::new();
        for kind in [RowKind::Group, RowKind::Single, RowKind::Details] {
            assert!(seen.insert(kind.row_prefix()));
            for id in kind.action_ids() {
                assert!(seen.insert(id));
            }
        }
        assert_eq!(seen.len(), 15);
    }
}
