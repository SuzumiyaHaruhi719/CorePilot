//! Control Nexus — Section 04: Live Game HUD, Grouped Game Sessions & Decimated Performance Reports.
//!
//! Architecture & Performance Discipline:
//! - Live Game HUD polls `fps::osd_fps_stats` + `fps::foreground_info_now` off-UI-thread ONLY
//!   when Section 04 is active (0% cost when on another section or closed to tray).
//! - Session sample JSON loading, min-max bucket decimation (`<= 640` buckets even for 72k samples),
//!   and 24-bin FPS distribution histogram all execute strictly off-UI-thread with 5-entry LRU cache.
//! - Native executable icons decoded off-UI-thread with bounded 64-entry cache.
//! - Drawn with the `corepilot_theme::ef` design system; the report workspace and the featured
//!   chart change through `motion::swap`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use corepilot_core::fps::{self, ForegroundInfo, FpsStats};
use corepilot_core::perf_recorder::PerfSampleOut;
use corepilot_core::store::{ListKind, PerfSessionMeta, RecordTarget, game_display_name};
use corepilot_theme::ef::motion::{self, SwapDir, WipeFrom, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, Ef, EfButton, EfConfirmBar, EfDivider, EfEmpty, EfHue, EfIconButton,
    EfNumeral, EfPanel, EfProgress, EfScrim, EfSegmented, EfSparkline, EfStat, EfTab, EfTableRow,
    EfTabs, EfTagPair, EfText, EfToggle, EfTone, IconButtonKind, ProgressKind, TabsKind, ef_text,
};
use corepilot_theme::{EndfieldIcon, Lang, decimate_min_max, endfield_icon, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ContentMask, Context, CursorStyle, Div, ElementId, Entity, Hsla,
    InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Path, PathBuilder, Pixels,
    Point, Render, RenderImage, SharedString, Size, Stateful, StatefulInteractiveElement, Styled,
    Task, WeakEntity, Window, canvas, div, fill, img, point, px, size,
};

use crate::app_model::CorePilotGlobal;
use crate::views::nexus_procs::rgba_to_render_image;

const SESSION_CARD_HEIGHT: f32 = 56.0;
const GAME_GROUP_CARD_HEIGHT: f32 = 56.0;
const MAX_LRU_SESSIONS: usize = 5;
const MAX_DECIMATED_BUCKETS: usize = 640;
const MAX_ICON_CACHE: usize = 64;
const CO2_KG_PER_KWH: f64 = 0.55;
const LIVE_SCOPE_CAP: usize = 120;
const CHART_SLOTS: usize = 13;
/// Fill alpha of the min-max spike envelope (an allowed `[G]` alpha).
const ENVELOPE_ALPHA: f32 = 0.102;
/// Fill alpha of the area under the primary series (G4).
const AREA_ALPHA: f32 = 0.196;
/// Workspace swap key of the standby panel (nothing selected).
const STANDBY_KEY: u64 = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RailMode {
    Sessions,
    ByGame,
}

impl RailMode {
    /// Segment index, also the rail list's swap key modulo 2.
    const fn index(self) -> usize {
        match self {
            Self::Sessions => 0,
            Self::ByGame => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FeaturedMetric {
    Fps,
    Frametime,
    CpuLoad,
    CpuTemp,
    CpuPower,
    CpuClock,
    GpuLoad,
    GpuTemp,
    GpuPower,
    GpuClock,
    VramLoad,
    MemLoad,
    Network,
}

impl FeaturedMetric {
    const ALL: [Self; 13] = [
        Self::Fps,
        Self::Frametime,
        Self::CpuLoad,
        Self::CpuTemp,
        Self::CpuPower,
        Self::CpuClock,
        Self::GpuLoad,
        Self::GpuTemp,
        Self::GpuPower,
        Self::GpuClock,
        Self::VramLoad,
        Self::MemLoad,
        Self::Network,
    ];

    const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Fps, _) => "FPS",
            (Self::Frametime, Lang::Zh) => "帧时间",
            (Self::Frametime, Lang::En) => "FT",
            (Self::CpuLoad, Lang::Zh) => "CPU%",
            (Self::CpuLoad, Lang::En) => "CPU%",
            (Self::CpuTemp, Lang::Zh) => "CPU°C",
            (Self::CpuTemp, Lang::En) => "CPU°C",
            (Self::CpuPower, Lang::Zh) => "CPU W",
            (Self::CpuPower, Lang::En) => "CPU W",
            (Self::CpuClock, Lang::Zh) => "CPU频",
            (Self::CpuClock, Lang::En) => "CPU MHz",
            (Self::GpuLoad, Lang::Zh) => "GPU%",
            (Self::GpuLoad, Lang::En) => "GPU%",
            (Self::GpuTemp, Lang::Zh) => "GPU°C",
            (Self::GpuTemp, Lang::En) => "GPU°C",
            (Self::GpuPower, Lang::Zh) => "GPU W",
            (Self::GpuPower, Lang::En) => "GPU W",
            (Self::GpuClock, Lang::Zh) => "GPU频",
            (Self::GpuClock, Lang::En) => "GPU MHz",
            (Self::VramLoad, Lang::Zh) => "显存",
            (Self::VramLoad, Lang::En) => "VRAM",
            (Self::MemLoad, Lang::Zh) => "内存",
            (Self::MemLoad, Lang::En) => "RAM",
            (Self::Network, Lang::Zh) => "网络",
            (Self::Network, Lang::En) => "NET",
        }
    }

    const fn unit(self) -> &'static str {
        match self {
            Self::Fps => "FPS",
            Self::Frametime => "ms",
            Self::CpuLoad | Self::GpuLoad | Self::VramLoad | Self::MemLoad => "%",
            Self::CpuTemp | Self::GpuTemp => "°C",
            Self::CpuPower | Self::GpuPower => "W",
            Self::CpuClock | Self::GpuClock => "MHz",
            Self::Network => "MB/s",
        }
    }

    /// Identity hue of the metric's primary series.
    const fn hue(self) -> EfHue {
        match self {
            Self::Fps | Self::Frametime | Self::GpuLoad | Self::GpuClock => EfHue::Gpu,
            Self::CpuLoad | Self::CpuClock => EfHue::Cpu,
            Self::CpuTemp | Self::GpuTemp => EfHue::Temp,
            Self::CpuPower | Self::GpuPower => EfHue::Power,
            Self::VramLoad | Self::MemLoad => EfHue::Vram,
            Self::Network => EfHue::Net,
        }
    }
}

/// Pre-decimated min/max/avg bucket slice for a single telemetry channel.
/// Built once on session load (`<= 640` buckets even for 72,000 raw samples!).
#[derive(Clone)]
struct DecimatedChannel {
    buckets: Arc<[(f32, f32, f32)]>,
    y_min: f32,
    y_max: f32,
    raw_min: Option<f32>,
    raw_max: Option<f32>,
    avg: Option<f32>,
    has_data: bool,
}

impl DecimatedChannel {
    fn from_opts(
        raw: &[PerfSampleOut],
        extract: impl Fn(&PerfSampleOut) -> Option<f64>,
        scale: f64,
        fixed_range: Option<(f32, f32)>,
    ) -> Self {
        let mut vals = Vec::with_capacity(raw.len());
        let mut sum = 0.0_f64;
        let mut count = 0usize;
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;

        for s in raw {
            if let Some(v) = extract(s).filter(|v| v.is_finite()) {
                let sv = (v * scale) as f32;
                vals.push(sv);
                if sv < lo {
                    lo = sv;
                }
                if sv > hi {
                    hi = sv;
                }
                sum += f64::from(sv);
                count += 1;
            } else {
                vals.push(f32::NAN);
            }
        }

        if count == 0 {
            return Self {
                buckets: Arc::from(Vec::new()),
                y_min: 0.0,
                y_max: 1.0,
                raw_min: None,
                raw_max: None,
                avg: None,
                has_data: false,
            };
        }

        let buckets = decimate_min_max(&vals, MAX_DECIMATED_BUCKETS);
        let (y_min, y_max) = if let Some((fmin, fmax)) = fixed_range {
            (fmin, fmax.max(hi))
        } else if (hi - lo).abs() < 1e-4 {
            let pad = (hi.abs() * 0.15).max(1.0);
            ((lo - pad).max(0.0), hi + pad)
        } else {
            let pad = (hi - lo) * 0.08;
            ((lo - pad).max(0.0), hi + pad)
        };

        Self {
            buckets: Arc::from(buckets),
            y_min,
            y_max,
            raw_min: Some(lo),
            raw_max: Some(hi),
            avg: Some((sum / count as f64) as f32),
            has_data: true,
        }
    }

    #[inline]
    fn value_at(&self, t_norm: f32) -> Option<f64> {
        if !self.has_data || self.buckets.is_empty() {
            return None;
        }
        let bi = ((t_norm.clamp(0.0, 1.0) * (self.buckets.len() - 1) as f32).round() as usize)
            .min(self.buckets.len() - 1);
        let v = self.buckets[bi].2;
        v.is_finite().then_some(f64::from(v))
    }
}

/// Cached pre-decimated channels + 24-bin FPS histogram (5-entry LRU).
///
/// Raw `Vec<PerfSampleOut>` (up to 72k samples / ~20 MB per session) is dropped immediately
/// after decimation so 5 cached sessions stay `< 2 MB` total instead of `~100 MB`!
#[derive(Clone)]
struct CachedSession {
    sample_count: usize,
    time_span_ms: f64,
    sample_interval_ms: Option<f64>,
    fps_hist_bins: [u32; 24],
    fps_hist_max: f32,
    fps_hist_peak: u32,
    fps: DecimatedChannel,
    frametime: DecimatedChannel,
    cpu_load: DecimatedChannel,
    cpu_temp: DecimatedChannel,
    cpu_power: DecimatedChannel,
    cpu_clock: DecimatedChannel,
    gpu_load: DecimatedChannel,
    gpu_temp: DecimatedChannel,
    gpu_power: DecimatedChannel,
    total_power: DecimatedChannel,
    gpu_clock: DecimatedChannel,
    gpu_mem_clock: DecimatedChannel,
    gpu_mem_ctrl: DecimatedChannel,
    gpu_fan: DecimatedChannel,
    vram_load: DecimatedChannel,
    mem_load: DecimatedChannel,
    disk_load: DecimatedChannel,
    disk_read: DecimatedChannel,
    disk_write: DecimatedChannel,
    net_down: DecimatedChannel,
    net_up: DecimatedChannel,
}

