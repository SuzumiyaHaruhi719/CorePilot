//! Control Nexus section 01: performance (page specs `design-system/pages/20-nexus.md`, N1,
//! `21-perf-stage.md` and `22-perf-inspector.md`).
//!
//! - Stage: `PerfStageView` (`nexus_perf_stage.rs`), a view of its own under this one, draws the
//!   lit diorama with its production line, the callouts, the module click targets and the key's
//!   leader from the `StageFeed` it asks this view for when it renders.
//! - Bottom-left bar: the subsystem tabs and the card menu.
//! - Right inspector: a smoke plate the scene shows through, with the subsystem's ceramic key over
//!   its top, a dial that straddles its left edge, the hardware's identity and three data rows
//!   beside the dial, then, scrolling, the oscilloscope with its peak tag and the breakdown.
//!
//! Display text is formatted once per telemetry generation (`refresh_texts`), never per frame.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use corepilot_core::gpu::GpuOcInfo;
use corepilot_core::sampler::{self, HISTORY_LEN};
use corepilot_core::sensors::SensorSample;
use corepilot_core::store::PerfCards;
use corepilot_core::sysmon::Metrics;
use corepilot_core::topology::CpuTopology;
use corepilot_core::win_util::{self, Overview};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::shape::{self, Ceramic};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChartFrame, EfChip, EfHue, EfKeyValue,
    EfMenu, EfMenuItem, EfProgress, EfSeries, EfSparkline, EfTab, EfTabs, EfText, EfToggle,
    ProgressKind, TabsKind, ef_text,
};
use corepilot_theme::{
    EndfieldFonts, EndfieldIcon, EndfieldTokens, FxTier, Lang, endfield_icon, tf,
};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Bounds, ClickEvent, Context, Corners, Div, Edges,
    ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, MouseDownEvent, ParentElement,
    Pixels, Point, Render, SharedString, Size, StyleRefinement, Styled, Subscription, Window,
    canvas, div, fill, point, px, relative, size,
};

use super::nexus_perf_stage::{PerfStageView, inspector_w};
use crate::CloseOrBack;
use crate::app_model::CorePilotGlobal;

const GPU_ENGINE_KEYS: [&str; 5] = ["3D", "Copy", "Video Encode", "Video Decode", "Compute"];

/// Placeholder for a missing reading.
const DASH: &str = "—";

/// Side padding of the inspector column.
const PANEL_PAD: f32 = 20.0;
/// The column ends this far above the page's bottom: its backing shows under it.
const COL_FOOT: f32 = 14.0;
/// The plate: the cut of its bottom-left corner, its corner radius, and its backing's offset
/// (left and down).
const PLATE_CUT: f32 = 30.0;
const PLATE_R: f32 = 6.0;
const PLATE_BACK: (f32, f32) = (-10.0, 10.0);
/// The key: its middle from the column's top, how far its left end reaches out of the column and
/// how far it runs past the column's right edge (cut by the page), its height at the left and the
/// right end, its corner radius, its backing's offset and the height of the yellow lip under it.
pub(super) const KEY_YC: f32 = 34.0;
const KEY_OUT: f32 = 36.0;
const KEY_OVER: f32 = 12.0;
const KEY_HL: f32 = 46.0;
const KEY_HR: f32 = 38.0;
const KEY_R: f32 = 5.0;
const KEY_BACK: (f32, f32) = (6.0, 5.0);
const KEY_LIP: f32 = 3.0;
/// The screen's one slope (S4 Revision B).
const KEY_SLOPE: f32 = 12.0 / 42.0;
/// Where the content under the key starts.
const BODY_TOP: f32 = 68.0;
/// The dial: its centre from the column's top-left, the radius of its tick ring, of its well, of
/// its arc (and the arc's width) and of its inner ring; where the scale starts and how far it
/// sweeps, degrees (0 = east, clockwise).
const DIAL_CX: f32 = 62.0;
const DIAL_CY: f32 = 178.0;
const DIAL_R: f32 = 96.0;
const DIAL_WELL: f32 = 106.0;
const DIAL_TRACK_R: f32 = 76.0;
const DIAL_TRACK_W: f32 = 8.0;
const DIAL_INNER_R: f32 = 60.0;
const DIAL_START: f32 = 135.0;
const DIAL_SWEEP: f32 = 270.0;
/// Left edge of what stands beside the dial, and the height of that fixed block under the key.
const SIDE_X: f32 = 186.0;
const HERO_H: f32 = 224.0;
/// A data row beside the dial, and the gap between two.
const ROW_H: f32 = 30.0;
const ROW_GAP: f32 = 4.0;
/// Columns of the per-thread grid and of the GPU engine grid.
const CORE_COLUMNS: usize = 4;
const ENGINE_COLUMNS: usize = 2;
const GRID_GAP: f32 = 4.0;
/// Gap between core cells, a core cell's height, and the per-core load (%) from which a core
/// lifts off as a ceramic chip.
const CORE_GAP: f32 = 10.0;
const CORE_CELL_H: f32 = 44.0;
const HOT_AT: f32 = 75.0;
const CELL_PAD: f32 = 6.0;
const CELL_SPARK_H: f32 = 20.0;
const GAUGE_DANGER: f32 = 0.92;
/// Memory pressure from which the RAM bar turns danger and its row flickers.
const RAM_DANGER: f32 = 0.88;
const SCOPE_H: f32 = 136.0;
/// Height of the subsystem tab strip (one `EfTabs` Block row).
const TAB_STRIP_H: f32 = 32.0;

/// Hardware subsystem identifiers for the open 3D spatial matrix & focused inspector.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SubsystemKind {
    Cpu,
    Gpu,
    Mem,
    Disk,
    Net,
    Power,
}

impl SubsystemKind {
    pub const ALL: [Self; 6] = [
        Self::Cpu,
        Self::Gpu,
        Self::Mem,
        Self::Disk,
        Self::Net,
        Self::Power,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Cpu => 0,
            Self::Gpu => 1,
            Self::Mem => 2,
            Self::Disk => 3,
            Self::Net => 4,
            Self::Power => 5,
        }
    }

    #[inline]
    pub const fn icon(self) -> EndfieldIcon {
        match self {
            Self::Cpu => EndfieldIcon::Cpu,
            Self::Gpu => EndfieldIcon::Gpu,
            Self::Mem => EndfieldIcon::Memory,
            Self::Disk => EndfieldIcon::HardDrive,
            Self::Net => EndfieldIcon::Network,
            Self::Power => EndfieldIcon::Bolt,
        }
    }

    #[inline]
    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Mem => "RAM",
            Self::Disk => "DISK",
            Self::Net => "NET",
            Self::Power => "PWR",
        }
    }

    #[inline]
    pub const fn short_label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Cpu, Lang::Zh) => "处理器",
            (Self::Cpu, Lang::En) => "CPU",
            (Self::Gpu, Lang::Zh) => "显卡",
            (Self::Gpu, Lang::En) => "GPU",
            (Self::Mem, Lang::Zh) => "内存",
            (Self::Mem, Lang::En) => "RAM",
            (Self::Disk, Lang::Zh) => "磁盘",
            (Self::Disk, Lang::En) => "DISK",
            (Self::Net, Lang::Zh) => "网络",
            (Self::Net, Lang::En) => "NET",
            (Self::Power, Lang::Zh) => "功耗",
            (Self::Power, Lang::En) => "PWR",
        }
    }

    /// The code on the inspector's key: the tag printed on the unit in the scene.
    pub const fn unit_code(self) -> &'static str {
        match self {
            Self::Cpu => "CPU-01 · COMPUTE",
            Self::Gpu => "GPU-02 · RENDER",
            Self::Mem => "MEM-05 · MEMORY",
            Self::Disk => "DISK-03 · STORAGE",
            Self::Net => "NET-06 · RELAY",
            Self::Power => "PWR-07 · POWER",
        }
    }

    /// Identity hue of the subsystem (callout, link light, primary chart series).
    pub(crate) const fn hue(self) -> EfHue {
        match self {
            Self::Cpu => EfHue::Cpu,
            Self::Gpu => EfHue::Gpu,
            Self::Mem => EfHue::Vram,
            Self::Disk => EfHue::Disk,
            Self::Net => EfHue::Net,
            Self::Power => EfHue::Power,
        }
    }
}

/// Width of one of `columns` equal cells across `width` with `gap` between neighbours.
fn cell_width(width: f32, columns: usize, gap: f32) -> f32 {
    let columns = columns.max(1);
    ((width - gap * (columns - 1) as f32) / columns as f32)
        .floor()
        .max(0.0)
}

/// Decimal places of the numeric `text`.
fn decimals_of(text: &str) -> usize {
    text.split_once('.').map_or(0, |(_, frac)| frac.len())
}

/// `value` printed with as many decimals as the numeric `template` has.
fn with_decimals_of(value: f32, template: &str) -> String {
    let decimals = decimals_of(template);
    format!("{value:.decimals$}")
}

/// `text` split at its decimal point: what stands before it, then the point and what follows
/// (`""` without a point).
fn split_number(text: &str) -> (&str, &str) {
    text.find('.').map_or((text, ""), |at| text.split_at(at))
}

/// The newest sample of `points` that equals their maximum, as its index and value; `None` under
/// two samples or without a finite one.
fn peak_of(points: &[f32]) -> Option<(usize, f32)> {
    if points.len() < 2 {
        return None;
    }
    points
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, v)| v.is_finite())
        .fold(None, |best: Option<(usize, f32)>, (i, v)| match best {
            Some((_, top)) if v < top => best,
            _ => Some((i, v)),
        })
}

/// `text` gliding toward its number under `id`: a finite number glides in its last shown decimal
/// and keeps its decimals; anything else is returned as it is.
fn glided(id: ElementId, text: &SharedString, window: &mut Window, cx: &mut App) -> SharedString {
    match text.parse::<f32>() {
        Ok(target) if target.is_finite() => {
            let scale = 10_f32.powi(decimals_of(text) as i32);
            with_decimals_of(motion::glide(id, target * scale, window, cx) / scale, text).into()
        }
        _ => text.clone(),
    }
}

/// Finite min and max of `samples`; `(0, 1)` without finite samples, padded when flat.
fn padded_range(samples: &[f32]) -> (f32, f32) {
    let (lo, hi) = samples
        .iter()
        .filter(|v| v.is_finite())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    if lo > hi {
        (0.0, 1.0)
    } else if hi - lo < 1e-5 {
        let pad = (hi.abs() * 0.1).max(1.0);
        (lo - pad, hi + pad)
    } else {
        (lo, hi)
    }
}

/// One value scale shared by two series: the union of their padded ranges.
fn shared_range(a: &[f32], b: &[f32]) -> (f32, f32) {
    let (lo_a, hi_a) = padded_range(a);
    let (lo_b, hi_b) = padded_range(b);
    (lo_a.min(lo_b), hi_a.max(hi_b))
}

struct RingSeries {
    buf: VecDeque<f32>,
    cap: usize,
    shared: Arc<[f32]>,
}

impl RingSeries {
    fn new(cap: usize) -> Self {
        let buf = VecDeque::from(vec![0.0; cap]);
        let shared = Arc::from(vec![0.0_f32; cap]);
        Self { buf, cap, shared }
    }

    fn seed_from_f32(&mut self, src: &[f32]) {
        self.buf.clear();
        if src.len() >= self.cap {
            let start = src.len() - self.cap;
            for &v in &src[start..] {
                self.buf.push_back(if v.is_finite() { v } else { 0.0 });
            }
        } else {
            let pad = self.cap - src.len();
            for _ in 0..pad {
                self.buf.push_back(0.0);
            }
            for &v in src {
                self.buf.push_back(if v.is_finite() { v } else { 0.0 });
            }
        }
        self.rebuild_shared();
    }

    fn seed_from_f64_scaled(&mut self, src: &[f64], div: f64) {
        self.buf.clear();
        let start = src.len().saturating_sub(self.cap);
        let pad = self.cap.saturating_sub(src.len());
        for _ in 0..pad {
            self.buf.push_back(0.0);
        }
        for &v in &src[start..] {
            let scaled = (v / div) as f32;
            self.buf.push_back(if scaled.is_finite() && scaled >= 0.0 {
                scaled
            } else {
                0.0
            });
        }
        self.rebuild_shared();
    }

    fn push(&mut self, val: f32) {
        let v = if val.is_finite() { val } else { 0.0 };
        if self.buf.len() >= self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(v);
        self.rebuild_shared();
    }