impl CachedSession {
    fn build(samples: Vec<PerfSampleOut>) -> Self {
        let sample_count = samples.len();
        let time_span_ms = samples
            .first()
            .zip(samples.last())
            .map(|(a, b)| (b.t - a.t).max(0.0))
            .unwrap_or(0.0);
        let sample_interval_ms = if sample_count >= 2 {
            let dt = time_span_ms / (sample_count - 1) as f64;
            (dt.is_finite() && dt > 1.0).then_some(dt)
        } else {
            None
        };

        // 24-bin FPS distribution histogram
        let mut fps_vals = Vec::with_capacity(samples.len());
        let mut max_fps = 0.0_f32;
        for s in &samples {
            if let Some(f) = s.fps.filter(|v| v.is_finite() && *v > 0.0) {
                let ff = f as f32;
                if ff > max_fps {
                    max_fps = ff;
                }
                fps_vals.push(ff);
            }
        }
        let mut fps_hist_bins = [0u32; 24];
        let mut fps_hist_peak = 0u32;
        if max_fps > 1.0 {
            let ceil_max = (max_fps / 10.0).ceil() * 10.0;
            for f in fps_vals {
                let idx = (((f / ceil_max) * 24.0).floor() as usize).min(23);
                fps_hist_bins[idx] = fps_hist_bins[idx].saturating_add(1);
                if fps_hist_bins[idx] > fps_hist_peak {
                    fps_hist_peak = fps_hist_bins[idx];
                }
            }
            max_fps = ceil_max;
        }

        let fps = DecimatedChannel::from_opts(&samples, |s| s.fps, 1.0, None);
        let frametime = DecimatedChannel::from_opts(&samples, |s| s.frametime_ms, 1.0, None);
        let cpu_load = DecimatedChannel::from_opts(&samples, |s| s.cpu_load, 1.0, Some((0.0, 100.0)));
        let cpu_temp = DecimatedChannel::from_opts(&samples, |s| s.cpu_temp, 1.0, None);
        let cpu_power = DecimatedChannel::from_opts(&samples, |s| s.cpu_power, 1.0, None);
        let cpu_clock = DecimatedChannel::from_opts(&samples, |s| s.cpu_clock, 1.0, None);
        let gpu_load = DecimatedChannel::from_opts(&samples, |s| s.gpu_load, 1.0, Some((0.0, 100.0)));
        let gpu_temp = DecimatedChannel::from_opts(&samples, |s| s.gpu_temp, 1.0, None);
        let gpu_power = DecimatedChannel::from_opts(&samples, |s| s.gpu_power, 1.0, None);
        let total_power = DecimatedChannel::from_opts(
            &samples,
            |s| match (s.cpu_power, s.gpu_power) {
                (Some(c), Some(g)) => Some(c + g),
                (Some(c), None) => Some(c),
                (None, Some(g)) => Some(g),
                (None, None) => None,
            },
            1.0,
            None,
        );
        let gpu_clock = DecimatedChannel::from_opts(&samples, |s| s.gpu_clock, 1.0, None);
        let gpu_mem_clock = DecimatedChannel::from_opts(&samples, |s| s.gpu_mem_clock, 1.0, None);
        let gpu_mem_ctrl = DecimatedChannel::from_opts(
            &samples,
            |s| s.gpu_mem_ctrl_load,
            1.0,
            Some((0.0, 100.0)),
        );
        let gpu_fan = DecimatedChannel::from_opts(&samples, |s| s.gpu_fan, 1.0, Some((0.0, 100.0)));
        let vram_load = DecimatedChannel::from_opts(&samples, |s| s.vram_load, 1.0, Some((0.0, 100.0)));
        let mem_load = DecimatedChannel::from_opts(&samples, |s| s.mem_load, 1.0, Some((0.0, 100.0)));
        let disk_load = DecimatedChannel::from_opts(&samples, |s| s.disk_load, 1.0, Some((0.0, 100.0)));
        let mbs = 1.0 / (1024.0 * 1024.0);
        let disk_read = DecimatedChannel::from_opts(&samples, |s| s.disk_read, mbs, None);
        let disk_write = DecimatedChannel::from_opts(&samples, |s| s.disk_write, mbs, None);
        let net_down = DecimatedChannel::from_opts(&samples, |s| s.net_down, mbs, None);
        let net_up = DecimatedChannel::from_opts(&samples, |s| s.net_up, mbs, None);
        Self {
            sample_count,
            time_span_ms,
            sample_interval_ms,
            fps_hist_bins,
            fps_hist_max: max_fps,
            fps_hist_peak,
            fps,
            frametime,
            cpu_load,
            cpu_temp,
            cpu_power,
            cpu_clock,
            gpu_load,
            gpu_temp,
            gpu_power,
            total_power,
            gpu_clock,
            gpu_mem_clock,
            gpu_mem_ctrl,
            gpu_fan,
            vram_load,
            mem_load,
            disk_load,
            disk_read,
            disk_write,
            net_down,
            net_up,
        }
    }
}

/// A listed session with its local-time labels formatted once per refresh
/// (the local-time conversion is an OS call, so render never does it).
#[derive(Clone)]
struct SessionRow {
    meta: PerfSessionMeta,
    exe_lower: String,
    started_short: SharedString,
    started_full: SharedString,
    ended_time: SharedString,
}

impl SessionRow {
    fn new(meta: PerfSessionMeta) -> Self {
        let started = local_time(meta.started_at);
        let ended = local_time(meta.ended_at);
        Self {
            exe_lower: meta.exe.trim().to_lowercase(),
            started_short: format_local(started.as_ref(), "%m-%d %H:%M"),
            started_full: format_local(started.as_ref(), "%Y-%m-%d %H:%M:%S"),
            ended_time: format_local(ended.as_ref(), "%H:%M:%S"),
            meta,
        }
    }
}

#[derive(Clone)]
struct GameGroupSummary {
    exe_lower: String,
    title: String,
    path: Option<String>,
    latest_id: String,
    session_ids: Rc<[String]>,
    total_duration_sec: u64,
    best_avg_fps: Option<f64>,
    last_started_at: f64,
    last_started: SharedString,
}

#[derive(Clone)]
enum ReportConfirm {
    ClearAll,
    DeleteOne { id: String, title: String },
    DeleteGame { title: String, ids: Rc<[String]> },
}

/// Layout bounds and cached paths of one chart slot.
#[derive(Default)]
struct ChartSlot {
    bounds: Cell<Bounds<Pixels>>,
    paths: RefCell<ChartPaths>,
}

/// Paths of one decimated chart built around (0, 0); rebuilt only when its data or size changes.
#[derive(Default)]
struct ChartPaths {
    key: Option<ChartKey>,
    secondary: SeriesPaths,
    primary: SeriesPaths,
}

type Buckets = Arc<[(f32, f32, f32)]>;

struct ChartKey {
    primary: Buckets,
    secondary: Option<Buckets>,
    size: (i32, i32),
}

impl ChartPaths {
    fn refresh(&mut self, ch1: &DecimatedChannel, ch2: Option<&DecimatedChannel>, w: f32, h: f32) {
        let size = (w.round() as i32, h.round() as i32);
        let current = self.key.as_ref().is_some_and(|key| {
            key.size == size
                && Arc::ptr_eq(&key.primary, &ch1.buckets)
                && match (&key.secondary, ch2) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, &b.buckets),
                    (None, None) => true,
                    _ => false,
                }
        });
        if current {
            return;
        }
        let (ymin1, ymax1, ymin2, ymax2) = y_ranges(ch1, ch2);
        self.secondary = ch2
            .filter(|c| c.has_data)
            .map(|c| SeriesPaths::build(&c.buckets, ymin2, ymax2, w, h, false))
            .unwrap_or_default();
        self.primary = if ch1.has_data {
            SeriesPaths::build(&ch1.buckets, ymin1, ymax1, w, h, true)
        } else {
            SeriesPaths::default()
        };
        self.key = Some(ChartKey {
            primary: ch1.buckets.clone(),
            secondary: ch2.map(|c| c.buckets.clone()),
            size,
        });
    }
}

/// Min-max envelope, optional area and average line of one series.
#[derive(Default)]
struct SeriesPaths {
    envelope: Option<Path<Pixels>>,
    area: Option<Path<Pixels>>,
    line: Option<Path<Pixels>>,
}

impl SeriesPaths {
    fn build(buckets: &[(f32, f32, f32)], y_min: f32, y_max: f32, w: f32, h: f32, area_fill: bool) -> Self {
        if buckets.len() < 2 {
            return Self::default();
        }
        let pad = 4.0_f32;
        let plot_h = (h - pad * 2.0).max(1.0);
        let span = (y_max - y_min).max(1e-5);
        let denom = (buckets.len() - 1) as f32;
        let to_x = |i: usize| i as f32 / denom * w;
        let to_y = |v: f32| -> f32 {
            let norm = ((v - y_min) / span).clamp(0.0, 1.0);
            pad + (1.0 - norm) * plot_h
        };

        // 1. Min-Max Spike Envelope (preserves 1% low dips across 72,000 samples!)
        let mut env = PathBuilder::fill();
        for (i, &(_lo, hi, _avg)) in buckets.iter().enumerate() {
            let pt = point(px(to_x(i)), px(to_y(hi)));
            if i == 0 {
                env.move_to(pt);
            } else {
                env.line_to(pt);
            }
        }
        for (i, &(lo, _hi, _avg)) in buckets.iter().enumerate().rev() {
            env.line_to(point(px(to_x(i)), px(to_y(lo))));
        }
        env.close();

        // 2. Flat area under the avg curve (primary series only)
        let area = area_fill.then(|| {
            let mut area = PathBuilder::fill();
            area.move_to(point(px(0.), px(h)));
            for (i, &(_lo, _hi, avg)) in buckets.iter().enumerate() {
                area.line_to(point(px(to_x(i)), px(to_y(avg))));
            }
            area.line_to(point(px(w), px(h)));
            area.close();
            area
        });

        // 3. Crisp Avg Line Stroke
        let mut line = PathBuilder::stroke(px(1.5));
        for (i, &(_lo, _hi, avg)) in buckets.iter().enumerate() {
            let pt = point(px(to_x(i)), px(to_y(avg)));
            if i == 0 {
                line.move_to(pt);
            } else {
                line.line_to(pt);
            }
        }

        Self {
            envelope: env.build().ok(),
            area: area.and_then(|area| area.build().ok()),
            line: line.build().ok(),
        }
    }

    fn paint(&self, window: &mut Window, origin: Point<Pixels>, color: Hsla) {
        if let Some(path) = &self.envelope {
            window.paint_path(placed(path, origin), color.opacity(ENVELOPE_ALPHA));
        }
        if let Some(path) = &self.area {
            window.paint_path(placed(path, origin), color.opacity(AREA_ALPHA));
        }
        if let Some(path) = &self.line {
            window.paint_path(placed(path, origin), color);
        }
    }
}

/// Runs its closure when dropped.
struct OnDrop<F: Fn()>(F);

impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

impl CachedSession {
    /// Primary and optional secondary channel plotted for `metric` in the featured chart.
    fn featured(&self, metric: FeaturedMetric) -> (&DecimatedChannel, Option<&DecimatedChannel>) {
        match metric {
            FeaturedMetric::Fps => (&self.fps, None),
            FeaturedMetric::Frametime => (&self.frametime, None),
            FeaturedMetric::CpuLoad => (&self.cpu_load, None),
            FeaturedMetric::CpuTemp => (&self.cpu_temp, None),
            FeaturedMetric::CpuPower => (&self.cpu_power, None),
            FeaturedMetric::CpuClock => (&self.cpu_clock, None),
            FeaturedMetric::GpuLoad => (&self.gpu_load, None),
            FeaturedMetric::GpuTemp => (&self.gpu_temp, None),
            FeaturedMetric::GpuPower => (&self.gpu_power, None),
            FeaturedMetric::GpuClock => (&self.gpu_clock, None),
            FeaturedMetric::VramLoad => (&self.vram_load, None),
            FeaturedMetric::MemLoad => (&self.mem_load, None),
            FeaturedMetric::Network => (&self.net_down, Some(&self.net_up)),
        }
    }
}

pub struct NexusReportsView {
    rail_mode: RailMode,
    /// Direction of the last rail list swap (segment order; `None` when rows were removed).
    rail_dir: SwapDir,
    /// Bumped when a refresh removes rows, so the rail list swaps as a whole (G3 remove).
    list_gen: u64,

    sessions: Vec<SessionRow>,
    /// `session_key(id)` → index into `sessions`.
    session_index: HashMap<u64, usize>,
    session_sizes: Rc<Vec<Size<Pixels>>>,
    rail_scroll: VirtualListScrollHandle,
    /// Session ids a refresh added at `fresh_at`; their rows enter for `dur::ENTER` (G3 insert).
    fresh: HashSet<String>,
    fresh_at: Instant,
    /// The selected session a refresh removed, kept so its workspace can play its leave.
    departed: Option<(SessionRow, Option<CachedSession>)>,

    game_groups: Vec<GameGroupSummary>,
    game_group_sizes: Rc<Vec<Size<Pixels>>>,
    group_scroll: VirtualListScrollHandle,

    record_targets: Vec<RecordTarget>,
    selected_id: Option<String>,
    featured_metric: FeaturedMetric,
    /// Direction of the last featured-metric swap (follows the tab order).
    metric_dir: SwapDir,

    // Live Game HUD state (polled off-UI-thread only while Section 04 is active!)
    live_stats: FpsStats,
    live_fg: Option<ForegroundInfo>,
    live_fps_scope: VecDeque<f32>,
    /// Sparkline points and range of `live_fps_scope`, rebuilt only when a sample is pushed.
    live_scope: Arc<[f32]>,
    live_scope_max: f32,
    live_hud_task: Option<Task<()>>,
    /// Cached lowercase OSD inject-allowlist (synced on init, toggle & `StoreSection::Osd`; zero lock in render).
    cached_inject_allow: HashSet<String>,

    /// 5-entry LRU cache of lazily loaded & pre-decimated session samples.
    lru_map: HashMap<String, CachedSession>,
    lru_order: VecDeque<String>,
    loading_id: Option<String>,
    load_task: Option<Task<()>>,
    /// Session whose samples finished loading while it was shown: its charts wipe in once.
    series_wipe: Option<String>,

    // Native exe icon cache (decoded off-UI-thread, bounded LRU + GPU SpriteAtlas eviction)
    icon_cache: HashMap<String, Option<Arc<RenderImage>>>,
    icon_order: VecDeque<String>,
    pending_drop_images: Vec<Arc<RenderImage>>,
    icon_queued: HashSet<String>,
    icon_task: Option<Task<()>>,
    /// A prefetch was asked for while `icon_task` ran; it runs again when that task ends.
    icon_rerun: bool,

    /// Synchronized hover bucket index (`0..MAX_DECIMATED_BUCKETS`) across featured + 12 mini charts.
    hovered_bucket: Option<usize>,
    /// Featured chart (0) + 12 synced mini charts (1..13).
    charts: [Rc<ChartSlot>; CHART_SLOTS],

    confirm: motion::Lingering<ReportConfirm>,
}