    fn rebuild_shared(&mut self) {
        let mut out = Vec::with_capacity(self.buf.len());
        out.extend(self.buf.iter().copied());
        self.shared = Arc::from(out);
    }

    #[inline]
    fn data(&self) -> Arc<[f32]> {
        Arc::clone(&self.shared)
    }
}

/// One of the three inspector stats. A rate keeps its unit apart so the number alone glides.
struct StatCell {
    label: &'static str,
    value: SharedString,
    unit: SharedString,
    danger: bool,
}

/// Stat cell; a missing value shows `DASH`.
fn stat(
    label: &'static str,
    value: Option<String>,
    unit: impl Into<SharedString>,
    danger: bool,
) -> StatCell {
    StatCell {
        label,
        value: value.map_or(SharedString::new_static(DASH), Into::into),
        unit: unit.into(),
        danger,
    }
}

/// Stat cell for a byte rate.
fn rate_stat(label: &'static str, bytes_per_sec: Option<u64>) -> StatCell {
    match bytes_per_sec.map(rate_parts) {
        Some((value, unit)) => stat(label, Some(value), unit, false),
        None => stat(label, None, "", false),
    }
}

/// Everything the inspector shows for one subsystem above its breakdown.
struct Readout {
    caption: &'static str,
    /// Caption of the dial's reading.
    dial: &'static str,
    model: SharedString,
    hero: SharedString,
    hero_unit: &'static str,
    badge: SharedString,
    gauge: f32,
    /// What the dial's scale ends at.
    gauge_max: SharedString,
    stats: [StatCell; 3],
    y_top: SharedString,
    series: Vec<EfSeries>,
    range: (f32, f32),
    /// Unit of the first series, as the peak tag prints it.
    peak_unit: &'static str,
}

/// One breakdown grid cell: name and value over the history its sparkline draws.
struct GridCell {
    id: ElementId,
    name: SharedString,
    value: SharedString,
    history: Arc<[f32]>,
    /// A core at or above `HOT_AT`: it lifts off as a ceramic chip. Never set for an engine.
    hot: bool,
}

/// One CPU cluster of the per-thread grid.
struct CoreGroup {
    title: SharedString,
    tag: SharedString,
    hue: EfHue,
    cells: Vec<GridCell>,
}

/// Breakdown under the stats (R4).
enum Breakdown {
    /// CPU without cluster topology.
    None,
    Cores {
        groups: Vec<CoreGroup>,
    },
    Engines {
        cells: Vec<GridCell>,
        rows: [(SharedString, SharedString); 2],
    },
    Memory {
        pressure: SharedString,
        fraction: f32,
    },
    /// Left/right split; `fraction` is `None` unless both sides are read.
    Share {
        left: SharedString,
        right: SharedString,
        fraction: Option<f32>,
    },
}

/// Display text of one subsystem for one telemetry generation.
struct Texts {
    readout: Readout,
    breakdown: Breakdown,
    /// Callout value and sub line.
    callout: (SharedString, SharedString),
}

/// What the stage (`PerfStageView`) draws from, built when it asks (P4, Revision A).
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
    /// Where the inspector key's left end points, page-local: its leader starts here.
    pub key_port: Point<Pixels>,
}

pub struct NexusPerfView {
    overview: Overview,
    topo: CpuTopology,
    bg_record: bool,
    perf_cards: PerfCards,
    cards_picker_open: bool,
    /// Focused while the card menu is open so Escape (`CloseOrBack`) reaches its action handler.
    menu_focus: FocusHandle,
    active_subsystem: SubsystemKind,
    /// Size of the page's area as last measured by its canvas.
    measured_page: Option<Size<Pixels>>,
    /// The stage under this view (P3).
    stage: Entity<PerfStageView>,
    /// A cached view is rendered again only when notified: the theme, language, effects tier,
    /// fonts and runtime change what it shows.
    _globals: [Subscription; 5],

    /// Telemetry generation, bumped on every snapshot.
    generation: u64,
    /// Generation and language `texts` were formatted for.
    texts_key: Option<(u64, Lang)>,
    /// Display text by `SubsystemKind::index()`.
    texts: Vec<Texts>,

    // Latest snapshots (O(1) Arc handoff from sampler)
    metrics: Arc<Metrics>,
    sensors: Arc<SensorSample>,
    gpu_info: GpuOcInfo,
    gpu_engines: HashMap<String, f64>,

    // 60-pt rolling oscilloscope rings (only active channels consumed by the inspector)
    cpu_ring: RingSeries,
    mem_ring: RingSeries,
    gpu_ring: RingSeries,
    vram_ring: RingSeries,
    disk_read_ring: RingSeries,
    disk_write_ring: RingSeries,
    net_down_ring: RingSeries,
    net_up_ring: RingSeries,
    power_ring: RingSeries,
    gpu_power_ring: RingSeries,
    /// Per-logical-CPU 40-pt rolling history rings (seeded from sampler `per_core`).
    per_core_rings: Vec<RingSeries>,
    /// Per-GPU-engine 60-pt rolling history rings (3D/Copy/Enc/Dec/Compute + active extras).
    gpu_engine_rings: HashMap<String, RingSeries>,
}