impl NexusReportsView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let cached_inject_allow: HashSet<String> = rt
            .osd_config()
            .inject_allow
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect();
        let live_fps_scope = VecDeque::with_capacity(LIVE_SCOPE_CAP);
        let (live_scope, live_scope_max) = scope_points(&live_fps_scope);

        let mut view = Self {
            rail_mode: RailMode::Sessions,
            rail_dir: SwapDir::Forward,
            list_gen: 0,
            sessions: Vec::new(),
            session_index: HashMap::new(),
            session_sizes: Rc::default(),
            rail_scroll: VirtualListScrollHandle::new(),
            fresh: HashSet::new(),
            fresh_at: cx.background_executor().now(),
            departed: None,
            game_groups: Vec::new(),
            game_group_sizes: Rc::default(),
            group_scroll: VirtualListScrollHandle::new(),
            record_targets: rt.record_targets().targets,
            selected_id: None,
            featured_metric: FeaturedMetric::Fps,
            metric_dir: SwapDir::Forward,
            live_stats: FpsStats::default(),
            live_fg: None,
            live_fps_scope,
            live_scope,
            live_scope_max,
            live_hud_task: None,
            cached_inject_allow,
            lru_map: HashMap::with_capacity(MAX_LRU_SESSIONS),
            lru_order: VecDeque::with_capacity(MAX_LRU_SESSIONS),
            loading_id: None,
            load_task: None,
            series_wipe: None,
            icon_cache: HashMap::with_capacity(32),
            icon_order: VecDeque::with_capacity(32),
            pending_drop_images: Vec::new(),
            icon_queued: HashSet::with_capacity(32),
            icon_task: None,
            icon_rerun: false,
            hovered_bucket: None,
            charts: std::array::from_fn(|_| Rc::default()),
            confirm: motion::Lingering::new(),
        };
        // The first list is at rest: nothing enters, nothing swaps.
        view.set_sessions(rt.perf_history().sessions, false, cx);
        view.selected_id = view.sessions.first().map(|s| s.meta.id.clone());
        if let Some(id) = view.selected_id.clone() {
            view.ensure_samples_loaded(id, cx);
        }
        view.prefetch_session_icons(cx);
        view
    }

    /// Installs a new session list with its rows, groups and lookup. When `animate`, rows that
    /// were not listed before enter, and removed rows swap the rail list.
    fn set_sessions(&mut self, sessions: Vec<PerfSessionMeta>, animate: bool, cx: &App) {
        let rows: Vec<SessionRow> = sessions.into_iter().map(SessionRow::new).collect();
        let index: HashMap<u64, usize> = rows
            .iter()
            .enumerate()
            .map(|(ix, r)| (session_key(&r.meta.id), ix))
            .collect();
        if animate {
            let before: HashSet<&str> = self.sessions.iter().map(|r| r.meta.id.as_str()).collect();
            if self
                .sessions
                .iter()
                .any(|r| !index.contains_key(&session_key(&r.meta.id)))
            {
                self.list_gen += 1;
                self.rail_dir = SwapDir::None;
            }
            self.fresh = rows
                .iter()
                .filter(|r| !before.contains(r.meta.id.as_str()))
                .map(|r| r.meta.id.clone())
                .collect();
            self.fresh_at = cx.background_executor().now();
        }
        let departed = self
            .selected_row()
            .filter(|row| !index.contains_key(&session_key(&row.meta.id)))
            .map(|row| (row.clone(), self.lru_map.get(&row.meta.id).cloned()));
        if departed.is_some() {
            self.departed = departed;
        }
        self.game_groups = build_game_groups(&rows);
        self.session_sizes = Rc::new(vec![size(px(0.), px(SESSION_CARD_HEIGHT)); rows.len()]);
        self.game_group_sizes = Rc::new(vec![
            size(px(0.), px(GAME_GROUP_CARD_HEIGHT));
            self.game_groups.len()
        ]);
        self.session_index = index;
        self.sessions = rows;
    }

    /// The selected session's row, if it is listed.
    fn selected_row(&self) -> Option<&SessionRow> {
        let id = self.selected_id.as_deref()?;
        self.session_index
            .get(&session_key(id))
            .and_then(|&ix| self.sessions.get(ix))
            .filter(|r| r.meta.id == id)
    }

    /// Whether the row listing `ids` was added by the last refresh and is still entering.
    fn entering(&self, ids: &[String], cx: &App) -> bool {
        !self.fresh.is_empty()
            && cx.background_executor().now().saturating_duration_since(self.fresh_at)
                < Duration::from_millis(dur::ENTER)
            && ids.iter().all(|id| self.fresh.contains(id))
    }

    /// Called at 500ms cadence by `ControlNexusView` ONLY while Section 04 is active.
    pub fn tick_live_hud(&mut self, cx: &mut Context<Self>) {
        if self.live_hud_task.is_some() {
            return;
        }
        self.live_hud_task = Some(cx.spawn(async move |this, cx| {
            let (stats, fg) = cx
                .background_executor()
                .spawn(async move {
                    let fg = fps::foreground_info_now();
                    // CorePilot's own presents are not a game: counting them would make every
                    // repaint feed the next tick's sample.
                    let stats = if fg.pid == std::process::id() {
                        FpsStats::default()
                    } else {
                        fps::stats_for_pid(fg.pid)
                    };
                    (stats, fg)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.live_hud_task = None;
                let sample_fps = stats
                    .fps
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .unwrap_or(0.0) as f32;
                let stats_same = fps_stats_eq(&this.live_stats, &stats);
                let fg_same = this
                    .live_fg
                    .as_ref()
                    .is_some_and(|prev| fg_info_eq(prev, &fg));
                let scope_all_zero = this.live_fps_scope.iter().all(|&v| v == 0.0);

                // Skip scope churn & view repaint completely when idle on desktop with unchanged state!
                if stats_same && fg_same && sample_fps == 0.0 && scope_all_zero {
                    return;
                }

                if this.live_fps_scope.len() >= LIVE_SCOPE_CAP {
                    this.live_fps_scope.pop_front();
                }
                this.live_fps_scope.push_back(sample_fps);
                (this.live_scope, this.live_scope_max) = scope_points(&this.live_fps_scope);
                this.live_stats = stats;
                this.live_fg = Some(fg);
                cx.notify();
            });
        }));
    }

    pub fn reload_osd_config(&mut self, cx: &mut Context<Self>) {
        let next: HashSet<String> = CorePilotGlobal::runtime(cx)
            .osd_config()
            .inject_allow
            .into_iter()
            .map(|s| s.to_lowercase())
            .collect();
        if self.cached_inject_allow != next {
            self.cached_inject_allow = next;
            cx.notify();
        }
    }

    fn toggle_inject_allow(&mut self, exe: &str, cx: &mut Context<Self>) {
        let norm = exe.trim().to_lowercase();
        if norm.is_empty() {
            return;
        }
        if !self.cached_inject_allow.remove(&norm) {
            self.cached_inject_allow.insert(norm.clone());
        }
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_osd(|cfg| {
            if let Some(pos) = cfg
                .inject_allow
                .iter()
                .position(|x| x.eq_ignore_ascii_case(&norm))
            {
                cfg.inject_allow.remove(pos);
            } else {
                cfg.inject_allow.push(norm);
            }
        });
        cx.notify();
    }

    pub fn refresh_from_store(&mut self, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        self.set_sessions(rt.perf_history().sessions, true, cx);
        self.record_targets = rt.record_targets().targets;

        // Keep selection valid if the current session was deleted.
        if self.selected_row().is_none() {
            self.selected_id = self.sessions.first().map(|s| s.meta.id.clone());
            self.hovered_bucket = None;
        }

        if let Some(id) = self.selected_id.clone() {
            self.ensure_samples_loaded(id, cx);
        }
        self.prefetch_session_icons(cx);
        cx.notify();
    }

    fn dismiss_confirm(&mut self, cx: &mut Context<Self>) {
        self.confirm.set(None);
        cx.notify();
    }

    fn prefetch_session_icons(&mut self, cx: &mut Context<Self>) {
        if self.icon_task.is_some() {
            self.icon_rerun = true;
            return;
        }
        let mut batch = Vec::new();
        for s in &self.sessions {
            if let Some(path) = s.meta.path.as_deref() {
                if !self.icon_cache.contains_key(path)
                    && self.icon_cache.len() + batch.len() < MAX_ICON_CACHE
                    && self.icon_queued.insert(path.to_string())
                {
                    batch.push(path.to_string());
                    if batch.len() >= 12 {
                        break;
                    }
                }
            }
        }
        if batch.is_empty() {
            return;
        }
        self.icon_task = Some(cx.spawn(async move |this, cx| {
            let decoded: Vec<(String, Option<Arc<RenderImage>>)> = cx
                .background_executor()
                .spawn(async move {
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
                    if let Some(Some(prev)) = this.icon_cache.insert(path.clone(), icon) {
                        this.pending_drop_images.push(prev);
                    } else {
                        this.icon_order.push_back(path);
                        while this.icon_order.len() > MAX_ICON_CACHE {
                            if let Some(old) = this.icon_order.pop_front() {
                                if let Some(Some(evicted)) = this.icon_cache.remove(&old) {
                                    this.pending_drop_images.push(evicted);
                                }
                            }
                        }
                    }
                }
                cx.notify();
                if std::mem::take(&mut this.icon_rerun) {
                    this.prefetch_session_icons(cx);
                }
            });
        }));
    }

    fn render_exe_icon(&self, path: Option<&str>, size_px: f32, ef: &Ef) -> AnyElement {
        if let Some(p) = path {
            if let Some(Some(render_img)) = self.icon_cache.get(p) {
                return img(render_img.clone())
                    .size(px(size_px))
                    .flex_none()
                    .into_any_element();
            }
        }
        endfield_icon(EndfieldIcon::Reports, size_px * 0.78, ef.ink_secondary).into_any_element()
    }

    pub fn select_report(&mut self, session_id: String, cx: &mut Context<Self>) {
        // Ensure our session list is up to date if called right after PerfSessionSaved.
        if !self.session_index.contains_key(&session_key(&session_id)) {
            let sessions = CorePilotGlobal::runtime(cx).perf_history().sessions;
            self.set_sessions(sessions, true, cx);
        }
        self.departed = None;
        self.series_wipe = None;
        self.selected_id = Some(session_id.clone());
        self.hovered_bucket = None;
        self.ensure_samples_loaded(session_id, cx);
        cx.notify();
    }

    fn ensure_samples_loaded(&mut self, id: String, cx: &mut Context<Self>) {
        if self.lru_map.contains_key(&id) {
            self.touch_lru(&id);
            self.loading_id = None;
            return;
        }
        if self.loading_id.as_deref() == Some(id.as_str()) {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        self.loading_id = Some(id.clone());
        let id_req = id.clone();

        self.load_task = Some(cx.spawn(async move |this, cx| {
            let rt_bg = rt.clone();
            let id_bg = id_req.clone();
            let handle = rt.spawn_bg(async move { rt_bg.load_perf_session_samples(id_bg).await });
            // Dropping a tokio JoinHandle detaches the load; abort it when this task is replaced.
            let abort = handle.abort_handle();
            let _abort_on_drop = OnDrop(move || abort.abort());
            let samples = handle.await.unwrap_or_default();

            // Decimate & compute 24-bin FPS histogram off UI thread so 72,000 samples never touch GPUI main thread!
            let cached = cx
                .background_executor()
                .spawn(async move { CachedSession::build(samples) })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.insert_lru(id_req.clone(), cached);
                if this.loading_id.as_deref() == Some(id_req.as_str()) {
                    this.loading_id = None;
                }
                if this.selected_id.as_deref() == Some(id_req.as_str()) {
                    this.series_wipe = Some(id_req);
                }
                cx.notify();
            });
        }));
    }

    fn touch_lru(&mut self, id: &str) {
        if let Some(pos) = self.lru_order.iter().position(|k| k == id) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(id.to_string());
    }

    fn insert_lru(&mut self, id: String, data: CachedSession) {
        if self.lru_map.contains_key(&id) {
            self.lru_map.insert(id.clone(), data);
            self.touch_lru(&id);
            return;
        }
        while self.lru_map.len() >= MAX_LRU_SESSIONS {
            if let Some(evict) = self.lru_order.pop_front() {
                self.lru_map.remove(&evict);
            } else {
                self.lru_map.clear();
                break;
            }
        }
        self.lru_order.push_back(id.clone());
        self.lru_map.insert(id, data);
    }

    fn toggle_record_target(&mut self, exe: &str, kind: ListKind, cx: &mut Context<Self>) {
        let norm = exe.trim().to_lowercase();
        if norm.is_empty() {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_record_targets(|st| {
            if let Some(pos) = st
                .targets
                .iter()
                .position(|t| t.name.eq_ignore_ascii_case(&norm))
            {
                if st.targets[pos].list == kind {
                    st.targets.remove(pos);
                } else {
                    st.targets[pos].list = kind;
                }
            } else {
                st.targets.push(RecordTarget {
                    name: norm,
                    list: kind,
                });
            }
        });
        self.record_targets = rt.record_targets().targets;
        cx.notify();
    }

    fn target_kind_for(&self, exe: &str) -> Option<ListKind> {
        self.record_targets
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(exe.trim()))
            .map(|t| t.list)
    }

    fn execute_confirm(&mut self, cx: &mut Context<Self>) {
        if !self.confirm.shown() {
            return;
        }
        let Some(action) = self.confirm.get().cloned() else {
            return;
        };
        self.confirm.set(None);
        let rt = CorePilotGlobal::runtime(cx);
        match &action {
            ReportConfirm::ClearAll => rt.clear_perf_history(),
            ReportConfirm::DeleteOne { id, .. } => rt.remove_perf_session(id),
            ReportConfirm::DeleteGame { ids, .. } => {
                for id in ids.iter() {
                    rt.remove_perf_session(id);
                }
            }
        }
        // The refresh snapshots a removed selection (samples included) for its leave, so the
        // cache entries go after it.
        self.refresh_from_store(cx);
        match action {
            ReportConfirm::ClearAll => {
                self.lru_map.clear();
                self.lru_order.clear();
            }
            ReportConfirm::DeleteOne { id, .. } => self.forget_samples(&id),
            ReportConfirm::DeleteGame { ids, .. } => {
                for id in ids.iter() {
                    self.forget_samples(id);
                }
            }
        }
    }

    fn forget_samples(&mut self, id: &str) {
        self.lru_map.remove(id);
        if let Some(pos) = self.lru_order.iter().position(|k| k == id) {
            self.lru_order.remove(pos);
        }
    }

    fn handle_chart_hover(&mut self, slot: usize, mouse_x: Pixels, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id.as_deref() else {
            return;
        };
        let Some(cached) = self.lru_map.get(id) else {
            return;
        };
        if cached.sample_count == 0 {
            return;
        }
        let b = self.charts[slot].bounds.get();
        let w: f32 = b.size.width.into();
        if !w.is_finite() || w <= 2.0 {
            return;
        }
        let ox: f32 = b.origin.x.into();
        let mx: f32 = mouse_x.into();
        let t = ((mx - ox) / w).clamp(0.0, 1.0);
        let max_b = (MAX_DECIMATED_BUCKETS - 1).min(cached.sample_count.saturating_sub(1));
        let idx = ((t * max_b as f32).round() as usize).min(max_b);
        if self.hovered_bucket != Some(idx) {
            self.hovered_bucket = Some(idx);
            cx.notify();
        }
    }

    /// Hover position (0..=1) of the synced crosshair, only for the selected session's charts.
    fn hover_norm(&self, data: &CachedSession, live: bool) -> Option<f32> {
        if !live {
            return None;
        }
        let denom = (MAX_DECIMATED_BUCKETS - 1)
            .min(data.sample_count.saturating_sub(1))
            .max(1);
        self.hovered_bucket
            .map(|i| (i.min(denom) as f32) / (denom as f32))
    }

    /// Bounds and path cache of chart `slot`; content that is leaving a swap gets a throwaway one.
    fn chart_slot(&self, slot: usize, live: bool) -> Rc<ChartSlot> {
        if live {
            self.charts[slot].clone()
        } else {
            Rc::default()
        }
    }

    fn render_rail(
        &self,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.sessions.len();
        let group_count = self.game_groups.len();
        let rail_ix = self.rail_mode.index();
        let seg_view = view.clone();

        let toolbar = h_flex()
            .gap(px(6.))
            .child(
                EfButton::new("rep-refresh-btn", tf(lang, "刷新", "Sync"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .icon(EndfieldIcon::Reset)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_from_store(cx);
                    })),
            )
            .child(
                EfButton::new("rep-clear-all", tf(lang, "清空", "Clear"), ButtonKind::Danger)
                    .size(ButtonSize::Small)
                    .icon(EndfieldIcon::Trash)
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm.set(Some(ReportConfirm::ClearAll));
                        cx.notify();
                    })),
            );
        let segmented = EfSegmented::new(
            "rep-rail-mode-seg",
            vec![
                SharedString::from(format!("{} ({count})", tf(lang, "全部记录", "Runs"))),
                SharedString::from(format!("{} ({group_count})", tf(lang, "按游戏汇总", "By Game"))),
            ],
            rail_ix,
        )
        .on_change(move |ix, _, cx| {
            let next = if ix == 0 {
                RailMode::Sessions
            } else {
                RailMode::ByGame
            };
            let _ = seg_view.update(cx, |this, cx| {
                if this.rail_mode != next {
                    this.rail_dir = swap_dir(this.rail_mode.index(), next.index());
                    this.rail_mode = next;
                    cx.notify();
                }
            });
        });

        let entity = cx.entity();
        let list = motion::swap(
            "rep-rail-list",
            rail_ix as u64 + 2 * self.list_gen,
            self.rail_dir,
            |key, _, _| Some(self.render_rail_list(key % 2 == 0, lang, &entity)),
            window,
            cx,
        );

        v_flex()
            .w(px(300.))
            .flex_none()
            .h_full()
            .child(
                EfPanel::new()
                    .title(tf(lang, "游戏简报", "SESSIONS"))
                    .code(format!("{count:02}"))
                    .fill()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .gap(px(8.))
                            .child(toolbar)
                            .child(segmented)
                            .child(div().relative().flex_1().min_h_0().w_full().child(list)),
                    ),
            )
            .into_any_element()
    }

    /// The runs list (`sessions`) or the game groups, each with its empty state.
    fn render_rail_list(&self, sessions: bool, lang: Lang, entity: &Entity<Self>) -> AnyElement {
        if sessions {
            if self.sessions.is_empty() {
                return EfEmpty::new("[ NO ACTIVE SESSIONS ]")
                    .desc(tf(
                        lang,
                        "启动任意游戏后后台 5Hz 录制器将自动捕获帧率与硬件曲线，游戏退出后立即生成简报。",
                        "The 5 Hz daemon auto-records detected games and saves a report on exit.",
                    ))
                    .into_any_element();
            }
            return div()
                .relative()
                .size_full()
                .child(
                    v_virtual_list(
                        entity.clone(),
                        "nexus-reports-rail-vlist",
                        self.session_sizes.clone(),
                        |view, visible_range, _window, cx| {
                            visible_range
                                .map(|ix| view.render_session_row(ix, cx))
                                .collect()
                        },
                    )
                    .track_scroll(&self.rail_scroll),
                )
                .child(Scrollbar::vertical(&self.rail_scroll))
                .into_any_element();
        }
        if self.game_groups.is_empty() {
            return EfEmpty::new(tf(lang, "暂无游戏分组记录", "No grouped game sessions")).into_any_element();
        }
        div()
            .relative()
            .size_full()
            .child(
                v_virtual_list(
                    entity.clone(),
                    "nexus-reports-group-vlist",
                    self.game_group_sizes.clone(),
                    |view, visible_range, _window, cx| {
                        visible_range
                            .map(|ix| view.render_group_row(ix, cx))
                            .collect()
                    },
                )
                .track_scroll(&self.group_scroll),
            )
            .child(Scrollbar::vertical(&self.group_scroll))
            .into_any_element()
    }

    fn render_session_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.sessions.get(ix) else {
            return div().h(px(SESSION_CARD_HEIGHT)).into_any_element();
        };
        let s = &entry.meta;
        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let active = self.selected_id.as_deref() == Some(s.id.as_str());
        let id = s.id.clone();
        let title = session_display_title(s);
        let delete = ReportConfirm::DeleteOne {
            id: s.id.clone(),
            title: title.clone(),
        };

        let line1 = h_flex()
            .w_full()
            .gap(px(8.))
            .child(self.render_exe_icon(s.path.as_deref(), 16.0, ef))
            .child(ef_text(EfText::Body, title, ef.ink, cx).flex_1().min_w_0().truncate())
            .child(ef_text(
                EfText::Counter,
                format!("AVG {}", fmt_opt_f64(s.summary.avg_fps, 0)),
                ef.ink,
                cx,
            ));
        let line2 = h_flex()
            .w_full()
            .gap(px(8.))
            .child(
                ef_text(
                    EfText::RowSub,
                    format!("{} · {}", entry.started_short, format_duration(s.duration_sec)),
                    ef.ink_secondary,
                    cx,
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .child(ef_text(
                EfText::Counter,
                format!("1% {}", fmt_opt_f64(s.summary.low1, 0)),
                ef.ink_secondary,
                cx,
            ));

        let entering = self.entering(std::slice::from_ref(&s.id), cx);
        let row = rail_row(
            EfTableRow::new(ElementId::Name(SharedString::from(format!("rep-card-{}", s.id))))
                .height(SESSION_CARD_HEIGHT)
                .selected(active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_report(id.clone(), cx);
                })),
            line1,
            line2,
            EfIconButton::new(
                ElementId::Name(SharedString::from(format!("rep-del-{}", s.id))),
                EndfieldIcon::Trash,
                IconButtonKind::Dark,
            )
            .tooltip(tf(lang, "删", "Del"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.confirm.set(Some(delete.clone()));
                cx.notify();
            })),
        );
        row_enter(row, entering, format!("rep-card-in-{}", s.id), cx)
    }

    fn render_group_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(g) = self.game_groups.get(ix) else {
            return div().h(px(GAME_GROUP_CARD_HEIGHT)).into_any_element();
        };
        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let active = self.selected_row().is_some_and(|r| r.exe_lower == g.exe_lower);
        let latest_id = g.latest_id.clone();
        let delete = ReportConfirm::DeleteGame {
            title: g.title.clone(),
            ids: g.session_ids.clone(),
        };
        let count = g.session_ids.len();

        let line1 = h_flex()
            .w_full()
            .gap(px(8.))
            .child(self.render_exe_icon(g.path.as_deref(), 16.0, ef))
            .child(ef_text(EfText::Body, g.title.clone(), ef.ink, cx).flex_1().min_w_0().truncate())
            .child(ef_text(
                EfText::Counter,
                format!("BEST {}", fmt_opt_f64(g.best_avg_fps, 0)),
                ef.ink,
                cx,
            ));
        let line2 = h_flex()
            .w_full()
            .gap(px(8.))
            .child(
                ef_text(
                    EfText::RowSub,
                    format!("{} · {}", format_duration(g.total_duration_sec), g.last_started),
                    ef.ink_secondary,
                    cx,
                )
                .flex_1()
                .min_w_0()
                .truncate(),
            )
            .child(ef_text(
                EfText::Counter,
                format!("{count} {}", tf(lang, "场", "runs")),
                ef.ink_secondary,
                cx,
            ));

        let entering = self.entering(&g.session_ids, cx);
        let row = rail_row(
            EfTableRow::new(ElementId::Name(SharedString::from(format!("rep-grp-{}", g.exe_lower))))
                .height(GAME_GROUP_CARD_HEIGHT)
                .selected(active)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_report(latest_id.clone(), cx);
                })),
            line1,
            line2,
            EfIconButton::new(
                ElementId::Name(SharedString::from(format!("rep-grp-del-{}", g.exe_lower))),
                EndfieldIcon::Trash,
                IconButtonKind::Dark,
            )
            .tooltip(tf(lang, "删除", "Del"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.confirm.set(Some(delete.clone()));
                cx.notify();
            })),
        );
        row_enter(row, entering, format!("rep-grp-in-{}", g.exe_lower), cx)
    }

    fn render_live_hud(
        &self,
        ef: &Ef,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let fg = self.live_fg.as_ref();
        let is_game = fg.is_some_and(|f| f.is_game);
        let fg_exe = fg.and_then(|f| f.exe.as_deref()).unwrap_or("—");
        let allowed = fg.and_then(|f| f.exe.as_deref()).is_some_and(|e| {
            self.cached_inject_allow.contains(&e.to_lowercase())
        });

        let status = if is_game {
            format!("{} · {fg_exe}", tf(lang, "实时游戏 HUD", "LIVE GAME HUD"))
        } else {
            format!("{} · {fg_exe}", tf(lang, "等待游戏启动", "Waiting for game"))
        };
        let stats = &self.live_stats;
        let fps_text = glided("reports-live-fps", stats.fps, 0, window, cx);
        let readouts = [
            ("1%", glided("reports-live-low1", stats.low1, 0, window, cx)),
            ("0.1%", glided("reports-live-low01", stats.low01, 0, window, cx)),
            ("FT", format!("{}ms", glided("reports-live-ft", stats.frametime_ms, 1, window, cx))),
        ];
        let exe_for_toggle = fg.and_then(|f| f.exe.clone());
        let disabled = exe_for_toggle.is_none();
        let toggle_view = view.clone();

        h_flex()
            .w_full()
            .flex_none()
            .h(px(56.))
            .px(px(14.))
            .gap(px(20.))
            .bg(ef.band)
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .bg(if is_game { ef.ok } else { ef.tick }),
            )
            .child(ef_text(EfText::Tab, status, ef.on_dark, cx).min_w_0().truncate())
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(4.))
                    .items_baseline()
                    .child(ef_text(EfText::NumeralUnit, fps_text, ef.on_dark, cx))
                    .child(ef_text(EfText::Label, "FPS", ef.on_dark_secondary, cx)),
            )
            .children(readouts.into_iter().map(|(key, value)| {
                v_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(ef_text(EfText::Label, key, ef.on_dark_secondary, cx))
                    .child(ef_text(EfText::Counter, value, ef.on_dark, cx))
            }))
            .child(
                EfSparkline::new("reports-live", self.live_scope.clone(), EfHue::Gpu)
                    .range(0.0, self.live_scope_max)
                    .size(180.0, 32.0),
            )
            .child(div().flex_1())
            .child(
                ef_text(
                    EfText::LabelCjk,
                    if allowed {
                        tf(lang, "已允许游戏内注入", "Inject Allowed")
                    } else {
                        tf(lang, "允许前台注入", "Allow Inject")
                    },
                    ef.on_dark_secondary,
                    cx,
                )
                .flex_none(),
            )
            .child(
                EfToggle::new("live-hud-inject-allow", allowed)
                    .disabled(disabled)
                    .on_change(move |_, _, cx| {
                        if let Some(exe) = exe_for_toggle.as_deref() {
                            let _ = toggle_view.update(cx, |this, cx| this.toggle_inject_allow(exe, cx));
                        }
                    }),
            )
            .into_any_element()
    }

    /// Report workspace for the session whose `session_key` is `key` (the swap's render); a
    /// removed selection still renders from its snapshot while it leaves.
    fn render_workspace(
        &self,
        key: u64,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let (row, cached) = match self.session_index.get(&key).and_then(|&ix| self.sessions.get(ix)) {
            Some(row) => (row, self.lru_map.get(&row.meta.id)),
            None => {
                let (row, cached) = self
                    .departed
                    .as_ref()
                    .filter(|(row, _)| session_key(&row.meta.id) == key)?;
                (row, cached.as_ref())
            }
        };
        let meta = &row.meta;
        let live = self.selected_id.as_deref() == Some(meta.id.as_str());
        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let is_loading = self.loading_id.as_deref() == Some(meta.id.as_str());
        let sum = &meta.summary;

        // Real energy & CO2 computation (zero fabricated values: `—` when power unavailable)
        let energy_wh = sum.energy_wh.or_else(|| {
            let pwr = match (sum.avg_cpu_power, sum.avg_gpu_power) {
                (Some(c), Some(g)) => Some(c + g),
                (Some(c), None) => Some(c),
                (None, Some(g)) => Some(g),
                (None, None) => None,
            }?;
            if meta.duration_sec > 0 && pwr.is_finite() && pwr > 0.0 {
                Some(pwr * (meta.duration_sec as f64) / 3600.0)
            } else {
                None
            }
        });
        let co2_kg = sum
            .co2_kg
            .or_else(|| energy_wh.map(|wh| (wh / 1000.0) * CO2_KG_PER_KWH));

        let (energy_val, energy_unit) = match energy_wh {
            Some(wh) if wh >= 1000.0 => (format!("{:.2}", wh / 1000.0), "kWh"),
            Some(wh) => (format!("{wh:.1}"), "Wh"),
            None => ("—".into(), "Wh"),
        };
        let (co2_val, co2_unit) = match co2_kg {
            Some(kg) if kg >= 1.0 => (format!("{kg:.2}"), "kg CO₂"),
            Some(kg) => (format!("{:.0}", kg * 1000.0), "g CO₂"),
            None => ("—".into(), "g CO₂"),
        };

        let hot = |t: Option<f64>| {
            if t.is_some_and(|t| t >= 85.0) {
                EfTone::Danger
            } else {
                EfTone::Neutral
            }
        };
        let n = EfTone::Neutral;
        let stat_cells: [(&'static str, String, &'static str, EfTone); 17] = [
            (tf(lang, "平均 FPS", "AVG FPS"), fmt_opt_f64(sum.avg_fps, 1), "FPS", n),
            (tf(lang, "最低 FPS", "MIN FPS"), fmt_opt_f64(sum.min_fps, 1), "FPS", n),
            (tf(lang, "最高 FPS", "MAX FPS"), fmt_opt_f64(sum.max_fps, 1), "FPS", n),
            ("1% LOW", fmt_opt_f64(sum.low1, 1), "FPS", n),
            ("0.1% LOW", fmt_opt_f64(sum.low01, 1), "FPS", n),
            (tf(lang, "平均帧时间", "AVG FT"), fmt_opt_f64(sum.avg_frametime_ms, 2), "ms", n),
            (tf(lang, "CPU 负载", "CPU LOAD"), fmt_opt_f64(sum.avg_cpu_load, 1), "%", n),
            (tf(lang, "CPU 均温", "CPU AVG °C"), fmt_opt_f64(sum.avg_cpu_temp, 1), "°C", n),
            (
                tf(lang, "CPU 峰值温", "CPU MAX °C"),
                fmt_opt_f64(sum.max_cpu_temp, 1),
                "°C",
                hot(sum.max_cpu_temp),
            ),
            (tf(lang, "CPU 功耗", "CPU PWR"), fmt_opt_f64(sum.avg_cpu_power, 1), "W", n),
            (tf(lang, "GPU 负载", "GPU LOAD"), fmt_opt_f64(sum.avg_gpu_load, 1), "%", n),
            (tf(lang, "GPU 均温", "GPU AVG °C"), fmt_opt_f64(sum.avg_gpu_temp, 1), "°C", n),
            (
                tf(lang, "GPU 峰值温", "GPU MAX °C"),
                fmt_opt_f64(sum.max_gpu_temp, 1),
                "°C",
                hot(sum.max_gpu_temp),
            ),
            (tf(lang, "GPU 功耗", "GPU PWR"), fmt_opt_f64(sum.avg_gpu_power, 1), "W", n),
            (tf(lang, "GPU 频率", "GPU CLK"), fmt_opt_f64(sum.avg_gpu_clock, 0), "MHz", n),
            (tf(lang, "显存占用", "VRAM LOAD"), fmt_opt_f64(sum.avg_vram_load, 1), "%", n),
            (tf(lang, "内存占用", "MEM LOAD"), fmt_opt_f64(sum.avg_mem_load, 1), "%", n),
        ];
        let stats = v_flex().w_full().gap(px(16.)).children(stat_cells.chunks(6).map(|row| {
            h_flex()
                .w_full()
                .gap(px(24.))
                .children(row.iter().map(|(label, val, unit, tone)| {
                    div().flex_1().min_w_0().child(
                        EfStat::new(*label, val.clone())
                            .when(val.as_str() != "—", |stat| stat.unit(*unit))
                            .tone(*tone),
                    )
                }))
        }));

        let energy = h_flex()
            .w_full()
            .gap(px(48.))
            .items_start()
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        EfNumeral::new(energy_val)
                            .unit(energy_unit)
                            .label(tf(lang, "本局估算耗电", "SESSION ENERGY")),
                    )
                    .child(ef_text(
                        EfText::Caption,
                        tf(
                            lang,
                            "基于实时封装与整板功耗积分计算",
                            "Integrated from CPU package + GPU board power",
                        ),
                        ef.ink_secondary,
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        EfNumeral::new(co2_val)
                            .unit(co2_unit)
                            .label(tf(lang, "预估碳排放", "ESTIMATED CO₂")),
                    )
                    .child(ef_text(
                        EfText::Caption,
                        tf(
                            lang,
                            "按电网平均排放因子 0.55 kg CO₂/kWh 折算",
                            "Grid emission factor: 0.55 kg CO₂ per kWh",
                        ),
                        ef.ink_secondary,
                        cx,
                    )),
            );

        let series = match cached {
            None => v_flex()
                .w_full()
                .when(is_loading, |col| {
                    col.child(EfProgress::new("reports-loading", 0.0, ProgressKind::Indeterminate))
                })
                .child(div().w_full().h(px(160.)).child(EfEmpty::new(if is_loading {
                    tf(
                        lang,
                        "正在后台加载并抽稀时间序列采样…",
                        "Loading & decimating session samples off UI thread…",
                    )
                } else {
                    tf(
                        lang,
                        "该记录未包含采样明细文件",
                        "No detailed sample series available for this session",
                    )
                })))
                .into_any_element(),
            Some(data) => {
                let hover_norm = self.hover_norm(data, live);
                let charts = v_flex()
                    .w_full()
                    .gap(px(12.))
                    .child(self.render_featured(meta, data, live, view, window, cx))
                    .when(data.fps_hist_peak > 0, |col| {
                        col.child(render_fps_histogram(data, ef, lang, cx))
                    })
                    .child(render_sync_readout_bar(data, hover_norm, ef, lang, cx))
                    .child(self.render_synced_grid(data, live, view, cx));
                // Samples that arrive while the session is shown draw in once (chart first draw).
                if live && self.series_wipe.as_deref() == Some(meta.id.as_str()) {
                    motion::wipe(charts, "reports-series-wipe", WipeFrom::Left, dur::CHART_WIPE, 0, cx)
                } else {
                    charts.into_any_element()
                }
            }
        };

        let body = v_flex()
            .w_full()
            .gap(px(12.))
            .pb(px(20.))
            .pr(px(10.))
            .child(self.render_report_header(row, cached, live, view, cx))
            .child(energy)
            .child(stats)
            .child(series);
        Some(div().size_full().overflow_y_scrollbar().child(body).into_any_element())
    }

    fn render_report_header(
        &self,
        row: &SessionRow,
        cached: Option<&CachedSession>,
        live: bool,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let meta = &row.meta;
        let title = session_display_title(meta);
        let interval_tag = cached
            .and_then(|c| c.sample_interval_ms)
            .map(|dt| {
                format!(
                    " · {} {:.0}ms ({} {})",
                    tf(lang, "采样间隔", "Interval"),
                    dt,
                    cached.map(|c| c.sample_count).unwrap_or(0),
                    tf(lang, "点", "pts")
                )
            })
            .unwrap_or_default();
        let time_range = format!(
            "{} → {} · {}{interval_tag}",
            row.started_full,
            row.ended_time,
            format_duration(meta.duration_sec)
        );
        let hw_line = format!(
            "CPU {}  |  GPU {}  |  {}",
            meta.cpu_name.as_deref().unwrap_or("—"),
            meta.gpu_name.as_deref().unwrap_or("—"),
            meta.refresh_hz
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|hz| format!("{hz:.0} Hz"))
                .unwrap_or_else(|| "—".into())
        );
        // Handlers only on the selected session's header: a leaving header is still hit-tested.
        let target_kind = self.target_kind_for(&meta.exe);
        let target_toggle = |list: ListKind, prefix: &str| {
            EfToggle::new(
                ElementId::Name(SharedString::from(format!("{prefix}-{}", meta.id))),
                target_kind == Some(list),
            )
            .when(live, |toggle| {
                let exe = meta.exe.clone();
                let view = view.clone();
                toggle.on_change(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.toggle_record_target(&exe, list, cx));
                })
            })
        };
        let delete = ReportConfirm::DeleteOne {
            id: meta.id.clone(),
            title: title.clone(),
        };
        let delete_view = view.clone();
        let delete_button =
            EfButton::new("rep-header-del", tf(lang, "删除简报", "Delete"), ButtonKind::Danger)
                .size(ButtonSize::Small)
                .icon(EndfieldIcon::Trash)
                .when(live, |button| {
                    button.on_click(move |_, _, cx| {
                        let _ = delete_view.update(cx, |this, cx| {
                            this.confirm.set(Some(delete.clone()));
                            cx.notify();
                        });
                    })
                });

        EfPanel::new()
            .title(title)
            .code(meta.exe.clone())
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.))
                    .child(self.render_exe_icon(meta.path.as_deref(), 28.0, ef))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(ef_text(EfText::Body, time_range, ef.ink, cx))
                            .child(ef_text(EfText::Caption, hw_line, ef.ink_body, cx))
                            .when_some(meta.path.clone(), |col, path| {
                                col.child(ef_text(EfText::Caption, path, ef.ink_secondary, cx).truncate())
                            }),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.))
                    .child(ef_text(EfText::LabelCjk, tf(lang, "白名单", "REC+"), ef.ink_secondary, cx))
                    .child(target_toggle(ListKind::White, "rep-w"))
                    .child(ef_text(EfText::LabelCjk, tf(lang, "忽略", "IGN"), ef.ink_secondary, cx))
                    .child(target_toggle(ListKind::Black, "rep-b"))
                    .child(div().flex_1())
                    .child(delete_button),
            )
            .into_any_element()
    }

    fn render_featured(
        &self,
        meta: &PerfSessionMeta,
        data: &CachedSession,
        live: bool,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let lang = lang_of(cx);
        let metric = self.featured_metric;
        let (primary, _) = data.featured(metric);
        let tabs_view = view.clone();
        let tabs = EfTabs::new(
            "reports-metric",
            TabsKind::Capsule,
            FeaturedMetric::ALL
                .iter()
                .map(|m| EfTab::new(m.label(lang)))
                .collect(),
            metric as usize,
        )
        .on_select(move |ix, _, cx| {
            let Some(&next) = FeaturedMetric::ALL.get(ix) else {
                return;
            };
            let _ = tabs_view.update(cx, |this, cx| {
                if this.featured_metric != next {
                    this.metric_dir = swap_dir(this.featured_metric as usize, ix);
                    this.featured_metric = next;
                    cx.notify();
                }
            });
        });
        let body = motion::swap(
            "reports-featured",
            metric as u64,
            self.metric_dir,
            |key, _, cx| {
                let shown = *FeaturedMetric::ALL.get(usize::try_from(key).ok()?)?;
                Some(self.render_featured_body(meta, data, shown, live && shown == metric, view, cx))
            },
            window,
            cx,
        );

        EfPanel::new()
            .title(format!(
                "{} · {}",
                tf(lang, "主交互示波图", "FEATURED TIMELINE"),
                metric.label(lang)
            ))
            .code(format!("{} PTS → {} BKT", data.sample_count, primary.buckets.len()))
            // ponytail: EfTabs has no wrap mode; 13 capsules scroll sideways when the panel is narrow.
            .child(div().w_full().pb(px(10.)).overflow_x_scrollbar().child(tabs))
            .child(div().w_full().h(px(236.)).child(body))
            .into_any_element()
    }

    fn render_featured_body(
        &self,
        meta: &PerfSessionMeta,
        data: &CachedSession,
        metric: FeaturedMetric,
        live: bool,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let (primary, secondary) = data.featured(metric);
        let unit = metric.unit();
        let fmt_f32 = |v: Option<f32>| -> String {
            match v.filter(|x| x.is_finite()) {
                Some(x) => format!("{x:.1} {unit}"),
                None => "—".into(),
            }
        };

        let chart_box = chart_hover(
            div()
                .id("rep-featured-chart-box")
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(ef.band)
                .cursor(CursorStyle::Crosshair),
            0,
            view.clone(),
        )
        .child(render_decimated_canvas(
            primary.clone(),
            secondary.cloned(),
            metric.hue(),
            self.hover_norm(data, live),
            self.chart_slot(0, live),
            ef,
        ))
        .when(primary.has_data, |box_el| {
            box_el
                .child(
                    ef_text(
                        EfText::Label,
                        format!("{:.1} {unit}", primary.y_max),
                        ef.on_dark_secondary,
                        cx,
                    )
                    .absolute()
                    .top(px(6.))
                    .left(px(8.)),
                )
                .child(
                    ef_text(
                        EfText::Label,
                        format!("{:.1} {unit}", primary.y_min),
                        ef.on_dark_secondary,
                        cx,
                    )
                    .absolute()
                    .bottom(px(6.))
                    .left(px(8.)),
                )
        });

        let side = v_flex()
            .w(px(140.))
            .flex_none()
            .gap(px(10.))
            .child(EfStat::new(tf(lang, "平均值", "AVG"), fmt_f32(primary.avg)))
            .child(EfStat::new(tf(lang, "最大值", "MAX"), fmt_f32(primary.raw_max)))
            .child(EfStat::new(tf(lang, "最小值", "MIN"), fmt_f32(primary.raw_min)))
            .when(metric == FeaturedMetric::Fps, |col| {
                col.child(EfDivider::new())
                    .child(EfStat::new(
                        "1% LOW",
                        format!("{} FPS", fmt_opt_f64(meta.summary.low1, 1)),
                    ))
                    .child(EfStat::new(
                        "0.1% LOW",
                        format!("{} FPS", fmt_opt_f64(meta.summary.low01, 1)),
                    ))
            });

        h_flex()
            .size_full()
            .gap(px(12.))
            .items_start()
            .child(chart_box)
            .child(side)
            .into_any_element()
    }

    fn render_synced_grid(
        &self,
        data: &CachedSession,
        live: bool,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        struct MiniChartSpec<'a> {
            slot: usize,
            title: &'static str,
            legend: &'static str,
            ch1: &'a DecimatedChannel,
            ch2: Option<&'a DecimatedChannel>,
            hue: EfHue,
        }

        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let hover_norm = self.hover_norm(data, live);
        let specs = [
            MiniChartSpec {
                slot: 1,
                title: "FPS",
                legend: "FPS",
                ch1: &data.fps,
                ch2: None,
                hue: EfHue::Gpu,
            },
            MiniChartSpec {
                slot: 2,
                title: tf(lang, "帧时间", "FRAMETIME"),
                legend: "ms",
                ch1: &data.frametime,
                ch2: None,
                hue: EfHue::Gpu,
            },
            MiniChartSpec {
                slot: 3,
                title: tf(lang, "CPU / GPU 负载", "CPU / GPU LOAD"),
                legend: "CPU% · GPU%",
                ch1: &data.cpu_load,
                ch2: Some(&data.gpu_load),
                hue: EfHue::Cpu,
            },
            MiniChartSpec {
                slot: 4,
                title: tf(lang, "CPU / GPU 温度", "CPU / GPU TEMP"),
                legend: "CPU°C · GPU°C",
                ch1: &data.cpu_temp,
                ch2: Some(&data.gpu_temp),
                hue: EfHue::Temp,
            },
            MiniChartSpec {
                slot: 5,
                title: tf(lang, "CPU / GPU 功耗", "CPU / GPU POWER"),
                legend: "CPU W · GPU W",
                ch1: &data.cpu_power,
                ch2: Some(&data.gpu_power),
                hue: EfHue::Power,
            },
            MiniChartSpec {
                slot: 6,
                title: tf(lang, "整机总功耗", "TOTAL POWER"),
                legend: "CPU+GPU W",
                ch1: &data.total_power,
                ch2: None,
                hue: EfHue::Power,
            },
            MiniChartSpec {
                slot: 7,
                title: tf(lang, "CPU / GPU 频率", "CPU / GPU CLOCK"),
                legend: "CPU MHz · GPU MHz",
                ch1: &data.cpu_clock,
                ch2: Some(&data.gpu_clock),
                hue: EfHue::Cpu,
            },
            MiniChartSpec {
                slot: 8,
                title: tf(lang, "GPU 显存频率", "GPU MEM CLOCK"),
                legend: "MHz",
                ch1: &data.gpu_mem_clock,
                ch2: None,
                hue: EfHue::Gpu,
            },
            MiniChartSpec {
                slot: 9,
                title: tf(lang, "显存控制器 / 风扇", "MEM CTRL / FAN"),
                legend: "CTRL% · FAN%",
                ch1: &data.gpu_mem_ctrl,
                ch2: Some(&data.gpu_fan),
                hue: EfHue::Gpu,
            },
            MiniChartSpec {
                slot: 10,
                title: tf(lang, "显存 / 内存占用", "VRAM / RAM"),
                legend: "VRAM% · RAM%",
                ch1: &data.vram_load,
                ch2: Some(&data.mem_load),
                hue: EfHue::Vram,
            },
            MiniChartSpec {
                slot: 11,
                title: tf(lang, "磁盘活动 / 读写", "DISK ACT / RW"),
                legend: "ACT% · R MB/s",
                ch1: &data.disk_load,
                ch2: Some(&data.disk_read),
                hue: EfHue::Disk,
            },
            MiniChartSpec {
                slot: 12,
                title: tf(lang, "网络下载 / 上传", "NET DOWN / UP"),
                legend: "↓ MB/s · ↑ MB/s",
                ch1: &data.net_down,
                ch2: Some(&data.net_up),
                hue: EfHue::Net,
            },
        ];

        v_flex()
            .w_full()
            .gap(px(10.))
            .children(specs.chunks(2).map(|pair| {
                h_flex().w_full().gap(px(10.)).children(pair.iter().map(|spec| {
                    let id = ElementId::Name(SharedString::from(format!("rep-mini-chart-{}", spec.slot)));
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .p(px(8.))
                        .bg(ef.band)
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(8.))
                                .child(
                                    ef_text(EfText::LabelCjk, spec.title, ef.on_dark, cx)
                                        .flex_1()
                                        .min_w_0()
                                        .truncate(),
                                )
                                .child(ef_text(EfText::Label, spec.legend, ef.on_dark_secondary, cx)),
                        )
                        .child(
                            chart_hover(
                                div()
                                    .id(id)
                                    .relative()
                                    .w_full()
                                    .h(px(100.))
                                    .cursor(CursorStyle::Crosshair),
                                spec.slot,
                                view.clone(),
                            )
                            .child(render_decimated_canvas(
                                spec.ch1.clone(),
                                spec.ch2.cloned(),
                                spec.hue,
                                hover_norm,
                                self.chart_slot(spec.slot, live),
                                ef,
                            )),
                        )
                }))
            }))
            .into_any_element()
    }
}

impl Render for NexusReportsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.pending_drop_images.is_empty() {
            for img_ref in self.pending_drop_images.drain(..) {
                let _ = window.drop_image(img_ref);
            }
        }
        let ef = Ef::of(cx);
        let lang = lang_of(cx);
        let view = cx.entity().downgrade();

        let rail = self.render_rail(lang, &view, window, cx);
        let live_hud = self.render_live_hud(ef, lang, &view, window, cx);
        let selected_key = self
            .selected_row()
            .map_or(STANDBY_KEY, |row| session_key(&row.meta.id));
        // One swap for standby and every session, so standby ↔ workspace also enters and leaves.
        let this = &*self;
        let workspace = motion::swap(
            "reports-workspace",
            selected_key,
            SwapDir::Up,
            |k, window, cx| {
                if k == STANDBY_KEY {
                    Some(
                        EfEmpty::new(tf(lang, "游戏性能简报工作台", "PERF REPORT DECK"))
                            .desc(tf(
                                lang,
                                "请从左侧选择一场游戏录制简报查看完整 17 项统计、帧率分布直方图与 12 路同步示波曲线。",
                                "Select a recorded game session on the left to inspect its telemetry report, FPS histogram, and 12 synced timelines.",
                            ))
                            .into_any_element(),
                    )
                } else {
                    this.render_workspace(k, &view, window, cx)
                }
            },
            window,
            cx,
        );
        let main = div().flex_1().min_h_0().w_full().child(workspace);
        let confirm_t = motion::leaving(
            "reports-confirm-bar-presence",
            self.confirm.shown(),
            dur::BAND_OUT,
            window,
            cx,
        );
        if confirm_t.is_none() && !self.confirm.shown() {
            self.confirm.clear();
        }
        let confirm = confirm_t
            .zip(self.confirm.get().cloned())
            .map(|(t, action)| {
                EfScrim::new("reports-confirm-scrim")
                    .free()
                    .presence(t)
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss_confirm(cx)))
                    .child(confirm_bar(action, t, lang, cx))
            });

        div()
            .relative()
            .size_full()
            .child(
                h_flex()
                    .size_full()
                    .gap(px(12.))
                    .child(rail)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap(px(10.))
                            .child(live_hud)
                            .child(main),
                    ),
            )
            .children(confirm)
    }
}