impl NexusPerfView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let state = rt.app_state();
        let overview = rt.overview();
        let topo = win_util::get_topology(&state);
        let settings = rt.settings();

        let metrics = sampler::metrics_snapshot();
        let sensors = sampler::sensors_snapshot();
        let gpu_engines = corepilot_core::process::gpu_engine_loads();

        let mut cpu_ring = RingSeries::new(HISTORY_LEN);
        let mut mem_ring = RingSeries::new(HISTORY_LEN);
        let mut gpu_ring = RingSeries::new(HISTORY_LEN);
        let mut vram_ring = RingSeries::new(HISTORY_LEN);
        let mut disk_read_ring = RingSeries::new(HISTORY_LEN);
        let mut disk_write_ring = RingSeries::new(HISTORY_LEN);
        let mut net_down_ring = RingSeries::new(HISTORY_LEN);
        let mut net_up_ring = RingSeries::new(HISTORY_LEN);
        let mut power_ring = RingSeries::new(HISTORY_LEN);
        let mut gpu_power_ring = RingSeries::new(HISTORY_LEN);

        let hist = sampler::metrics_history_snapshot();
        if hist.recording {
            cpu_ring.seed_from_f32(&hist.cpu);
            mem_ring.seed_from_f32(&hist.mem_pct);
            gpu_ring.seed_from_f32(&hist.gpu);
            net_down_ring.seed_from_f64_scaled(&hist.net_down, 1024.0 * 1024.0);
            net_up_ring.seed_from_f64_scaled(&hist.net_up, 1024.0 * 1024.0);
            power_ring.seed_from_f32(&hist.power);
        } else {
            cpu_ring.push(metrics.cpu_overall);
            mem_ring.push(mem_pct_of(&metrics));
            if let Some(g) = sensors.gpu_pct {
                gpu_ring.push(g);
            }
            if let Some(down) = sensors.net_down {
                net_down_ring.push(down as f32 / (1024.0 * 1024.0));
            }
            if let Some(up) = sensors.net_up {
                net_up_ring.push(up as f32 / (1024.0 * 1024.0));
            }
            if let Some(pwr) = combined_power_w(&sensors) {
                power_ring.push(pwr);
            }
        }

        if let Some(r) = sensors.disk_read {
            disk_read_ring.push(r as f32 / (1024.0 * 1024.0));
        }
        if let Some(w) = sensors.disk_write {
            disk_write_ring.push(w as f32 / (1024.0 * 1024.0));
        }
        if let Some(gp) = sensors.gpu_power.filter(|v| v.is_finite()) {
            gpu_power_ring.push(gp);
        }
        if let Some(vp) = vram_pct_of(&sensors, None) {
            vram_ring.push(vp);
        }

        let core_count = (topo.logical_count as usize).max(metrics.per_core.len());
        let mut per_core_rings: Vec<RingSeries> = (0..core_count)
            .map(|_| RingSeries::new(40))
            .collect();
        for (i, ring) in per_core_rings.iter_mut().enumerate() {
            if let Some(src) = hist.per_core.get(i).filter(|v| !v.is_empty()) {
                ring.seed_from_f32(src);
            } else if let Some(&v) = metrics.per_core.get(i) {
                ring.push(v);
            }
        }

        let mut gpu_engine_rings: HashMap<String, RingSeries> = HashMap::new();
        for &k in &GPU_ENGINE_KEYS {
            let mut r = RingSeries::new(HISTORY_LEN);
            if let Some(&v) = gpu_engines.get(k) {
                r.push(v as f32);
            }
            gpu_engine_rings.insert(k.to_string(), r);
        }

        let initial_sub = SubsystemKind::ALL
            .into_iter()
            .find(|&k| card_enabled(&settings.perf_cards, k))
            .unwrap_or(SubsystemKind::Cpu);
        let perf = cx.entity();
        let stage = cx.new(|cx| PerfStageView::new(&perf, window, cx));

        Self {
            overview,
            topo,
            bg_record: settings.bg_record,
            perf_cards: settings.perf_cards,
            cards_picker_open: false,
            menu_focus: cx.focus_handle(),
            active_subsystem: initial_sub,
            measured_page: None,
            stage,
            _globals: [
                cx.observe_global::<EndfieldTokens>(|_, cx| cx.notify()),
                cx.observe_global::<Lang>(|_, cx| cx.notify()),
                cx.observe_global::<FxTier>(|_, cx| cx.notify()),
                cx.observe_global::<EndfieldFonts>(|_, cx| cx.notify()),
                cx.observe_global::<CorePilotGlobal>(|_, cx| cx.notify()),
            ],
            generation: 0,
            texts_key: None,
            texts: Vec::new(),
            metrics,
            sensors,
            gpu_info: GpuOcInfo::default(),
            gpu_engines,
            cpu_ring,
            mem_ring,
            gpu_ring,
            vram_ring,
            disk_read_ring,
            disk_write_ring,
            net_down_ring,
            net_up_ring,
            power_ring,
            gpu_power_ring,
            per_core_rings,
            gpu_engine_rings,
        }
    }

    /// The stage under this view.
    pub(crate) fn stage_view(&self) -> &Entity<PerfStageView> {
        &self.stage
    }

    /// What the stage draws from, built from this view's state at this moment (Revision A): the
    /// page's size, the selection, the cards, the callout texts, how hard every unit works (the
    /// share its gauge shows) and where the key's leader starts.
    pub(crate) fn stage_feed(&mut self, lang: Lang, viewport: Size<Pixels>) -> StageFeed {
        self.refresh_texts(lang);
        let page = self.page_size(viewport);
        let page_w = f32::from(page.width);
        let texts = &self.texts;
        StageFeed {
            page,
            focused: self.active_subsystem,
            enabled: SubsystemKind::ALL.map(|kind| card_enabled(&self.perf_cards, kind)),
            callout: std::array::from_fn(|i| texts[i].callout.clone()),
            loads: std::array::from_fn(|i| unit_load(texts[i].readout.gauge)),
            key_port: point(
                px(page_w - inspector_w(page_w) - KEY_OUT - 6.0),
                px(KEY_YC),
            ),
        }
    }

    pub fn focus_subsystem(&mut self, kind: SubsystemKind, cx: &mut Context<Self>) {
        if self.active_subsystem != kind {
            self.active_subsystem = kind;
            cx.notify();
        }
    }

    fn toggle_perf_card(&mut self, kind: SubsystemKind, cx: &mut Context<Self>) {
        let enabled_count = SubsystemKind::ALL
            .into_iter()
            .filter(|&k| card_enabled(&self.perf_cards, k))
            .count();
        let currently = card_enabled(&self.perf_cards, kind);
        if currently && enabled_count <= 1 {
            return;
        }
        set_card_enabled(&mut self.perf_cards, kind, !currently);
        if !card_enabled(&self.perf_cards, self.active_subsystem) {
            if let Some(first) = SubsystemKind::ALL
                .into_iter()
                .find(|&k| card_enabled(&self.perf_cards, k))
            {
                self.active_subsystem = first;
            }
        }
        let next_cards = self.perf_cards.clone();
        CorePilotGlobal::runtime(cx).update_settings(|s| {
            s.perf_cards = next_cards;
        });
        cx.notify();
    }

    pub fn reload_settings(&mut self, cx: &mut Context<Self>) {
        let s = CorePilotGlobal::runtime(cx).settings();
        let mut changed = false;
        if self.bg_record != s.bg_record {
            self.bg_record = s.bg_record;
            changed = true;
        }
        if self.perf_cards.cpu != s.perf_cards.cpu
            || self.perf_cards.gpu != s.perf_cards.gpu
            || self.perf_cards.mem != s.perf_cards.mem
            || self.perf_cards.disk != s.perf_cards.disk
            || self.perf_cards.net != s.perf_cards.net
            || self.perf_cards.power != s.perf_cards.power
        {
            self.perf_cards = s.perf_cards;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// Push fresh lock-free snapshots from `ControlNexusView`'s single generation watcher.
    /// Notifies GPUI ONLY when `is_visible == true` so hidden sections trigger zero repaints.
    pub fn push_telemetry(
        &mut self,
        metrics: Arc<Metrics>,
        sensors: Arc<SensorSample>,
        is_visible: bool,
        cx: &mut Context<Self>,
    ) {
        self.cpu_ring.push(metrics.cpu_overall);
        self.mem_ring.push(mem_pct_of(&metrics));
        self.gpu_ring.push(sensors.gpu_pct.unwrap_or(0.0));
        self.disk_read_ring
            .push(sensors.disk_read.unwrap_or(0) as f32 / (1024.0 * 1024.0));
        self.disk_write_ring
            .push(sensors.disk_write.unwrap_or(0) as f32 / (1024.0 * 1024.0));
        self.net_down_ring
            .push(sensors.net_down.unwrap_or(0) as f32 / (1024.0 * 1024.0));
        self.net_up_ring
            .push(sensors.net_up.unwrap_or(0) as f32 / (1024.0 * 1024.0));
        self.power_ring
            .push(combined_power_w(&sensors).unwrap_or(0.0));
        self.gpu_power_ring
            .push(self.effective_gpu_power(&sensors).unwrap_or(0.0));

        if self.per_core_rings.len() < metrics.per_core.len() {
            self.per_core_rings
                .resize_with(metrics.per_core.len(), || RingSeries::new(40));
        }
        for (i, &v) in metrics.per_core.iter().enumerate() {
            if let Some(ring) = self.per_core_rings.get_mut(i) {
                ring.push(v.clamp(0.0, 100.0));
            }
        }

        if let Some(vp) = vram_pct_of(&sensors, Some(&self.gpu_info)) {
            self.vram_ring.push(vp);
        }

        self.metrics = metrics;
        self.sensors = sensors;
        self.generation = self.generation.wrapping_add(1);

        if is_visible {
            cx.notify();
        }
    }

    /// Receive off-UI-thread NVML GPU detail & PDH 5-engine snapshot (called only when visible).
    /// Re-renders only when the GPU or power subsystem is open or a callout it feeds changed.
    pub fn update_gpu_detail(
        &mut self,
        gpu_info: GpuOcInfo,
        engines: HashMap<String, f64>,
        cx: &mut Context<Self>,
    ) {
        let shown_before = [
            self.compact_metric_str(SubsystemKind::Gpu),
            self.compact_metric_str(SubsystemKind::Power),
        ];
        for &k in &GPU_ENGINE_KEYS {
            let val = engines.get(k).copied().unwrap_or(0.0).clamp(0.0, 100.0) as f32;
            self.gpu_engine_rings
                .entry(k.to_string())
                .or_insert_with(|| RingSeries::new(HISTORY_LEN))
                .push(val);
        }
        for (k, &v) in &engines {
            if !GPU_ENGINE_KEYS.contains(&k.as_str()) && v >= 0.5 {
                self.gpu_engine_rings
                    .entry(k.clone())
                    .or_insert_with(|| RingSeries::new(HISTORY_LEN))
                    .push(v.clamp(0.0, 100.0) as f32);
            }
        }
        self.gpu_info = gpu_info;
        self.gpu_engines = engines;
        self.generation = self.generation.wrapping_add(1);
        let shown_after = [
            self.compact_metric_str(SubsystemKind::Gpu),
            self.compact_metric_str(SubsystemKind::Power),
        ];
        if shown_before != shown_after
            || matches!(
                self.active_subsystem,
                SubsystemKind::Gpu | SubsystemKind::Power
            )
        {
            cx.notify();
        }
    }

    fn toggle_bg_record(&mut self, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_settings(|s| s.bg_record = !s.bg_record);
        self.bg_record = rt.settings().bg_record;
        cx.notify();
    }

    #[inline]
    fn effective_gpu_pct(&self) -> Option<f32> {
        self.sensors
            .gpu_pct
            .filter(|v| v.is_finite())
            .or_else(|| {
                self.gpu_info
                    .available
                    .then_some(self.gpu_info.utilization_gpu as f32)
            })
            .map(|v| v.clamp(0.0, 100.0))
    }

    #[inline]
    fn effective_gpu_temp(&self) -> Option<f32> {
        if self.gpu_info.available && self.gpu_info.temp_valid {
            Some(self.gpu_info.temperature as f32)
        } else {
            self.sensors.gpu_temp.filter(|v| v.is_finite())
        }
    }

    #[inline]
    fn effective_gpu_power(&self, sensors: &SensorSample) -> Option<f32> {
        if self.gpu_info.available && self.gpu_info.power_valid {
            Some(self.gpu_info.power_usage_w as f32)
        } else {
            sensors.gpu_power.filter(|v| v.is_finite())
        }
    }

    /// Formats the display text once per telemetry generation and language.
    fn refresh_texts(&mut self, lang: Lang) {
        let key = Some((self.generation, lang));
        if self.texts_key == key {
            return;
        }
        self.texts = SubsystemKind::ALL
            .into_iter()
            .map(|kind| {
                let (value, sub) = self.compact_metric_str(kind);
                Texts {
                    readout: self.readout(kind, lang),
                    breakdown: self.breakdown(kind, lang),
                    callout: (value.into(), sub.into()),
                }
            })
            .collect();
        self.texts_key = key;
    }

    fn compact_metric_str(&self, kind: SubsystemKind) -> (String, String) {
        match kind {
            SubsystemKind::Cpu => {
                let pct = format!("{:.0}%", self.metrics.cpu_overall.clamp(0.0, 100.0));
                let sub = self
                    .sensors
                    .cpu_temp
                    .filter(|v| v.is_finite())
                    .map(|c| format!("{c:.0}°C"))
                    .unwrap_or_else(|| DASH.into());
                (pct, sub)
            }
            SubsystemKind::Gpu => {
                let pct = self
                    .effective_gpu_pct()
                    .map(|v| format!("{v:.0}%"))
                    .unwrap_or_else(|| DASH.into());
                let sub = self
                    .effective_gpu_temp()
                    .map(|c| format!("{c:.0}°C"))
                    .unwrap_or_else(|| DASH.into());
                (pct, sub)
            }
            SubsystemKind::Mem => {
                let pct = format!("{:.0}%", mem_pct_of(&self.metrics).clamp(0.0, 100.0));
                let sub = format!("{:.1} GB", bytes_to_gb(self.metrics.mem_used));
                (pct, sub)
            }
            SubsystemKind::Disk => {
                let pct = self
                    .sensors
                    .disk_pct
                    .filter(|v| v.is_finite())
                    .map(|v| format!("{v:.0}%"))
                    .unwrap_or_else(|| DASH.into());
                let io = match (self.sensors.disk_read, self.sensors.disk_write) {
                    (Some(r), Some(w)) => format_rate_bytes(r.saturating_add(w)),
                    (Some(r), None) => format_rate_bytes(r),
                    (None, Some(w)) => format_rate_bytes(w),
                    (None, None) => DASH.into(),
                };
                (pct, io)
            }
            SubsystemKind::Net => {
                let tot = match (self.sensors.net_down, self.sensors.net_up) {
                    (Some(d), Some(u)) => Some(d.saturating_add(u)),
                    (Some(d), None) => Some(d),
                    (None, Some(u)) => Some(u),
                    (None, None) => None,
                };
                let primary = tot.map(format_rate_bytes).unwrap_or_else(|| DASH.into());
                let sub = match (self.sensors.net_down, self.sensors.net_up) {
                    (Some(d), Some(u)) => format!(
                        "↓{:.1} ↑{:.1}M",
                        d as f64 / 1_048_576.0,
                        u as f64 / 1_048_576.0
                    ),
                    _ => DASH.into(),
                };
                (primary, sub)
            }
            SubsystemKind::Power => {
                let cpu_w = self.sensors.cpu_power.filter(|v| v.is_finite());
                let gpu_w = self.effective_gpu_power(&self.sensors);
                let tot = match (cpu_w, gpu_w) {
                    (Some(c), Some(g)) => Some(c + g),
                    (Some(c), None) => Some(c),
                    (None, Some(g)) => Some(g),
                    (None, None) => None,
                };
                let primary = tot.map(|w| format!("{w:.0}W")).unwrap_or_else(|| DASH.into());
                let sub = match (cpu_w, gpu_w) {
                    (Some(c), Some(g)) => format!("C{c:.0} · G{g:.0}"),
                    (Some(c), None) => format!("CPU {c:.0}W"),
                    (None, Some(g)) => format!("GPU {g:.0}W"),
                    (None, None) => DASH.into(),
                };
                (primary, sub)
            }
        }
    }

    /// Size of the page's area: the last measured size, or an estimate from `viewport` before the
    /// first paint.
    fn page_size(&self, viewport: Size<Pixels>) -> Size<Pixels> {
        self.measured_page
            .unwrap_or_else(|| page_estimate(viewport))
    }

    /// Bottom-left bar (R2): the subsystem tabs and the card menu.
    fn render_bottom_bar(
        &self,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.active_subsystem;
        let view = cx.entity();

        // Bottom-left bar: subsystem tabs for the enabled cards (swapped when the set changes), then
        // the card menu button.
        let mask = SubsystemKind::ALL
            .into_iter()
            .filter(|&kind| card_enabled(&self.perf_cards, kind))
            .fold(0_u64, |mask, kind| mask | (1_u64 << kind.index()));
        let tabs = motion::swap(
            "perf-tabs",
            mask,
            SwapDir::None,
            |mask, _, _| {
                let enabled: Vec<SubsystemKind> = SubsystemKind::ALL
                    .into_iter()
                    .filter(|kind| (mask >> kind.index()) & 1 == 1)
                    .collect();
                let items = enabled
                    .iter()
                    .map(|kind| EfTab::new(kind.short_label(lang)).icon(kind.icon()))
                    .collect();
                let position = enabled.iter().position(|&kind| kind == focused);
                let tab_view = view.clone();
                let tabs = EfTabs::new(
                    "perf-subsystem",
                    TabsKind::Block,
                    items,
                    position.unwrap_or(0),
                )
                .on_select(move |ix, _, cx| {
                    if let Some(&kind) = enabled.get(ix) {
                        tab_view.update(cx, |this, cx| this.focus_subsystem(kind, cx));
                    }
                });
                let tabs = if position.is_some() {
                    tabs
                } else {
                    tabs.none_selected()
                };
                Some(tabs.into_any_element())
            },
            window,
            cx,
        );

        // The card menu leaves over LEAVE when it closes (inert while it leaves); the last
        // enabled card cannot be turned off.
        let menu_t = motion::leaving(
            "perf-card-menu-presence",
            self.cards_picker_open,
            dur::LEAVE,
            window,
            cx,
        );
        let enabled_count = mask.count_ones();
        let menu = || {
            let items = SubsystemKind::ALL
                .into_iter()
                .map(|kind| {
                    let on = card_enabled(&self.perf_cards, kind);
                    EfMenuItem::new(kind.short_label(lang))
                        .checked(on)
                        .disabled(on && enabled_count <= 1)
                })
                .collect();
            EfMenu::new("perf-card-menu", items).label(tf(lang, "显示卡片:", "CARDS:"))
        };
        let mut cards = v_flex().items_start().gap(px(2.));
        if let Some(t) = menu_t {
            if self.cards_picker_open {
                let on_pick = cx.listener(|this, ix: &usize, _, cx| {
                    if let Some(&kind) = SubsystemKind::ALL.get(*ix) {
                        this.toggle_perf_card(kind, cx);
                    }
                });
                cards = cards
                    .track_focus(&self.menu_focus)
                    .on_action(cx.listener(|this, _: &CloseOrBack, _, cx| {
                        this.cards_picker_open = false;
                        cx.notify();
                    }))
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.cards_picker_open = false;
                        cx.notify();
                    }))
                    .child(
                        menu()
                            .presence(t)
                            .on_pick(move |ix, window, cx| on_pick(&ix, window, cx)),
                    );
            } else {
                cards = cards.child(menu().presence(t).inert(true));
            }
        }
        cards = cards.child(
            EfButton::new("perf-cards", tf(lang, "卡片", "Cards"), ButtonKind::Secondary)
                .size(ButtonSize::Small)
                .icon(EndfieldIcon::Sliders)
                .selected(self.cards_picker_open)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.cards_picker_open = !this.cards_picker_open;
                    if this.cards_picker_open {
                        window.focus(&this.menu_focus, cx);
                    }
                    cx.notify();
                })),
        );

        h_flex()
            .absolute()
            .left_0()
            .bottom_0()
            .gap(px(8.))
            .items_end()
            .child(div().flex_none().h(px(TAB_STRIP_H)).child(tabs))
            .child(cards)
    }

    /// Right inspector (22-perf-inspector.md Q2): the smoke plate, the dial that straddles its
    /// left edge, the body that swaps upward per subsystem, and the key over the plate's top.
    fn render_focused_inspector(
        &self,
        inspector_w: f32,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = cx.entity();
        let ef = Ef::of(cx);
        let kind = self.active_subsystem;
        let content_w = inspector_w - PANEL_PAD * 2.0;

        let plate = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| paint_plate(window, bounds, ef),
        )
        .absolute()
        .inset_0();

        // Outside the swap and outside every clip: its left 44 px stand outside the column.
        let dial = div()
            .absolute()
            .left(px(DIAL_CX - DIAL_WELL))
            .top(px(DIAL_CY - DIAL_WELL))
            .size(px(DIAL_WELL * 2.0))
            .child(self.render_dial(kind, lang, window, cx));

        let body = motion::swap(
            "perf-inspector",
            kind.index() as u64,
            SwapDir::Up,
            |key, window, cx| {
                let kind = *SubsystemKind::ALL.get(key as usize)?;
                Some(self.render_inspector_body(kind, &view, lang, content_w, window, cx))
            },
            window,
            cx,
        );

        div()
            .absolute()
            .top_0()
            .right_0()
            .bottom(px(COL_FOOT))
            .w(px(inspector_w))
            .occlude()
            .child(plate)
            .child(dial)
            .child(
                div()
                    .absolute()
                    .top(px(BODY_TOP))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(body),
            )
            .child(self.render_key(kind, window, cx))
    }

    /// The key (Q3): the subsystem's name plate, a ceramic key that reaches out of the column
    /// toward the scene, last so it lies over the plate's top. It takes no pointer event.
    fn render_key(
        &self,
        kind: SubsystemKind,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let c = Ceramic::of(ef);
        let plate = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| paint_key(window, bounds, ef, &c),
        )
        .absolute()
        .inset_0();
        let label = motion::swap(
            "perf-key",
            kind.index() as u64,
            SwapDir::Up,
            |key, _, cx| {
                let kind = *SubsystemKind::ALL.get(key as usize)?;
                let caption = self.texts[kind.index()].readout.caption;
                Some(
                    h_flex()
                        .size_full()
                        .items_center()
                        .gap(px(10.))
                        .child(endfield_icon(kind.icon(), 14.0, c.icon))
                        .child(ef_text(EfText::Section, caption, c.ink, cx).min_w_0().truncate())
                        .child(div().flex_1())
                        .child(
                            ef_text(EfText::Label, kind.unit_code(), c.ink_secondary, cx)
                                .flex_none()
                                .whitespace_nowrap(),
                        )
                        .into_any_element(),
                )
            },
            window,
            cx,
        );
        div()
            .absolute()
            .left(px(-KEY_OUT))
            .right(px(-KEY_OVER))
            .top(px(KEY_YC - KEY_HL / 2.0))
            .h(px(KEY_HL))
            .child(plate)
            .child(
                h_flex()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .gap(px(10.))
                    .pl(px(KEY_OUT + PANEL_PAD))
                    .pr(px(KEY_OVER + PANEL_PAD))
                    .child(label),
            )
    }

    /// The dial (Q4): the well with its ticks, the gauge's arc and the pointer, the reading inside
    /// it and the two ends of its scale. It stands outside the swap: its values follow `kind`.
    fn render_dial(
        &self,
        kind: SubsystemKind,
        lang: Lang,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let r = &self.texts[kind.index()].readout;
        let fraction =
            motion::glide(("perf-gauge-glide", kind.index()), r.gauge * 100.0, window, cx) / 100.0;
        let danger = r.gauge >= GAUGE_DANGER;
        let face = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| paint_dial(window, bounds, fraction, danger, ef),
        )
        .absolute()
        .inset_0();

        // Keyed per subsystem, so one reading never glides into another's, and per unit, so a
        // change of unit never glides across units.
        let hero_id = ElementId::NamedChild(
            Arc::new(ElementId::from(("perf-hero", kind.index()))),
            SharedString::new_static(r.hero_unit),
        );
        let hero = glided(hero_id, &r.hero, window, cx);
        let (whole, rest) = split_number(&hero);
        // Four characters or more stay inside the arc at the smaller size.
        let whole_px = if whole.chars().count() >= 4 { 44.0 } else { 56.0 };
        let mut numeral = h_flex().items_baseline().child(
            ef_text(EfText::Numeral, whole.to_string(), ef.ink, cx).text_size(px(whole_px)),
        );
        if !rest.is_empty() {
            numeral = numeral.child(ef_text(EfText::NumeralUnit, rest.to_string(), ef.ink, cx));
        }
        if !r.hero_unit.is_empty() {
            numeral = numeral
                .child(ef_text(EfText::Counter, r.hero_unit, ef.ink_secondary, cx).ml(px(3.)));
        }
        let caption = if lang == Lang::Zh { EfText::LabelCjk } else { EfText::Label };
        let reading = v_flex()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .child(ef_text(caption, r.dial, ef.ink_secondary, cx))
            .child(numeral);
        let reading = if danger {
            motion::flicker(reading, "perf-gauge-danger", 3, 0, cx)
        } else {
            reading.into_any_element()
        };

        // An end of the scale, centred `dx` beside and 84 under the dial's centre: in the gap the
        // sweep leaves open at the bottom, clear of the last ticks and of the arc's ends.
        let end = |text: SharedString, dx: f32| {
            h_flex()
                .absolute()
                .left(px(DIAL_WELL + dx - 24.0))
                .top(px(DIAL_WELL + 84.0 - 7.0))
                .w(px(48.))
                .h(px(14.))
                .items_center()
                .justify_center()
                .child(ef_text(EfText::Label, text, ef.ink_secondary, cx).whitespace_nowrap())
        };
        div()
            .relative()
            .size_full()
            .child(face)
            .child(reading)
            .child(end(SharedString::new_static("0"), -42.0))
            .child(end(r.gauge_max.clone(), 42.0))
    }

    /// Inspector content for `kind` under the key (Q2): the block beside the dial, then the
    /// scroll container with the scope and the breakdown.
    fn render_inspector_body(
        &self,
        kind: SubsystemKind,
        view: &Entity<Self>,
        lang: Lang,
        content_w: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let side = div()
            .flex_none()
            .h(px(HERO_H))
            .pl(px(SIDE_X))
            .pr(px(PANEL_PAD))
            .pt(px(14.))
            .child(self.render_side(kind, window, cx));
        let scope = self.render_scope(kind, view, lang, cx);
        let breakdown = self.render_subsystem_breakdown(kind, lang, content_w, window, cx);
        v_flex()
            .size_full()
            .child(side)
            .child(
                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .w_full()
                            .px(px(PANEL_PAD))
                            .pb(px(PANEL_PAD))
                            .gap(px(12.))
                            .child(scope)
                            .children(breakdown),
                    ),
            )
            .into_any_element()
    }

    /// Beside the dial (Q5): the hardware's model, its context chip and the three stats as rows.
    fn render_side(
        &self,
        kind: SubsystemKind,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let r = &self.texts[kind.index()].readout;
        let hue = ef.hue(kind.hue());
        let mut rows = v_flex().gap(px(ROW_GAP));
        for (i, s) in r.stats.iter().enumerate() {
            let show_unit = !s.unit.is_empty() && s.value != DASH;
            // Built in the view's render, outside the swap's id namespace: keyed per subsystem so
            // the leaving body never glides into the entering one, and per unit so a unit change
            // never glides across units.
            let id = ElementId::NamedChild(
                Arc::new(ElementId::from(("perf-stat", kind.index() * 3 + i))),
                s.unit.clone(),
            );
            let value = glided(id, &s.value, window, cx);
            let (bar, ink) = if s.danger { (ef.danger, ef.danger) } else { (hue, ef.ink) };
            let mut row = h_flex()
                .h(px(ROW_H))
                .px(px(10.))
                .gap(px(8.))
                .items_center()
                .bg(ef.surface_alt)
                .child(div().flex_none().w(px(2.)).h(px(12.)).bg(bar))
                .child(ef_text(EfText::LabelCjk, s.label, ef.ink_secondary, cx).min_w_0().truncate())
                .child(div().flex_1())
                .child(ef_text(EfText::Section, value, ink, cx).flex_none().whitespace_nowrap());
            if show_unit {
                row = row.child(
                    ef_text(EfText::StatUnit, s.unit.clone(), ef.ink_secondary, cx)
                        .flex_none()
                        .whitespace_nowrap(),
                );
            }
            rows = rows.child(if s.danger {
                motion::flicker(row, ElementId::from(("perf-stat-danger", i)), 3, 0, cx)
            } else {
                row.into_any_element()
            });
        }
        v_flex()
            .gap(px(8.))
            .child(ef_text(EfText::Body, r.model.clone(), ef.ink, cx).line_clamp(2))
            .child(
                h_flex()
                    .w_full()
                    .overflow_hidden()
                    .child(EfChip::new("perf-ctx", r.badge.clone(), ChipKind::Code)),
            )
            .child(rows)
    }

    /// The scope (Q6): its head with the record switch, then the oscilloscope with a ceramic tag
    /// on the newest peak of its first series.
    fn render_scope(
        &self,
        kind: SubsystemKind,
        view: &Entity<Self>,
        lang: Lang,
        cx: &App,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let r = &self.texts[kind.index()].readout;
        let label = if lang == Lang::Zh { EfText::LabelCjk } else { EfText::Label };
        let toggle_view = view.clone();
        let head = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .child(ef_text(
                label,
                tf(lang, "示波 · 最近 60 点", "SCOPE · LAST 60"),
                ef.ink_secondary,
                cx,
            ))
            .child(div().flex_1())
            .child(ef_text(
                EfText::LabelCjk,
                tf(lang, "后台记录", "REC"),
                ef.ink_secondary,
                cx,
            ))
            .child(
                EfToggle::new("perf-bg-record", self.bg_record).on_change(move |_, _, cx| {
                    toggle_view.update(cx, |this, cx| this.toggle_bg_record(cx));
                }),
            );
        let mut chart = EfChartFrame::new("perf-scope", r.series.clone())
            .y_labels([r.y_top.clone(), SharedString::new_static("0")])
            .height(SCOPE_H)
            .range(r.range.0, r.range.1);
        if let Some(tag) = peak_tag(r, lang, cx) {
            chart = chart.overlay(tag);
        }
        v_flex().w_full().gap(px(8.)).child(head).child(chart)
    }

    /// Caption, hardware line, hero, badge, gauge, stats and oscilloscope inputs for `kind`.
    fn readout(&self, kind: SubsystemKind, lang: Lang) -> Readout {
        match kind {
            SubsystemKind::Cpu => {
                let pct = self.metrics.cpu_overall.clamp(0.0, 100.0);
                let temp = self.sensors.cpu_temp.filter(|v| v.is_finite());
                let suffix = if self.topo.vcache_ccd.is_some() {
                    " · 3D V-CACHE"
                } else if self.topo.hybrid {
                    " · HYBRID"
                } else {
                    ""
                };
                let smt = if self.topo.smt { " · SMT" } else { "" };
                Readout {
                    caption: tf(lang, "处理器负载", "PROCESSOR LOAD"),
                    dial: tf(lang, "总负载", "TOTAL LOAD"),
                    model: self.overview.cpu_name.clone().into(),
                    hero: format!("{pct:.1}").into(),
                    hero_unit: "%",
                    badge: format!(
                        "{}C / {}T{smt}{suffix}",
                        self.overview.physical_cores, self.overview.logical_cpus
                    )
                    .into(),
                    gauge: pct / 100.0,
                    gauge_max: SharedString::new_static("100"),
                    stats: [
                        stat(
                            tf(lang, "核心频率", "CLOCK"),
                            self.sensors
                                .cpu_clock
                                .filter(|v| v.is_finite() && *v > 0.0)
                                .map(|m| format!("{m:.0}")),
                            "MHz",
                            false,
                        ),
                        stat(
                            tf(lang, "封装温度", "TEMP"),
                            temp.map(|c| format!("{c:.1}")),
                            "°C",
                            temp.is_some_and(|t| t >= 85.0),
                        ),
                        stat(
                            tf(lang, "封装功耗", "PKG PWR"),
                            self.sensors
                                .cpu_power
                                .filter(|v| v.is_finite())
                                .map(|w| format!("{w:.1}")),
                            "W",
                            false,
                        ),
                    ],
                    y_top: SharedString::new_static("100%"),
                    series: vec![EfSeries::new(
                        self.cpu_ring.data(),
                        kind.hue(),
                        tf(lang, "总体负载", "TOTAL"),
                    )],
                    range: (0.0, 100.0),
                    peak_unit: "%",
                }
            }
            SubsystemKind::Gpu => {
                let pct_opt = self.effective_gpu_pct();
                let info = &self.gpu_info;
                let model = if info.available && !info.name.is_empty() {
                    info.name.clone()
                } else {
                    self.sensors
                        .gpu_name
                        .clone()
                        .unwrap_or_else(|| tf(lang, "未检测到独立显卡", "NO DISCRETE GPU").into())
                };
                let temp = self.effective_gpu_temp();
                let badge = match vram_bytes_of(&self.sensors, Some(info)) {
                    (Some(u), Some(t)) if t > 0 => {
                        format!("VRAM {:.1} / {:.1} GB", bytes_to_gb(u), bytes_to_gb(t))
                    }
                    _ => "NVML / PDH".into(),
                };
                let limit = (info.available && info.power_limit_w > 1.0).then_some(info.power_limit_w);
                Readout {
                    caption: tf(lang, "图形核心负载", "GRAPHICS LOAD"),
                    dial: tf(lang, "核心负载", "CORE LOAD"),
                    model: model.into(),
                    hero: pct_opt
                        .map_or(SharedString::new_static(DASH), |v| format!("{v:.1}").into()),
                    hero_unit: if pct_opt.is_some() { "%" } else { "" },
                    badge: badge.into(),
                    gauge: pct_opt.unwrap_or(0.0) / 100.0,
                    gauge_max: SharedString::new_static("100"),
                    stats: [
                        stat(
                            tf(lang, "核心频率", "CORE CLK"),
                            (info.available && info.graphics_clock > 0)
                                .then(|| info.graphics_clock.to_string()),
                            "MHz",
                            false,
                        ),
                        stat(
                            tf(lang, "核心温度", "GPU TEMP"),
                            temp.map(|c| format!("{c:.1}")),
                            "°C",
                            temp.is_some_and(|t| t >= 85.0),
                        ),
                        stat(
                            tf(lang, "整板功耗", "BOARD PWR"),
                            self.effective_gpu_power(&self.sensors).map(|w| {
                                if limit.is_some() {
                                    format!("{w:.0}")
                                } else {
                                    format!("{w:.1}")
                                }
                            }),
                            limit.map_or_else(|| "W".to_string(), |l| format!("/{l:.0} W")),
                            false,
                        ),
                    ],
                    y_top: SharedString::new_static("100%"),
                    series: vec![
                        EfSeries::new(self.gpu_ring.data(), kind.hue(), tf(lang, "GPU 核心", "CORE")),
                        EfSeries::new(self.vram_ring.data(), EfHue::Vram, tf(lang, "显存", "VRAM")),
                    ],
                    range: (0.0, 100.0),
                    peak_unit: "%",
                }
            }
            SubsystemKind::Mem => {
                let pct = mem_pct_of(&self.metrics).clamp(0.0, 100.0);
                let used = bytes_to_gb(self.metrics.mem_used);
                let total = bytes_to_gb(self.metrics.mem_total);
                let avail = bytes_to_gb(self.metrics.mem_total.saturating_sub(self.metrics.mem_used));
                Readout {
                    caption: tf(lang, "系统内存占用", "MEMORY USAGE"),
                    dial: tf(lang, "已用内存", "IN USE"),
                    model: format!("{total:.1} GB PHYSICAL MEMORY").into(),
                    hero: format!("{used:.1}").into(),
                    hero_unit: "GB",
                    badge: format!("{pct:.1}% USED").into(),
                    gauge: pct / 100.0,
                    gauge_max: format!("{total:.0}").into(),
                    stats: [
                        stat(
                            tf(lang, "已用内存", "USED"),
                            Some(format!("{used:.2}")),
                            "GB",
                            pct >= 90.0,
                        ),
                        stat(
                            tf(lang, "可用内存", "AVAILABLE"),
                            Some(format!("{avail:.2}")),
                            "GB",
                            false,
                        ),
                        stat(
                            tf(lang, "总容量", "TOTAL"),
                            Some(format!("{total:.1}")),
                            "GB",
                            false,
                        ),
                    ],
                    y_top: SharedString::new_static("100%"),
                    series: vec![EfSeries::new(
                        self.mem_ring.data(),
                        kind.hue(),
                        tf(lang, "占用率", "USAGE"),
                    )],
                    range: (0.0, 100.0),
                    peak_unit: "%",
                }
            }
            SubsystemKind::Disk => {
                let pct_opt = self.sensors.disk_pct.filter(|v| v.is_finite());
                let pct = pct_opt.unwrap_or(0.0).clamp(0.0, 100.0);
                let (read_b, write_b) = (self.sensors.disk_read, self.sensors.disk_write);
                let read = self.disk_read_ring.data();
                let write = self.disk_write_ring.data();
                let peak_io = series_peak(&[&read, &write]);
                Readout {
                    caption: tf(lang, "磁盘活动时间", "DISK ACTIVE TIME"),
                    dial: tf(lang, "活动时间", "ACTIVE TIME"),
                    model: SharedString::new_static(tf(
                        lang,
                        "物理磁盘实时读写总线",
                        "PHYSICAL DISK BUS",
                    )),
                    hero: pct_opt
                        .map_or(SharedString::new_static(DASH), |v| format!("{v:.1}").into()),
                    hero_unit: if pct_opt.is_some() { "%" } else { "" },
                    badge: SharedString::new_static(tf(lang, "读写监测", "READ / WRITE")),
                    gauge: pct / 100.0,
                    gauge_max: SharedString::new_static("100"),
                    stats: [
                        rate_stat(tf(lang, "读取速率", "READ"), read_b),
                        rate_stat(tf(lang, "写入速率", "WRITE"), write_b),
                        stat(
                            tf(lang, "峰值吞吐", "PEAK IO"),
                            (read_b.is_some() || write_b.is_some())
                                .then(|| format!("{peak_io:.1}")),
                            "MB/s",
                            false,
                        ),
                    ],
                    y_top: format!("{peak_io:.0} MB/s").into(),
                    range: shared_range(&read, &write),
                    series: vec![
                        EfSeries::new(read, kind.hue(), tf(lang, "读取", "READ")),
                        EfSeries::new(write, EfHue::Vram, tf(lang, "写入", "WRITE")),
                    ],
                    peak_unit: " MB/s",
                }
            }
            SubsystemKind::Net => {
                let down = self.sensors.net_down;
                let up = self.sensors.net_up;
                let total = match (down, up) {
                    (Some(d), Some(u)) => Some(d.saturating_add(u)),
                    (Some(d), None) => Some(d),
                    (None, Some(u)) => Some(u),
                    (None, None) => None,
                };
                let total_mbs = total.unwrap_or(0) as f32 / (1024.0 * 1024.0);
                let down_ring = self.net_down_ring.data();
                let up_ring = self.net_up_ring.data();
                let peak_net = series_peak(&[&down_ring, &up_ring]);
                // The scale keeps a 1 MB/s floor; the PEAK stat shows the real peak.
                let scale_top = peak_net.max(1.0);
                let (hero, hero_unit) = match total {
                    Some(b) if b >= 1024 * 1024 => {
                        (format!("{:.1}", b as f64 / (1024.0 * 1024.0)), "MB/s")
                    }
                    Some(b) if b >= 1024 => (format!("{:.0}", b as f64 / 1024.0), "KB/s"),
                    Some(b) => (format!("{b}"), "B/s"),
                    None => (DASH.into(), ""),
                };
                Readout {
                    caption: tf(lang, "网络实时吞吐", "NETWORK THROUGHPUT"),
                    dial: tf(lang, "实时吞吐", "THROUGHPUT"),
                    model: SharedString::new_static(tf(lang, "双工网卡流量监测", "DUPLEX ADAPTER")),
                    hero: hero.into(),
                    hero_unit,
                    badge: SharedString::new_static(tf(lang, "上下行双轴", "DUPLEX IO")),
                    gauge: (total_mbs / scale_top).clamp(0.0, 1.0),
                    gauge_max: format!("{scale_top:.1}").into(),
                    stats: [
                        rate_stat(tf(lang, "下载速率", "DOWN"), down),
                        rate_stat(tf(lang, "上传速率", "UP"), up),
                        stat(
                            tf(lang, "窗口峰值", "PEAK"),
                            total.map(|_| format!("{peak_net:.1}")),
                            "MB/s",
                            false,
                        ),
                    ],
                    y_top: format!("{scale_top:.1} MB/s").into(),
                    range: shared_range(&down_ring, &up_ring),
                    series: vec![
                        EfSeries::new(down_ring, kind.hue(), tf(lang, "下载", "DOWN")),
                        EfSeries::new(up_ring, EfHue::Vram, tf(lang, "上传", "UP")),
                    ],
                    peak_unit: " MB/s",
                }
            }
            SubsystemKind::Power => {
                let cpu_temp = self.sensors.cpu_temp.filter(|v| v.is_finite());
                let gpu_temp = self.effective_gpu_temp();
                let cpu_w = self.sensors.cpu_power.filter(|v| v.is_finite());
                let gpu_w = self.effective_gpu_power(&self.sensors);
                let total_w = match (cpu_w, gpu_w) {
                    (Some(c), Some(g)) => Some(c + g),
                    (Some(c), None) => Some(c),
                    (None, Some(g)) => Some(g),
                    (None, None) => None,
                };
                let total_ring = self.power_ring.data();
                let gpu_ring = self.gpu_power_ring.data();
                let peak_w = series_peak(&[&total_ring]).max(150.0);
                let max_temp = cpu_temp
                    .into_iter()
                    .chain(gpu_temp)
                    .fold(None, |acc: Option<f32>, v| Some(acc.map_or(v, |a| a.max(v))));
                let therm = format!(
                    "{} / {}",
                    cpu_temp.map(|c| format!("{c:.0}°")).unwrap_or_else(|| DASH.into()),
                    gpu_temp.map(|g| format!("{g:.0}°")).unwrap_or_else(|| DASH.into()),
                );
                Readout {
                    caption: tf(lang, "整机实时功耗", "TOTAL SYSTEM POWER"),
                    dial: tf(lang, "整机功耗", "TOTAL POWER"),
                    model: SharedString::new_static(tf(
                        lang,
                        "CPU 封装 + GPU 整板功耗",
                        "CPU PACKAGE + GPU BOARD",
                    )),
                    hero: total_w
                        .map_or(SharedString::new_static(DASH), |w| format!("{w:.0}").into()),
                    hero_unit: if total_w.is_some() { "W" } else { "" },
                    badge: SharedString::new_static("CPU + GPU"),
                    gauge: (total_w.unwrap_or(0.0) / 550.0).clamp(0.0, 1.0),
                    gauge_max: SharedString::new_static("550"),
                    stats: [
                        stat(
                            tf(lang, "CPU 功耗", "CPU PWR"),
                            cpu_w.map(|w| format!("{w:.1}")),
                            "W",
                            false,
                        ),
                        stat(
                            tf(lang, "GPU 功耗", "GPU PWR"),
                            gpu_w.map(|w| format!("{w:.1}")),
                            "W",
                            false,
                        ),
                        stat(
                            tf(lang, "CPU / GPU 温度", "CPU / GPU"),
                            Some(therm),
                            "",
                            max_temp.is_some_and(|t| t >= 85.0),
                        ),
                    ],
                    y_top: format!("{peak_w:.0} W").into(),
                    range: shared_range(&total_ring, &gpu_ring),
                    series: vec![
                        EfSeries::new(total_ring, kind.hue(), tf(lang, "总功耗", "TOTAL")),
                        EfSeries::new(gpu_ring, EfHue::Vram, tf(lang, "GPU", "GPU")),
                    ],
                    peak_unit: " W",
                }
            }
        }
    }

    /// Breakdown text under the stats (R4).
    fn breakdown(&self, kind: SubsystemKind, lang: Lang) -> Breakdown {
        match kind {
            SubsystemKind::Cpu => {
                if self.topo.ccds.is_empty() {
                    return Breakdown::None;
                }
                let groups = self
                    .topo
                    .ccds
                    .iter()
                    .map(|ccd| {
                        let (sum, count) = ccd
                            .logical_cpus
                            .iter()
                            .filter_map(|&cpu_id| self.metrics.per_core.get(cpu_id as usize))
                            .fold((0.0_f32, 0_usize), |(sum, count), &v| (sum + v, count + 1));
                        let avg = if count > 0 { sum / count as f32 } else { 0.0 };
                        let l3_mb = ccd.l3_bytes / (1024 * 1024);
                        let (title, tag) = cluster_labels(&ccd.kind, ccd.ccd_id, l3_mb, avg);
                        let cells = ccd
                            .logical_cpus
                            .iter()
                            .map(|&cpu_id| {
                                let id = cpu_id as usize;
                                let cur = self
                                    .metrics
                                    .per_core
                                    .get(id)
                                    .copied()
                                    .unwrap_or(0.0)
                                    .clamp(0.0, 100.0);
                                GridCell {
                                    id: ElementId::from(("perf-core", id)),
                                    name: format!("C{cpu_id}").into(),
                                    value: format!("{cur:.0}%").into(),
                                    history: self
                                        .per_core_rings
                                        .get(id)
                                        .map(RingSeries::data)
                                        .unwrap_or_else(|| Arc::from(vec![cur, cur])),
                                    hot: cur >= HOT_AT,
                                }
                            })
                            .collect();
                        CoreGroup {
                            title: title.into(),
                            tag: tag.into(),
                            hue: if ccd.kind == "vcache" {
                                EfHue::VCache
                            } else {
                                EfHue::Cpu
                            },
                            cells,
                        }
                    })
                    .collect();
                Breakdown::Cores { groups }
            }
            SubsystemKind::Gpu => {
                let info = &self.gpu_info;
                let s_drv = if info.available && !info.driver_version.is_empty() {
                    format!("DRV {}", info.driver_version)
                } else {
                    "PDH".into()
                };
                let s_fan = if info.available {
                    format!("FAN {}%", info.fan_speed_pct)
                } else {
                    "FAN —".into()
                };
                let s_mclk = if info.available && info.mem_clock > 0 {
                    format!("MEM {} MHz", info.mem_clock)
                } else {
                    "MEM —".into()
                };
                let s_mem_ctrl = if info.available {
                    format!("{} {}%", tf(lang, "显存控制器", "MEM CTRL"), info.utilization_mem)
                } else {
                    format!("{} —", tf(lang, "显存控制器", "MEM CTRL"))
                };
                let s_plim = if info.available && info.power_limit_w > 1.0 {
                    format!("{} {:.0}W", tf(lang, "功耗墙", "LIMIT"), info.power_limit_w)
                } else {
                    format!("{} —", tf(lang, "功耗墙", "LIMIT"))
                };

                // Base 5 GPU engines + any extra active engine (>= 0.5 %)
                let mut engine_keys: Vec<String> =
                    GPU_ENGINE_KEYS.iter().map(|s| (*s).to_string()).collect();
                let mut extra: Vec<String> = self
                    .gpu_engines
                    .iter()
                    .filter(|(k, v)| !GPU_ENGINE_KEYS.contains(&k.as_str()) && **v >= 0.5)
                    .map(|(k, _)| k.clone())
                    .collect();
                extra.sort();
                engine_keys.extend(extra);

                let cells = engine_keys
                    .into_iter()
                    .map(|key| {
                        let val = self.gpu_engines.get(key.as_str()).copied();
                        let pct = val.unwrap_or(0.0).clamp(0.0, 100.0) as f32;
                        let name = match key.as_str() {
                            "Video Encode" => tf(lang, "视频编码", "ENC").into(),
                            "Video Decode" => tf(lang, "视频解码", "DEC").into(),
                            "Video Processing" => tf(lang, "视频处理", "VPROC").into(),
                            "Compute" => tf(lang, "计算", "CMP").into(),
                            "Copy" => tf(lang, "复制", "COPY").into(),
                            other => SharedString::from(other.to_string()),
                        };
                        let value: SharedString = match val {
                            Some(v) => format!("{v:.0}%").into(),
                            None if !self.gpu_engines.is_empty() => "0%".into(),
                            None => DASH.into(),
                        };
                        let history = self
                            .gpu_engine_rings
                            .get(key.as_str())
                            .map(RingSeries::data)
                            .unwrap_or_else(|| Arc::from(vec![pct, pct]));
                        // Keyed by engine so a cell keeps its sparkline when extras come and go.
                        GridCell {
                            id: ElementId::NamedChild(
                                Arc::new(ElementId::from("perf-engine")),
                                key.into(),
                            ),
                            name,
                            value,
                            history,
                            hot: false,
                        }
                    })
                    .collect();
                Breakdown::Engines {
                    cells,
                    rows: [
                        (s_mem_ctrl.into(), s_plim.into()),
                        (s_mclk.into(), format!("{s_fan} · {s_drv}").into()),
                    ],
                }
            }
            SubsystemKind::Mem => {
                let pct = mem_pct_of(&self.metrics).clamp(0.0, 100.0);
                Breakdown::Memory {
                    pressure: format!("{pct:.1}% ALLOCATED").into(),
                    fraction: pct / 100.0,
                }
            }
            SubsystemKind::Disk | SubsystemKind::Net | SubsystemKind::Power => {
                let (l_lbl, left, r_lbl, right) = match kind {
                    SubsystemKind::Disk => (
                        tf(lang, "读取占比", "READ"),
                        self.sensors.disk_read.map(|v| v as f32),
                        tf(lang, "写入占比", "WRITE"),
                        self.sensors.disk_write.map(|v| v as f32),
                    ),
                    SubsystemKind::Net => (
                        tf(lang, "下行占比", "DOWN"),
                        self.sensors.net_down.map(|v| v as f32),
                        tf(lang, "上行占比", "UP"),
                        self.sensors.net_up.map(|v| v as f32),
                    ),
                    _ => (
                        "CPU",
                        self.sensors.cpu_power.filter(|v| v.is_finite()),
                        "GPU",
                        self.effective_gpu_power(&self.sensors),
                    ),
                };
                match (left, right) {
                    (Some(left), Some(right)) => {
                        let tot = (left + right).max(1.0);
                        Breakdown::Share {
                            left: format!("{l_lbl} {:.0}%", left / tot * 100.0).into(),
                            right: format!("{r_lbl} {:.0}%", right / tot * 100.0).into(),
                            fraction: Some((left / tot).clamp(0.0, 1.0)),
                        }
                    }
                    _ => Breakdown::Share {
                        left: format!("{l_lbl} {DASH}").into(),
                        right: format!("{r_lbl} {DASH}").into(),
                        fraction: None,
                    },
                }
            }
        }
    }

    /// Breakdown under the stats (R4); `None` for a CPU without cluster topology.
    fn render_subsystem_breakdown(
        &self,
        kind: SubsystemKind,
        lang: Lang,
        content_w: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let ef = Ef::of(cx);
        let element = match &self.texts[kind.index()].breakdown {
            Breakdown::None => return None,
            Breakdown::Cores { groups } => {
                let c = Ceramic::of(ef);
                let cell_w = cell_width(content_w, CORE_COLUMNS, CORE_GAP);
                let mut column = v_flex().w_full().gap(px(8.));
                for group in groups {
                    let head = h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_none().w(px(3.)).h(px(16.)).bg(ef.hue(group.hue)))
                        .child(ef_text(EfText::Section, group.title.clone(), ef.ink, cx).flex_none())
                        .child(
                            ef_text(EfText::Label, group.tag.clone(), ef.ink_secondary, cx)
                                .flex_none()
                                .whitespace_nowrap(),
                        )
                        .child(div().flex_1().h(px(1.)).bg(ef.line_soft));
                    let mut grid = v_flex().gap(px(CORE_GAP));
                    for chunk in group.cells.chunks(CORE_COLUMNS) {
                        let mut row = h_flex().gap(px(CORE_GAP));
                        for cell in chunk {
                            row = row.child(core_cell(cell_w, cell, group.hue, c, window, cx));
                        }
                        grid = grid.child(row);
                    }
                    column = column.child(head).child(grid);
                }
                column.into_any_element()
            }
            Breakdown::Engines { cells, rows } => {
                let cx: &App = cx;
                let cell_w = cell_width(content_w, ENGINE_COLUMNS, GRID_GAP);
                let grid = cells.chunks(ENGINE_COLUMNS).map(|chunk| {
                    h_flex().gap(px(GRID_GAP)).children(chunk.iter().map(|cell| {
                        let name =
                            ef_text(EfText::LabelCjk, cell.name.clone(), ef.on_dark_secondary, cx);
                        grid_cell(cell_w, name, cell, EfHue::Gpu, cx)
                    }))
                });
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(v_flex().gap(px(GRID_GAP)).children(grid))
                    .child(
                        v_flex().w_full().children(
                            rows.iter()
                                .map(|(key, value)| EfKeyValue::new(key.clone(), value.clone())),
                        ),
                    )
                    .into_any_element()
            }
            Breakdown::Memory { pressure, fraction } => {
                let fill = motion::glide("perf-ram-glide", fraction * 100.0, window, cx) / 100.0;
                let row = div().w_full().child(EfKeyValue::new(
                    tf(lang, "物理内存压力", "MEMORY PRESSURE"),
                    pressure.clone(),
                ));
                let row = if *fraction >= RAM_DANGER {
                    motion::flicker(row, "perf-ram-danger", 3, 0, cx)
                } else {
                    row.into_any_element()
                };
                v_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(row)
                    .child(
                        EfProgress::new("perf-ram", fill, ProgressKind::Bar).danger_at(RAM_DANGER),
                    )
                    .into_any_element()
            }
            Breakdown::Share {
                left,
                right,
                fraction,
            } => {
                let fill = fraction.map_or(0.0, |f| {
                    motion::glide(("perf-share-glide", kind.index()), f * 100.0, window, cx) / 100.0
                });
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .child(ef_text(EfText::Caption, left.clone(), ef.ink_body, cx).flex_none())
                    .child(div().flex_1().min_w_0().child(EfProgress::new(
                        "perf-share",
                        fill.clamp(0.0, 1.0),
                        ProgressKind::Bar,
                    )))
                    .child(
                        ef_text(EfText::Caption, right.clone(), ef.ink_body, cx)
                            .flex_none()
                            .text_right(),
                    )
                    .into_any_element()
            }
        };
        Some(element)
    }
}