// ============================================================================
// Decimated Interactive Canvas + Histogram + Synced Readout Bar Helpers
// ============================================================================

fn lang_of(cx: &App) -> Lang {
    cx.try_global::<Lang>().copied().unwrap_or_default()
}

/// Stable swap key of a session id.
fn session_key(id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// Swap direction between tabs or segments: later ones arrive from the right.
const fn swap_dir(from: usize, to: usize) -> SwapDir {
    if to > from {
        SwapDir::Forward
    } else {
        SwapDir::Back
    }
}

/// Sparkline points of the live FPS history (a flat pair until two samples exist) and its top.
fn scope_points(scope: &VecDeque<f32>) -> (Arc<[f32]>, f32) {
    let points: Arc<[f32]> = if scope.len() >= 2 {
        scope.iter().copied().collect()
    } else {
        Arc::from([0.0, 0.0])
    };
    let max = points.iter().copied().fold(60.0_f32, f32::max) * 1.15;
    (points, max)
}

/// `value` at `decimals`, gliding under `id` between telemetry ticks; `—` when missing.
fn glided(id: &'static str, value: Option<f64>, decimals: usize, window: &mut Window, cx: &mut App) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(v) => format!("{:.decimals$}", motion::glide(id, v as f32, window, cx)),
        None => "—".into(),
    }
}

/// A rail row added by the last refresh enters from below (G3 insert).
fn row_enter(row: AnyElement, entering: bool, id: String, cx: &App) -> AnyElement {
    if entering {
        motion::enter(div().w_full().child(row), ElementId::Name(id.into()), (0.0, 8.0), 0, cx)
    } else {
        row
    }
}

/// Histogram bar height in px for `count` against the tallest bin `peak`.
fn hist_bar_height(count: u32, peak: f32) -> f32 {
    if count == 0 {
        2.0
    } else {
        ((count as f32 / peak).clamp(0.0, 1.0) * 92.0).max(4.0)
    }
}

/// Two-line rail row with a trailing delete button.
fn rail_row(row: EfTableRow, line1: Div, line2: Div, trash: EfIconButton) -> AnyElement {
    row.child(
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(v_flex().flex_1().min_w_0().gap(px(4.)).child(line1).child(line2))
            .child(trash),
    )
    .into_any_element()
}

/// Wires the synced crosshair: moving over chart `slot` scrubs, leaving it clears.
fn chart_hover(el: Stateful<Div>, slot: usize, view: WeakEntity<NexusReportsView>) -> Stateful<Div> {
    let leave = view.clone();
    el.on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
        let _ = view.update(cx, |this, cx| this.handle_chart_hover(slot, ev.position.x, cx));
    })
    .on_hover(move |hovered: &bool, _, cx| {
        if !*hovered {
            let _ = leave.update(cx, |this, cx| {
                if this.hovered_bucket.is_some() {
                    this.hovered_bucket = None;
                    cx.notify();
                }
            });
        }
    })
}

/// The confirm bar of `action` at amount `t` (the presence `render` computes).
fn confirm_bar(action: ReportConfirm, t: f32, lang: Lang, cx: &Context<NexusReportsView>) -> AnyElement {
    let (title, detail) = match action {
        ReportConfirm::ClearAll => (
            tf(lang, "确认清空全部游戏性能历史记录？", "Clear all game performance history?").to_string(),
            tf(lang, "将删除所有历史简报与本地 perf-sessions 采样文件，此操作不可撤销。", "Deletes all saved reports and sample files on disk. Cannot be undone."),
        ),
        ReportConfirm::DeleteOne { title, .. } => (
            format!("{} \"{title}\" ?", tf(lang, "确认删除录制简报", "Delete report")),
            tf(lang, "将移除该次游戏性能记录及对应的详细采样数据。", "Removes this session metadata and its stored sample file."),
        ),
        ReportConfirm::DeleteGame { title, ids } => (
            format!(
                "{} \"{title}\" ({} {}) ?",
                tf(lang, "确认删除该游戏的全部简报", "Delete all reports for"),
                ids.len(),
                tf(lang, "场记录", "sessions")
            ),
            tf(lang, "将永久移除该游戏的全部历史性能简报及采样文件。", "Permanently deletes every saved session and sample file for this game."),
        ),
    };
    EfConfirmBar::new("reports-confirm-bar", title)
        .presence(t)
        .desc(detail)
        .danger(true)
        .cancel_label(tf(lang, "取消", "Cancel"))
        .confirm_label(tf(lang, "确认删除", "Delete"))
        .on_cancel(cx.listener(|this, _, _, cx| this.dismiss_confirm(cx)))
        .on_confirm(cx.listener(|this, _, _, cx| {
            this.execute_confirm(cx);
        }))
        .into_any_element()
}

fn render_fps_histogram(data: &CachedSession, ef: &Ef, lang: Lang, cx: &App) -> AnyElement {
    let peak = data.fps_hist_peak.max(1) as f32;
    let max_fps = data.fps_hist_max;

    EfPanel::new()
        .title(tf(lang, "帧率分布直方图 (24 区间)", "FPS DISTRIBUTION (24 BINS)"))
        .code(format!("0 – {max_fps:.0} FPS"))
        .child(
            h_flex()
                .w_full()
                .h(px(96.))
                .px(px(4.))
                .pt(px(4.))
                .gap(px(2.))
                .items_end()
                .bg(ef.band)
                .children(
                    data.fps_hist_bins
                        .iter()
                        .map(|&cnt| div().flex_1().h(px(hist_bar_height(cnt, peak))).bg(ef.data)),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .child(ef_text(EfText::Label, "0 FPS", ef.ink_secondary, cx))
                .child(ef_text(
                    EfText::Label,
                    format!("{:.0} FPS", max_fps * 0.5),
                    ef.ink_secondary,
                    cx,
                ))
                .child(ef_text(EfText::Label, format!("{max_fps:.0} FPS"), ef.ink_secondary, cx)),
        )
        .into_any_element()
}

fn render_decimated_canvas(
    ch1: DecimatedChannel,
    ch2: Option<DecimatedChannel>,
    hue: EfHue,
    hover_norm: Option<f32>,
    slot: Rc<ChartSlot>,
    ef: &Ef,
) -> impl IntoElement + use<> {
    let floor = ef.band;
    let grid_col = ef.chart_grid;
    let avg_col = ef.on_dark_secondary;
    let c1 = ef.hue(hue);
    let c2 = ef.hue(EfHue::Vram);
    let cross_col = ef.yellow_line;
    let dot_col = ef.yellow;

    canvas(
        move |bounds, _, _| {
            slot.bounds.set(bounds);
            slot
        },
        move |bounds, slot, window, _| {
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            if !w.is_finite() || !h.is_finite() || w <= 4.0 || h <= 4.0 {
                return;
            }
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                // Phase 1: ALL background/grid/reference quads strictly BEFORE paths (0 interleaved MSAA!)
                window.paint_quad(fill(bounds, floor));

                // Horizontal calibration grid lines
                for frac in [0.25_f32, 0.50, 0.75] {
                    let y = oy + (h * frac).round();
                    window.paint_quad(fill(
                        Bounds::new(point(px(ox), px(y)), size(px(w), px(1.))),
                        grid_col,
                    ));
                }

                let (ymin1, ymax1, _, _) = y_ranges(&ch1, ch2.as_ref());

                // Dashed average reference line as pure GPU-instanced quads (0 Lyon tessellation, 0 MSAA)
                if ch1.has_data {
                    if let Some(avg) = ch1.avg {
                        let pad = 4.0_f32;
                        let plot_h = (h - pad * 2.0).max(1.0);
                        let norm = ((avg - ymin1) / (ymax1 - ymin1).max(1e-5)).clamp(0.0, 1.0);
                        let y = (oy + pad + (1.0 - norm) * plot_h).round();
                        let mut x = ox;
                        let x_end = ox + w;
                        while x < x_end {
                            let seg = (x_end - x).min(4.0);
                            window.paint_quad(fill(
                                Bounds::new(point(px(x), px(y)), size(px(seg), px(1.0))),
                                avg_col,
                            ));
                            x += 7.0;
                        }
                    }
                }

                // Phase 2: ALL data polyline/area `paint_path` calls strictly CONSECUTIVE -> 1 SINGLE MSAA batch!
                // The paths are built once per data and size, then only placed at the origin.
                let mut paths = slot.paths.borrow_mut();
                paths.refresh(&ch1, ch2.as_ref(), w, h);
                paths.secondary.paint(window, bounds.origin, c2);
                paths.primary.paint(window, bounds.origin, c1);

                // Phase 3: ALL overlay quads strictly AFTER paths
                // Synchronized vertical hover crosshair + square anchor dot
                if let Some(t) = hover_norm {
                    let x = ox + t.clamp(0.0, 1.0) * w;
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(oy)), size(px(1.), px(h))),
                        cross_col,
                    ));
                    if ch1.has_data && !ch1.buckets.is_empty() {
                        let bi = ((t * (ch1.buckets.len() - 1) as f32).round() as usize)
                            .min(ch1.buckets.len() - 1);
                        let v = ch1.buckets[bi].2;
                        let pad = 4.0_f32;
                        let plot_h = (h - pad * 2.0).max(1.0);
                        let norm = ((v - ymin1) / (ymax1 - ymin1).max(1e-5)).clamp(0.0, 1.0);
                        let y = oy + pad + (1.0 - norm) * plot_h;
                        let dot = Bounds::new(point(px(x - 2.5), px(y - 2.5)), size(px(5.), px(5.)));
                        window.paint_quad(fill(dot, dot_col));
                    }
                }
            });
        },
    )
    .size_full()
}