impl Render for NexusPerfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.refresh_texts(lang);

        let page = self.page_size(window.viewport_size());
        let column_w = inspector_w(f32::from(page.width));

        // A canvas that fills the page and paints nothing measures it.
        let view = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, _, cx| {
                let off = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() >= 0.5;
                if paintable(bounds)
                    && (off(bounds.size.width, page.width) || off(bounds.size.height, page.height))
                {
                    let measured = bounds.size;
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.measured_page = Some(measured);
                            cx.notify();
                        });
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0();

        div()
            .relative()
            .size_full()
            .child(measure)
            .child(self.render_bottom_bar(lang, window, cx))
            .child(self.render_focused_inspector(column_w, lang, window, cx))
    }
}

/// The inspector's plate over `bounds` (Q2): its backing, moved left and down, then the smoke
/// face the scene shows through, each with its outline. The bottom-left corner is cut.
fn paint_plate(window: &mut Window, bounds: Bounds<Pixels>, ef: &Ef) {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let s = [
        (x, y),
        (x + w, y),
        (x + w, y + h),
        (x + PLATE_CUT, y + h),
        (x, y + h - PLATE_CUT),
    ];
    let back = shape::round_poly(
        &s.map(|p| (p.0 + PLATE_BACK.0, p.1 + PLATE_BACK.1)),
        PLATE_R + 2.0,
    );
    let face = shape::round_poly(&s, PLATE_R);
    let paths = [
        (shape::poly_path(&back), ef.ink.opacity(0.06)),
        (shape::poly_stroke(&back, 1.0), ef.ring_line),
        (shape::poly_path(&face), ef.surface.opacity(0.886)),
        (shape::poly_stroke(&face, 1.0), ef.ink.opacity(0.392)),
    ];
    for (path, color) in paths {
        if let Some(path) = path {
            window.paint_path(path, color);
        }
    }
}

/// The key's four corners for an element at `(x, y)`, `kw` wide: top-left, top-right,
/// bottom-right, bottom-left. The left end is taller, it is nearer, and slanted.
fn key_quad(x: f32, y: f32, kw: f32) -> [(f32, f32); 4] {
    let yc = y + KEY_HL / 2.0;
    [
        (x + KEY_HL * KEY_SLOPE, yc - KEY_HL / 2.0),
        (x + kw, yc - KEY_HR / 2.0),
        (x + kw, yc + KEY_HR / 2.0),
        (x, yc + KEY_HL / 2.0),
    ]
}

/// The key's plate over its element's `bounds` (Q3): the backing, the yellow lip under it, the
/// face.
fn paint_key(window: &mut Window, bounds: Bounds<Pixels>, ef: &Ef, c: &Ceramic) {
    let q = key_quad(
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
    );
    shape::paint_ceramic_backing(window, &q, KEY_R, KEY_BACK, c);
    let lip = [
        (q[3].0 + KEY_R, q[3].1),
        q[2],
        (q[2].0, q[2].1 + KEY_LIP),
        (q[3].0 + KEY_R + KEY_LIP * KEY_SLOPE, q[3].1 + KEY_LIP),
    ];
    if let Some(path) = shape::poly_path(&lip) {
        window.paint_path(path, ef.yellow);
    }
    shape::paint_ceramic_face(window, &q, KEY_R, c);
}