/// Y ranges (primary min/max, secondary min/max); two series with data share one scale.
fn y_ranges(ch1: &DecimatedChannel, ch2: Option<&DecimatedChannel>) -> (f32, f32, f32, f32) {
    match ch2 {
        Some(s2) if ch1.has_data && s2.has_data => {
            let lo = ch1.y_min.min(s2.y_min);
            let hi = ch1.y_max.max(s2.y_max);
            (lo, hi, lo, hi)
        }
        Some(s2) => (ch1.y_min, ch1.y_max, s2.y_min, s2.y_max),
        None => (ch1.y_min, ch1.y_max, 0.0, 1.0),
    }
}

/// `path` (built around (0, 0)) moved to `origin`.
fn placed(path: &Path<Pixels>, origin: Point<Pixels>) -> Path<Pixels> {
    let mut out = path.clone();
    for vertex in &mut out.vertices {
        vertex.xy_position += origin;
    }
    out.bounds.origin += origin;
    out
}

fn render_sync_readout_bar(
    data: &CachedSession,
    hover_norm: Option<f32>,
    ef: &Ef,
    lang: Lang,
    cx: &App,
) -> AnyElement {
    let total_samples = data.sample_count;
    let items: Vec<(&'static str, String)> = if let Some(t_norm) = hover_norm {
        let t_sec = (f64::from(t_norm.clamp(0.0, 1.0)) * data.time_span_ms) / 1000.0;
        let mm = (t_sec / 60.0).floor() as u64;
        let ss = t_sec - (mm as f64 * 60.0);
        vec![
            ("T+", format!("{mm:02}:{ss:04.1}")),
            ("FPS", fmt_opt_f64(data.fps.value_at(t_norm), 1)),
            (
                "FT",
                format!("{}ms", fmt_opt_f64(data.frametime.value_at(t_norm), 1)),
            ),
            (
                "CPU",
                format!(
                    "{}% {}°C {}W {}M",
                    fmt_opt_f64(data.cpu_load.value_at(t_norm), 0),
                    fmt_opt_f64(data.cpu_temp.value_at(t_norm), 0),
                    fmt_opt_f64(data.cpu_power.value_at(t_norm), 0),
                    fmt_opt_f64(data.cpu_clock.value_at(t_norm), 0)
                ),
            ),
            (
                "GPU",
                format!(
                    "{}% {}°C {}W {}M",
                    fmt_opt_f64(data.gpu_load.value_at(t_norm), 0),
                    fmt_opt_f64(data.gpu_temp.value_at(t_norm), 0),
                    fmt_opt_f64(data.gpu_power.value_at(t_norm), 0),
                    fmt_opt_f64(data.gpu_clock.value_at(t_norm), 0)
                ),
            ),
            (
                "TOT",
                format!("{}W", fmt_opt_f64(data.total_power.value_at(t_norm), 0)),
            ),
            (
                "MCLK/FAN",
                format!(
                    "{}M · {}% · F{}%",
                    fmt_opt_f64(data.gpu_mem_clock.value_at(t_norm), 0),
                    fmt_opt_f64(data.gpu_mem_ctrl.value_at(t_norm), 0),
                    fmt_opt_f64(data.gpu_fan.value_at(t_norm), 0)
                ),
            ),
            (
                "VRAM/RAM",
                format!(
                    "{}% / {}%",
                    fmt_opt_f64(data.vram_load.value_at(t_norm), 0),
                    fmt_opt_f64(data.mem_load.value_at(t_norm), 0)
                ),
            ),
            (
                "DISK",
                format!(
                    "{}% R{}M W{}M",
                    fmt_opt_f64(data.disk_load.value_at(t_norm), 0),
                    fmt_opt_f64(data.disk_read.value_at(t_norm), 0),
                    fmt_opt_f64(data.disk_write.value_at(t_norm), 0),
                ),
            ),
            (
                "NET",
                format!(
                    "↓{}M ↑{}M",
                    fmt_opt_f64(data.net_down.value_at(t_norm), 1),
                    fmt_opt_f64(data.net_up.value_at(t_norm), 1),
                ),
            ),
        ]
    } else {
        Vec::new()
    };

    h_flex()
        .w_full()
        .flex_wrap()
        .min_h(px(34.))
        .px(px(12.))
        .py(px(6.))
        .gap(px(8.))
        .bg(ef.band)
        .when(items.is_empty(), |row| {
            row.child(ef_text(
                EfText::Caption,
                format!(
                    "{} ({total_samples} {})",
                    tf(
                        lang,
                        "悬停任意图表以同步锁定任意时刻的完整硬件遥测读数",
                        "Hover any chart to scrub synchronized hardware telemetry across all timelines",
                    ),
                    tf(lang, "采样点", "samples")
                ),
                ef.on_dark_secondary,
                cx,
            ))
        })
        .children(items.into_iter().map(|(k, v)| EfTagPair::new(k, v)))
        .into_any_element()
}

fn session_display_title(meta: &PerfSessionMeta) -> String {
    let trimmed = meta.name.trim();
    if !trimmed.is_empty() {
        trimmed.to_string()
    } else {
        game_display_name(&meta.exe)
    }
}

fn build_game_groups(rows: &[SessionRow]) -> Vec<GameGroupSummary> {
    let mut map: HashMap<&str, usize> = HashMap::new();
    let mut out: Vec<(GameGroupSummary, Vec<String>)> = Vec::new();
    for row in rows {
        let s = &row.meta;
        if let Some(&idx) = map.get(row.exe_lower.as_str()) {
            let (g, ids) = &mut out[idx];
            ids.push(s.id.clone());
            g.total_duration_sec = g.total_duration_sec.saturating_add(s.duration_sec);
            if let Some(avg) = s.summary.avg_fps.filter(|v| v.is_finite()) {
                g.best_avg_fps = Some(g.best_avg_fps.map_or(avg, |cur| cur.max(avg)));
            }
            if s.started_at > g.last_started_at {
                g.last_started_at = s.started_at;
                g.last_started = row.started_short.clone();
                g.latest_id = s.id.clone();
            }
            if g.path.is_none() && s.path.is_some() {
                g.path = s.path.clone();
            }
        } else {
            map.insert(&row.exe_lower, out.len());
            out.push((
                GameGroupSummary {
                    exe_lower: row.exe_lower.clone(),
                    title: session_display_title(s),
                    path: s.path.clone(),
                    latest_id: s.id.clone(),
                    session_ids: Rc::from([]),
                    total_duration_sec: s.duration_sec,
                    best_avg_fps: s.summary.avg_fps.filter(|v| v.is_finite()),
                    last_started_at: s.started_at,
                    last_started: row.started_short.clone(),
                },
                vec![s.id.clone()],
            ));
        }
    }
    out.sort_by(|(a, _), (b, _)| b.last_started_at.total_cmp(&a.last_started_at));
    out.into_iter()
        .map(|(group, ids)| GameGroupSummary {
            session_ids: ids.into(),
            ..group
        })
        .collect()
}

fn fmt_opt_f64(val: Option<f64>, decimals: usize) -> String {
    match val.filter(|v| v.is_finite()) {
        Some(v) => format!("{v:.decimals$}"),
        None => "—".into(),
    }
}

fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// `ms` since the epoch in local time (an OS call on Windows: refresh time only, never render).
fn local_time(ms: f64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(ms as i64).map(|dt| dt.with_timezone(&Local))
}

fn format_local(time: Option<&DateTime<Local>>, fmt: &str) -> SharedString {
    time.map_or_else(|| "—".into(), |t| t.format(fmt).to_string().into())
}

#[inline]
fn opt_f64_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => (x - y).abs() < 0.05,
        _ => false,
    }
}

#[inline]
fn fps_stats_eq(a: &FpsStats, b: &FpsStats) -> bool {
    opt_f64_eq(a.fps, b.fps)
        && opt_f64_eq(a.frametime_ms, b.frametime_ms)
        && opt_f64_eq(a.low1, b.low1)
        && opt_f64_eq(a.low01, b.low01)
}

#[inline]
fn fg_info_eq(a: &ForegroundInfo, b: &ForegroundInfo) -> bool {
    a.pid == b.pid && a.is_game == b.is_game && a.exe == b.exe
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, exe: &str, started_at: f64, duration_sec: u64) -> PerfSessionMeta {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "exe": exe,
            "name": "",
            "startedAt": started_at,
            "endedAt": started_at,
            "durationSec": duration_sec,
        }))
        .expect("valid session meta")
    }

    #[test]
    fn session_key_is_stable_and_distinct() {
        assert_eq!(session_key("abc-1"), session_key("abc-1"));
        assert_ne!(session_key("abc-1"), session_key("abc-2"));
    }

    #[test]
    fn swap_dir_follows_tab_order() {
        assert_eq!(swap_dir(0, 3), SwapDir::Forward);
        assert_eq!(swap_dir(5, 2), SwapDir::Back);
        assert_eq!(swap_dir(RailMode::Sessions.index(), RailMode::ByGame.index()), SwapDir::Forward);
    }

    #[test]
    fn game_groups_merge_by_exe_newest_first() {
        let rows: Vec<SessionRow> = [
            meta("a", "Foo.exe", 1_000.0, 10),
            meta("b", "bar.exe", 3_000.0, 5),
            meta("c", " foo.exe", 2_000.0, 20),
        ]
        .into_iter()
        .map(SessionRow::new)
        .collect();
        let groups = build_game_groups(&rows);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].exe_lower, "bar.exe");
        let foo = &groups[1];
        assert_eq!(&*foo.session_ids, ["a".to_string(), "c".to_string()]);
        assert_eq!(foo.latest_id, "c");
        assert_eq!(foo.total_duration_sec, 30);
        assert_eq!(foo.last_started, rows[2].started_short);
    }

    #[test]
    fn scope_points_pad_until_two_samples() {
        let (points, max) = scope_points(&VecDeque::from([90.0]));
        assert_eq!(&*points, [0.0, 0.0]);
        assert_eq!(max, 60.0 * 1.15);
        let (points, max) = scope_points(&VecDeque::from([30.0, 100.0]));
        assert_eq!(&*points, [30.0, 100.0]);
        assert_eq!(max, 100.0 * 1.15);
    }

    #[test]
    fn metric_hues_match_spec() {
        assert_eq!(FeaturedMetric::Fps.hue(), EfHue::Gpu);
        assert_eq!(FeaturedMetric::CpuClock.hue(), EfHue::Cpu);
        assert_eq!(FeaturedMetric::GpuTemp.hue(), EfHue::Temp);
        assert_eq!(FeaturedMetric::CpuPower.hue(), EfHue::Power);
        assert_eq!(FeaturedMetric::MemLoad.hue(), EfHue::Vram);
        assert_eq!(FeaturedMetric::Network.hue(), EfHue::Net);
    }

    #[test]
    fn hist_bar_height_keeps_todays_formula() {
        assert_eq!(hist_bar_height(0, 10.0), 2.0);
        assert_eq!(hist_bar_height(1, 100.0), 4.0);
        assert_eq!(hist_bar_height(10, 10.0), 92.0);
        assert_eq!(hist_bar_height(5, 10.0), 46.0);
    }
}