/// Angle of the dial's scale at `share` (0..=1) of its sweep, degrees (0 = east, clockwise).
fn dial_angle(share: f32) -> f32 {
    DIAL_START + DIAL_SWEEP * share
}

/// The dial's face over `bounds` (Q4): the well, its 61 ticks, the track, the value's arc up to
/// `fraction`, the inner ring and the pointer.
fn paint_dial(window: &mut Window, bounds: Bounds<Pixels>, fraction: f32, danger: bool, ef: &Ef) {
    let o = bounds.center();
    let (ox, oy) = (f32::from(o.x), f32::from(o.y));
    window.paint_quad(
        fill(bounds, ef.well.opacity(0.94))
            .corner_radii(Corners::all(px(DIAL_WELL)))
            .border_widths(Edges::all(px(1.)))
            .border_color(ef.ring_line),
    );
    for i in 0..=60_u32 {
        let (sin, cos) = dial_angle(i as f32 / 60.0).to_radians().sin_cos();
        let (len, width, color) = if i.is_multiple_of(5) {
            (9.0, 1.4, ef.ink.opacity(0.588))
        } else {
            (4.0, 1.0, ef.ink.opacity(0.25))
        };
        let at = |r: f32| (ox + cos * r, oy + sin * r);
        let tick = shape::line_quad(at(DIAL_R - len), at(DIAL_R), width)
            .and_then(|quad| shape::poly_path(&quad));
        if let Some(tick) = tick {
            window.paint_path(tick, color);
        }
    }
    let track = shape::arc_path(o, DIAL_TRACK_R, DIAL_START, dial_angle(1.0), DIAL_TRACK_W);
    if let Some(track) = track {
        window.paint_path(track, ef.surface_muted);
    }
    if fraction > 0.0 {
        let end = dial_angle(fraction.min(1.0));
        if let Some(value) = shape::arc_path(o, DIAL_TRACK_R, DIAL_START, end, DIAL_TRACK_W) {
            window.paint_path(value, if danger { ef.danger } else { ef.yellow_bar });
        }
    }
    if let Some(ring) = shape::arc_path(o, DIAL_INNER_R, 0.0, 360.0, 1.0) {
        window.paint_path(ring, ef.line_soft);
    }
    let pointer = [
        (ox - 6.0, oy + DIAL_R + 6.0),
        (ox + 6.0, oy + DIAL_R + 6.0),
        (ox, oy + DIAL_R - 3.0),
    ];
    if let Some(pointer) = shape::poly_path(&pointer) {
        window.paint_path(pointer, ef.ink);
    }
}

/// Where the peak tag of `points` stands in a plot on `range`: the peak's value, its `x` (0 the
/// oldest sample, 1 the newest) and its `y` (0 the plot's bottom, 1 its top). `None` without a
/// peak above the range's floor and above 0.
fn peak_spot(points: &[f32], range: (f32, f32)) -> Option<(f32, f32, f32)> {
    let (index, value) = peak_of(points)?;
    if range.1 <= range.0 || value <= range.0.max(0.0) {
        return None;
    }
    let x = index as f32 / (points.len() - 1) as f32;
    let y = ((value - range.0) / (range.1 - range.0)).clamp(0.0, 1.0);
    Some((value, x, y))
}

/// The peak tag's text: no decimals for `%` and `W`, one otherwise.
fn peak_text(word: &str, value: f32, unit: &str) -> String {
    if matches!(unit, "%" | " W") {
        format!("{word} {value:.0}{unit}")
    } else {
        format!("{word} {value:.1}{unit}")
    }
}

/// The four corners of `bounds` grown by `side` at the left and the right, `top` at the top and
/// `bottom` at the bottom: top-left, top-right, bottom-right, bottom-left.
fn grown_corners(bounds: Bounds<Pixels>, side: f32, top: f32, bottom: f32) -> [(f32, f32); 4] {
    let (x0, y0) = (
        f32::from(bounds.origin.x) - side,
        f32::from(bounds.origin.y) - top,
    );
    let x1 = f32::from(bounds.origin.x) + f32::from(bounds.size.width) + side;
    let y1 = f32::from(bounds.origin.y) + f32::from(bounds.size.height) + bottom;
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

/// The scope's peak tag (Q6): a ceramic tag on the newest maximum of the first series, placed by
/// the corner that keeps it inside the plot. `None` without such a peak.
fn peak_tag(r: &Readout, lang: Lang, cx: &App) -> Option<Div> {
    // The plot's band is dark in both themes (MASTER.md: charts always sit on a dark band), so
    // the tag is the dark palette's plate in both: the white one.
    let c = Ceramic::of(Ef::dark());
    let (value, x, y) = peak_spot(&r.series.first()?.points, r.range)?;
    let plate = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let r = grown_corners(bounds, 0.0, 0.0, 0.0);
            shape::paint_ceramic_backing(window, &r, 3.0, (3.0, 3.0), &c);
            shape::paint_ceramic_face(window, &r, 3.0, &c);
        },
    )
    .absolute()
    .inset_0();
    let text = peak_text(tf(lang, "峰值", "PEAK"), value, r.peak_unit);
    let tag = h_flex()
        .absolute()
        .h(px(20.))
        .px(px(8.))
        .items_center()
        .child(plate)
        .child(ef_text(EfText::Chip, text, c.ink, cx).whitespace_nowrap());
    let tag = if x >= 0.5 { tag.right(px(10.)) } else { tag.left(px(10.)) };
    // A peak near the top gets its tag below it.
    let tag = if y <= 0.7 { tag.bottom(px(8.)) } else { tag.top(px(8.)) };
    Some(
        div()
            .absolute()
            .left(relative(x))
            .top(relative(1.0 - y))
            .size_0()
            .child(tag),
    )
}

/// Title and tag of a CPU cluster (Q7): the title names the cluster, the tag starts with its kind
/// where it has one, then its L3 cache when known and its average load.
fn cluster_labels(kind: &str, id: u32, l3_mb: u64, avg: f32) -> (String, String) {
    let title = match kind {
        "pcore" => format!("P-CORE {id}"),
        "ecore" => format!("E-CORE {id}"),
        _ => format!("CCD{id}"),
    };
    let load = if l3_mb > 0 {
        format!("L3 {l3_mb}MB · {avg:.0}%")
    } else {
        format!("{avg:.0}%")
    };
    let tag = match kind {
        "vcache" => format!("3D V-CACHE · {load}"),
        "freq" => format!("FREQ · {load}"),
        _ => load,
    };
    (title, tag)
}

/// A core's cell (Q7): its name and value over its sparkline, under a hairline. At or above
/// `HOT_AT` it lifts off as a ceramic chip and its inks turn to the chip's.
fn core_cell(
    width: f32,
    cell: &GridCell,
    hue: EfHue,
    c: Ceramic,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let ef = Ef::of(cx);
    let id = ElementId::NamedChild(Arc::new(cell.id.clone()), SharedString::new_static("hot"));
    let t = motion::toward(id, cell.hot, dur::SELECT, window, cx);
    let lifted = t > 0.5;
    let (name_ink, value_ink) = if lifted {
        (c.ink_secondary, c.ink)
    } else {
        (ef.ink_secondary, ef.ink)
    };
    let mut spark = EfSparkline::new(cell.id.clone(), cell.history.clone(), hue)
        .range(0.0, 100.0)
        .size(width, CELL_SPARK_H);
    if lifted {
        spark = spark.color(c.ink);
    }
    let mut root = div().relative().flex_none().w(px(width)).h(px(CORE_CELL_H));
    if t < 1.0 {
        root = root.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(1.))
                .bg(ef.line_soft)
                .opacity(1.0 - t),
        );
    }
    if t > 0.0 {
        let chip = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let r = grown_corners(bounds, 5.0, 6.0, 2.0);
                shape::paint_ceramic_backing(window, &r, 4.0, (5.0, 5.0), &c);
                shape::paint_ceramic_face(window, &r, 4.0, &c);
            },
        )
        .size_full();
        root = root.child(div().absolute().inset_0().opacity(t).child(chip));
    }
    root.child(
        v_flex()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-2.0 * t))
            .bottom(px(2.0 * t))
            .pt(px(6.))
            .gap(px(4.))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(4.))
                    .child(ef_text(EfText::Chip, cell.name.clone(), name_ink, cx).min_w_0().truncate())
                    .child(div().flex_1())
                    .child(ef_text(EfText::Counter, cell.value.clone(), value_ink, cx).flex_none()),
            )
            .child(spark),
    )
}

/// Breakdown grid cell on `band`: name and right-aligned value over a 0–100 sparkline.
fn grid_cell(width: f32, name: Div, cell: &GridCell, hue: EfHue, cx: &App) -> Div {
    let ef = Ef::of(cx);
    v_flex()
        .flex_none()
        .w(px(width))
        .p(px(CELL_PAD))
        .gap(px(4.))
        .bg(ef.band)
        .child(
            h_flex()
                .w_full()
                .gap(px(4.))
                .child(name.min_w_0().truncate())
                .child(div().flex_1())
                .child(ef_text(EfText::Counter, cell.value.clone(), ef.on_dark, cx).flex_none()),
        )
        .child(
            EfSparkline::new(cell.id.clone(), cell.history.clone(), hue)
                .range(0.0, 100.0)
                .size((width - CELL_PAD * 2.0).max(0.0), CELL_SPARK_H),
        )
}

// ============================================================================
// Page measuring
// ============================================================================

/// Whether `bounds` is large enough to lay the page out in.
fn paintable(bounds: Bounds<Pixels>) -> bool {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    w.is_finite() && h.is_finite() && w > 32.0 && h > 32.0
}

/// Size of the page's area before its first paint, from the viewport less the shell around it.
fn page_estimate(viewport: Size<Pixels>) -> Size<Pixels> {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    size(px((vw - 118.0).max(480.0)), px((vh - 152.0).max(260.0)))
}

/// How hard a unit works for its gauge share: clamped to 0..=1, a NaN counts as 0.
fn unit_load(gauge: f32) -> f32 {
    if gauge.is_nan() {
        0.0
    } else {
        gauge.clamp(0.0, 1.0)
    }
}

/// The performance section: the stage, then this page over it, each a cached view (P4).
pub(crate) fn stage(perf: &Entity<NexusPerfView>, cx: &App) -> AnyElement {
    let over = || StyleRefinement::default().absolute().inset_0();
    div()
        .size_full()
        .relative()
        .overflow_hidden()
        .child(AnyView::from(perf.read(cx).stage_view().clone()).cached(over()))
        .child(AnyView::from(perf.clone()).cached(over()))
        .into_any_element()
}

fn series_peak(series: &[&[f32]]) -> f32 {
    let mut peak = 0.0_f32;
    for s in series {
        for &v in *s {
            if v.is_finite() && v > peak {
                peak = v;
            }
        }
    }
    peak
}

// ============================================================================
// Pure Formatting & Telemetry Helpers
// ============================================================================

#[inline]
pub(crate) fn mem_pct_of(m: &Metrics) -> f32 {
    if m.mem_total > 0 {
        ((m.mem_used as f64 / m.mem_total as f64) * 100.0) as f32
    } else {
        0.0
    }
}

#[inline]
pub(crate) fn combined_power_w(s: &SensorSample) -> Option<f32> {
    match (
        s.cpu_power.filter(|v| v.is_finite()),
        s.gpu_power.filter(|v| v.is_finite()),
    ) {
        (Some(c), Some(g)) => Some(c + g),
        (Some(c), None) => Some(c),
        (None, Some(g)) => Some(g),
        (None, None) => None,
    }
}

fn vram_bytes_of(s: &SensorSample, gpu: Option<&GpuOcInfo>) -> (Option<u64>, Option<u64>) {
    if let Some(g) = gpu {
        if g.available && g.mem_total_bytes > 0 {
            return (Some(g.mem_used_bytes), Some(g.mem_total_bytes));
        }
    }
    (s.vram_used, s.vram_total)
}

fn vram_pct_of(s: &SensorSample, gpu: Option<&GpuOcInfo>) -> Option<f32> {
    let (u, t) = vram_bytes_of(s, gpu);
    match (u, t) {
        (Some(used), Some(total)) if total > 0 => Some((used as f64 / total as f64 * 100.0) as f32),
        _ => None,
    }
}

#[inline]
pub(crate) fn bytes_to_gb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// A byte rate as number text and unit on the GB/s, MB/s, KB/s, B/s ladder.
fn rate_parts(bytes_per_sec: u64) -> (String, &'static str) {
    let v = bytes_per_sec as f64;
    if v >= 1024.0 * 1024.0 * 1024.0 {
        (format!("{:.2}", v / (1024.0 * 1024.0 * 1024.0)), "GB/s")
    } else if v >= 1024.0 * 1024.0 {
        (format!("{:.1}", v / (1024.0 * 1024.0)), "MB/s")
    } else if v >= 1024.0 {
        (format!("{:.0}", v / 1024.0), "KB/s")
    } else {
        (bytes_per_sec.to_string(), "B/s")
    }
}

pub(crate) fn format_rate_bytes(bytes_per_sec: u64) -> String {
    let (value, unit) = rate_parts(bytes_per_sec);
    format!("{value} {unit}")
}

fn card_enabled(cards: &PerfCards, kind: SubsystemKind) -> bool {
    match kind {
        SubsystemKind::Cpu => cards.cpu,
        SubsystemKind::Gpu => cards.gpu,
        SubsystemKind::Mem => cards.mem,
        SubsystemKind::Disk => cards.disk,
        SubsystemKind::Net => cards.net,
        SubsystemKind::Power => cards.power,
    }
}

fn set_card_enabled(cards: &mut PerfCards, kind: SubsystemKind, enabled: bool) {
    match kind {
        SubsystemKind::Cpu => cards.cpu = enabled,
        SubsystemKind::Gpu => cards.gpu = enabled,
        SubsystemKind::Mem => cards.mem = enabled,
        SubsystemKind::Disk => cards.disk = enabled,
        SubsystemKind::Net => cards.net = enabled,
        SubsystemKind::Power => cards.power = enabled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsystem_hues_follow_the_page_table() {
        assert_eq!(SubsystemKind::Cpu.hue(), EfHue::Cpu);
        assert_eq!(SubsystemKind::Gpu.hue(), EfHue::Gpu);
        assert_eq!(SubsystemKind::Mem.hue(), EfHue::Vram);
        assert_eq!(SubsystemKind::Disk.hue(), EfHue::Disk);
        assert_eq!(SubsystemKind::Net.hue(), EfHue::Net);
        assert_eq!(SubsystemKind::Power.hue(), EfHue::Power);
    }

    #[test]
    fn inspector_column_is_forty_percent_of_the_page_clamped() {
        assert_eq!(inspector_w(1000.0), 400.0);
        assert_eq!(inspector_w(1100.0), 440.0);
        assert_eq!(inspector_w(100.0), 360.0);
        assert_eq!(inspector_w(2000.0), 480.0);
    }

    #[test]
    fn page_estimate_takes_the_shell_off_the_viewport() {
        assert_eq!(
            page_estimate(size(px(1280.0), px(800.0))),
            size(px(1162.0), px(648.0))
        );
        assert_eq!(
            page_estimate(size(px(300.0), px(200.0))),
            size(px(480.0), px(260.0))
        );
    }

    #[test]
    fn unit_load_is_the_gauge_share_clamped() {
        assert_eq!(unit_load(0.37), 0.37);
        assert_eq!(unit_load(-0.5), 0.0);
        assert_eq!(unit_load(1.7), 1.0);
        assert_eq!(unit_load(f32::NAN), 0.0);
    }

    #[test]
    fn unit_codes_are_the_tags_printed_on_the_units() {
        let codes = SubsystemKind::ALL.map(SubsystemKind::unit_code);
        assert_eq!(codes[0], "CPU-01 · COMPUTE");
        assert_eq!(codes[1], "GPU-02 · RENDER");
        assert_eq!(codes[2], "MEM-05 · MEMORY");
        assert_eq!(codes[3], "DISK-03 · STORAGE");
        assert_eq!(codes[4], "NET-06 · RELAY");
        assert_eq!(codes[5], "PWR-07 · POWER");
    }

    #[test]
    fn split_number_cuts_at_the_decimal_point() {
        assert_eq!(split_number("62.0"), ("62", ".0"));
        assert_eq!(split_number("256"), ("256", ""));
        assert_eq!(split_number(DASH), (DASH, ""));
        assert_eq!(split_number("1.25"), ("1", ".25"));
    }

    #[test]
    fn peak_of_takes_the_newest_maximum() {
        assert_eq!(peak_of(&[]), None);
        assert_eq!(peak_of(&[5.0]), None);
        assert_eq!(peak_of(&[3.0, 3.0, 3.0]), Some((2, 3.0)));
        assert_eq!(peak_of(&[1.0, 2.0, 4.0]), Some((2, 4.0)));
        assert_eq!(peak_of(&[1.0, 7.0, 2.0, 7.0, 3.0]), Some((3, 7.0)));
        assert_eq!(peak_of(&[f32::NAN, 2.0, f32::NAN]), Some((1, 2.0)));
        assert_eq!(peak_of(&[f32::NAN, f32::NAN]), None);
    }

    #[test]
    fn peak_spot_places_the_tag_in_the_plot() {
        assert_eq!(peak_spot(&[0.0, 50.0, 25.0], (0.0, 100.0)), Some((50.0, 0.5, 0.5)));
        assert_eq!(peak_spot(&[10.0, 20.0, 400.0], (0.0, 100.0)), Some((400.0, 1.0, 1.0)));
        // Nothing to mark on a series at rest, on one at its floor, or on an empty scale.
        assert_eq!(peak_spot(&[0.0, 0.0, 0.0], (-1.0, 1.0)), None);
        assert_eq!(peak_spot(&[4.0, 4.0], (4.0, 6.0)), None);
        assert_eq!(peak_spot(&[1.0, 2.0], (3.0, 3.0)), None);
        assert_eq!(peak_spot(&[7.0], (0.0, 100.0)), None);
    }

    #[test]
    fn peak_text_drops_the_decimals_of_percent_and_watts() {
        assert_eq!(peak_text("PEAK", 98.6, "%"), "PEAK 99%");
        assert_eq!(peak_text("峰值", 105.4, " W"), "峰值 105 W");
        assert_eq!(peak_text("PEAK", 74.62, " MB/s"), "PEAK 74.6 MB/s");
    }

    #[test]
    fn key_quad_is_taller_and_slanted_at_its_near_end() {
        let q = key_quad(100.0, 10.0, 400.0);
        assert_eq!(q[1], (500.0, 14.0));
        assert_eq!(q[2], (500.0, 52.0));
        assert_eq!(q[3], (100.0, 56.0));
        assert!((q[0].0 - (100.0 + 46.0 * 12.0 / 42.0)).abs() < 1e-4);
        assert_eq!(q[0].1, 10.0);
        assert_eq!(q[3].1 - q[0].1, KEY_HL);
        assert_eq!(q[2].1 - q[1].1, KEY_HR);
    }

    #[test]
    fn dial_scale_sweeps_three_quarters_from_the_south_west() {
        assert_eq!(dial_angle(0.0), 135.0);
        assert_eq!(dial_angle(0.5), 270.0);
        assert_eq!(dial_angle(1.0), 405.0);
    }

    #[test]
    fn grown_corners_grow_each_side_by_its_own_amount() {
        let cell = Bounds::new(point(px(10.0), px(20.0)), size(px(100.0), px(44.0)));
        assert_eq!(
            grown_corners(cell, 5.0, 6.0, 2.0),
            [(5.0, 14.0), (115.0, 14.0), (115.0, 66.0), (5.0, 66.0)]
        );
        assert_eq!(
            grown_corners(cell, 0.0, 0.0, 0.0),
            [(10.0, 20.0), (110.0, 20.0), (110.0, 64.0), (10.0, 64.0)]
        );
    }

    #[test]
    fn cluster_labels_put_the_kind_first_in_the_tag() {
        assert_eq!(
            cluster_labels("vcache", 0, 96, 24.4),
            ("CCD0".to_string(), "3D V-CACHE · L3 96MB · 24%".to_string())
        );
        assert_eq!(
            cluster_labels("freq", 1, 32, 100.0),
            ("CCD1".to_string(), "FREQ · L3 32MB · 100%".to_string())
        );
        assert_eq!(
            cluster_labels("pcore", 0, 30, 12.0),
            ("P-CORE 0".to_string(), "L3 30MB · 12%".to_string())
        );
        assert_eq!(
            cluster_labels("ecore", 1, 0, 7.0),
            ("E-CORE 1".to_string(), "7%".to_string())
        );
        assert_eq!(
            cluster_labels("", 2, 0, 50.0),
            ("CCD2".to_string(), "50%".to_string())
        );
    }

    #[test]
    fn cell_width_splits_the_row_minus_gaps() {
        assert_eq!(cell_width(440.0, 4, CORE_GAP), 102.0);
        assert_eq!(cell_width(416.0, 4, 4.0), 101.0);
        assert_eq!(cell_width(417.9, 4, 4.0), 101.0);
        assert_eq!(cell_width(416.0, 2, 4.0), 206.0);
        assert_eq!(cell_width(2.0, 4, 4.0), 0.0);
        assert_eq!(cell_width(10.0, 0, 4.0), 10.0);
    }

    #[test]
    fn glided_numbers_keep_the_source_decimals() {
        assert_eq!(decimals_of("47.1"), 1);
        assert_eq!(decimals_of("512"), 0);
        assert_eq!(with_decimals_of(12.345, "47.1"), "12.3");
        assert_eq!(with_decimals_of(7.6, "3"), "8");
        assert_eq!(with_decimals_of(0.0, "0.00"), "0.00");
    }

    #[test]
    fn rates_split_into_number_and_unit() {
        assert_eq!(rate_parts(512), ("512".to_string(), "B/s"));
        assert_eq!(rate_parts(2048), ("2".to_string(), "KB/s"));
        assert_eq!(rate_parts(3 * 1024 * 1024 / 2), ("1.5".to_string(), "MB/s"));
        assert_eq!(rate_parts(2 * 1024 * 1024 * 1024), ("2.00".to_string(), "GB/s"));
        assert_eq!(format_rate_bytes(2048), "2 KB/s");
    }

    #[test]
    fn shared_range_matches_the_old_auto_scale() {
        assert_eq!(padded_range(&[]), (0.0, 1.0));
        assert_eq!(padded_range(&[f32::NAN, f32::INFINITY]), (0.0, 1.0));
        assert_eq!(padded_range(&[5.0, 5.0]), (4.0, 6.0));
        assert_eq!(padded_range(&[20.0, 20.0]), (18.0, 22.0));
        assert_eq!(padded_range(&[1.0, f32::NAN, 3.0]), (1.0, 3.0));
        assert_eq!(shared_range(&[1.0, 3.0], &[0.5, 2.0]), (0.5, 3.0));
        assert_eq!(shared_range(&[], &[2.0, 4.0]), (0.0, 4.0));
    }
}
