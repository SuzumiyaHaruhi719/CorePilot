//! Single-owner system sampler.
//!
//! This thread is the ONLY caller that refreshes the shared `sysinfo::System`
//! and polls hardware sensors (`sensors.rs` + PDH + `sensord` sidecar). It
//! publishes immutable `Arc` snapshots + monotonic `AtomicU64` generation
//! counters so GPUI views read lock-free in `< 50 ns` and skip `cx.notify()`
//! whenever `gen == last_gen`.
//!
//! Process row construction runs **outside** the `state.sys` lock (only
//! `process::collect` holds `state.sys`), so slow handle/token/version lookups
//! never stall CPU/memory metrics for the OSD, taskbar plate, or recorder.
//! While the process list is idle, exited process handles are swept every ~15 s.

use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, OnceLock,
};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use crate::process::{self, ProcInfo};
use crate::sensors::{self, SensorSample};
use crate::state::AppState;
use crate::sysmon::{self, Metrics};

/// Length of the rolling background history ring buffers (matches chart width).
pub const HISTORY_LEN: usize = 60;

static PROC_SNAPSHOT: Lazy<Mutex<Arc<Vec<ProcInfo>>>> =
    Lazy::new(|| Mutex::new(Arc::new(Vec::new())));
static METRICS_SNAPSHOT: Lazy<Mutex<Arc<Metrics>>> =
    Lazy::new(|| Mutex::new(Arc::new(Metrics::default())));
static SENSORS_SNAPSHOT: Lazy<Mutex<Arc<SensorSample>>> =
    Lazy::new(|| Mutex::new(Arc::new(SensorSample::default())));

static STARTED: OnceLock<()> = OnceLock::new();
static SAMPLER_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

/// Monotonic millisecond timestamp of the most recent process-list request.
static PROC_DEMAND_MS: AtomicU64 = AtomicU64::new(0);
static LAST_WAKE_MS: AtomicU64 = AtomicU64::new(0);
static DEMAND_EPOCH: OnceLock<Instant> = OnceLock::new();

/// Generation counters bumped on every fresh snapshot publish so GPUI views
/// can compare `gen != last_gen` in O(1) and skip redundant `cx.notify()`.
static PROC_GEN: AtomicU64 = AtomicU64::new(0);
static METRICS_GEN: AtomicU64 = AtomicU64::new(0);
static SENSORS_GEN: AtomicU64 = AtomicU64::new(0);

/// `monotonic_ms` when the current process snapshot was published (`u64::MAX` = none yet).
static PROC_PUBLISHED_MS: AtomicU64 = AtomicU64::new(u64::MAX);
/// Demand stamp of a lone cold request whose walk has already been served, so
/// a 2 s demand window never buys a second unread walk on the next 1.5 s tick.
static SERVED_COLD_MS: AtomicU64 = AtomicU64::new(u64::MAX);
/// Demand stamp of the cold request currently waiting, if any.
static COLD_DEMAND_MS: AtomicU64 = AtomicU64::new(u64::MAX);

/// Whether background rolling telemetry rings are currently being recorded.
static BG_RECORD: AtomicBool = AtomicBool::new(false);

struct HistoryRings {
    cpu: VecDeque<f32>,
    mem_pct: VecDeque<f32>,
    gpu: VecDeque<f32>,
    disk: VecDeque<f64>,
    net: VecDeque<f64>,
    net_up: VecDeque<f64>,
    net_down: VecDeque<f64>,
    power: VecDeque<f32>,
    per_core: Vec<VecDeque<f32>>,
}

impl HistoryRings {
    fn new() -> Self {
        Self {
            cpu: VecDeque::from(vec![0.0; HISTORY_LEN]),
            mem_pct: VecDeque::from(vec![0.0; HISTORY_LEN]),
            gpu: VecDeque::from(vec![0.0; HISTORY_LEN]),
            disk: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net_up: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net_down: VecDeque::from(vec![0.0; HISTORY_LEN]),
            power: VecDeque::from(vec![0.0; HISTORY_LEN]),
            per_core: Vec::new(),
        }
    }

    fn push_f32(ring: &mut VecDeque<f32>, v: f32) {
        if ring.len() >= HISTORY_LEN {
            ring.pop_front();
        }
        ring.push_back(if v.is_finite() { v } else { 0.0 });
    }

    fn push_f64(ring: &mut VecDeque<f64>, v: f64) {
        if ring.len() >= HISTORY_LEN {
            ring.pop_front();
        }
        ring.push_back(if v.is_finite() { v } else { 0.0 });
    }

    fn record(&mut self, m: &Metrics, s: &SensorSample) {
        Self::push_f32(&mut self.cpu, m.cpu_overall);
        let mem_pct = if m.mem_total > 0 {
            (m.mem_used as f64 / m.mem_total as f64 * 100.0) as f32
        } else {
            0.0
        };
        Self::push_f32(&mut self.mem_pct, mem_pct);
        if !m.per_core.is_empty() {
            if self.per_core.len() != m.per_core.len() {
                self.per_core = (0..m.per_core.len())
                    .map(|_| VecDeque::from(vec![0.0; HISTORY_LEN]))
                    .collect();
            }
            for (ring, &val) in self.per_core.iter_mut().zip(m.per_core.iter()) {
                Self::push_f32(ring, val);
            }
        }
        Self::push_f32(&mut self.gpu, s.gpu_pct.unwrap_or(0.0));
        let disk = s.disk_read.unwrap_or(0) as f64 + s.disk_write.unwrap_or(0) as f64;
        Self::push_f64(&mut self.disk, disk);
        let up = s.net_up.unwrap_or(0) as f64;
        let down = s.net_down.unwrap_or(0) as f64;
        Self::push_f64(&mut self.net, up + down);
        Self::push_f64(&mut self.net_up, up);
        Self::push_f64(&mut self.net_down, down);
        let pwr = s.cpu_power.unwrap_or(0.0) + s.gpu_power.unwrap_or(0.0);
        Self::push_f32(&mut self.power, pwr);
    }

    fn snapshot(&self) -> MetricsHistorySnapshot {
        MetricsHistorySnapshot {
            recording: BG_RECORD.load(Ordering::Relaxed),
            cpu: self.cpu.iter().copied().collect(),
            mem_pct: self.mem_pct.iter().copied().collect(),
            gpu: self.gpu.iter().copied().collect(),
            disk: self.disk.iter().copied().collect(),
            net: self.net.iter().copied().collect(),
            net_up: self.net_up.iter().copied().collect(),
            net_down: self.net_down.iter().copied().collect(),
            power: self.power.iter().copied().collect(),
            per_core: self
                .per_core
                .iter()
                .map(|r| r.iter().copied().collect())
                .collect(),
        }
    }
}

static HISTORY: Lazy<Mutex<HistoryRings>> = Lazy::new(|| Mutex::new(HistoryRings::new()));

/// Snapshot of the rolling 60-sample background telemetry rings.
#[derive(Clone, Debug, Default)]
pub struct MetricsHistorySnapshot {
    pub recording: bool,
    pub cpu: Vec<f32>,
    pub mem_pct: Vec<f32>,
    pub gpu: Vec<f32>,
    pub disk: Vec<f64>,
    pub net: Vec<f64>,
    pub net_up: Vec<f64>,
    pub net_down: Vec<f64>,
    pub power: Vec<f32>,
    pub per_core: Vec<Vec<f32>>,
}

/// Enable or disable background 60-sample rolling history recording.
pub fn set_bg_record(enabled: bool) {
    let prev = BG_RECORD.swap(enabled, Ordering::Relaxed);
    if enabled && !prev {
        wake();
    }
}

/// Whether background rolling history recording is currently enabled.
pub fn is_bg_record() -> bool {
    BG_RECORD.load(Ordering::Relaxed)
}

/// Read a copy of the 60-sample rolling history rings (for seeding UI charts).
pub fn metrics_history_snapshot() -> MetricsHistorySnapshot {
    HISTORY.lock().snapshot()
}

/// Sampler cadence when at least one UI or background consumer is active.
const SAMPLE_INTERVAL: Duration = Duration::from_millis(1500);
/// Idle-tray park interval when ZERO consumers (UI hidden/occluded, no OSD/
/// taskbar/overlay/recorder/bg-history) need live metrics. Sweeps exited
/// process handles once per wakeup and runs 0 `sysinfo`/`sensors`/`NVML` work.
const IDLE_PARK_INTERVAL: Duration = Duration::from_secs(15);
const MIN_GAP: Duration = Duration::from_millis(100);
/// A snapshot older than this is "cold": `proc_snapshot` waits for a fresh walk.
const STALE_AFTER: Duration = Duration::from_millis(3500);
/// Cold-start wait budget for on-demand process enumeration.
const COLD_WAIT_MAX: Duration = Duration::from_millis(1200);
const COLD_WAIT_STEP: Duration = Duration::from_millis(20);
/// While the process roster is idle, sweep exited process handles every ~15 s.
const IDLE_SWEEP_EVERY: u32 = 10;

/// Immediately unpark the sampler thread (called on window open/focus or when
/// any OSD/taskbar/overlay/recorder consumer activates).
pub fn wake() {
    if let Some(thread) = SAMPLER_THREAD.get() {
        thread.unpark();
    }
}

/// Release the cached process list snapshot when closing to tray so its heap
/// memory is reclaimed immediately.
pub(crate) fn clear_proc_snapshot() {
    *PROC_SNAPSHOT.lock() = Arc::new(Vec::new());
    PROC_PUBLISHED_MS.store(u64::MAX, Ordering::Release);
}

/// Generation counter for CPU/memory metrics snapshots.
pub fn metrics_generation() -> u64 {
    METRICS_GEN.load(Ordering::Acquire)
}

/// Generation counter for hardware sensor snapshots.
pub fn sensors_generation() -> u64 {
    SENSORS_GEN.load(Ordering::Acquire)
}

/// Generation counter for process roster snapshots.
pub fn proc_generation() -> u64 {
    PROC_GEN.load(Ordering::Acquire)
}

fn wake_sampler(now: u64) {
    let last_wake = LAST_WAKE_MS.load(Ordering::Relaxed);
    if now.saturating_sub(last_wake) >= 200
        && LAST_WAKE_MS
            .compare_exchange(last_wake, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        if let Some(thread) = SAMPLER_THREAD.get() {
            thread.unpark();
        }
    }
}

/// Latest process list (O(1) Arc clone when warm; waits for a fresh sweep on cold
/// demand so callers never act on a stale/recycled PID).
pub fn proc_snapshot(state: &Arc<AppState>) -> Result<Arc<Vec<ProcInfo>>, String> {
    let now = monotonic_ms();
    PROC_DEMAND_MS.store(now, Ordering::Relaxed);
    let published = PROC_PUBLISHED_MS.load(Ordering::Acquire);
    let cold =
        published == u64::MAX || now.saturating_sub(published) > STALE_AFTER.as_millis() as u64;
    start(Arc::clone(state));
    if cold {
        COLD_DEMAND_MS.store(now, Ordering::Relaxed);
        let generation = PROC_GEN.load(Ordering::Acquire);
        wake_sampler(now);
        let deadline = Instant::now() + COLD_WAIT_MAX;
        while PROC_GEN.load(Ordering::Acquire) == generation && Instant::now() < deadline {
            std::thread::sleep(COLD_WAIT_STEP);
        }
        if PROC_GEN.load(Ordering::Acquire) == generation {
            return Err("process list refresh timed out".into());
        }
    }
    Ok(PROC_SNAPSHOT.lock().clone())
}

/// Non-blocking read of whatever process snapshot is currently cached.
pub fn proc_snapshot_cached() -> Arc<Vec<ProcInfo>> {
    PROC_SNAPSHOT.lock().clone()
}

/// Stamp process-list demand so the sampler refreshes on its next cycle (wakes
/// immediately if cold) without blocking the caller thread.
///
/// Defense-in-depth gaming guard: ignored whenever the main UI window is closed
/// to tray or occluded behind a fullscreen game so a forgotten UI tab can never
/// trigger `TH32CS_SNAPTHREAD` + 700-process walks during gameplay.
pub fn touch_proc_demand(state: &Arc<AppState>) {
    if crate::ui_visibility::main_hidden() || crate::ui_visibility::ui_occluded() {
        return;
    }
    let now = monotonic_ms();
    PROC_DEMAND_MS.store(now, Ordering::Relaxed);
    start(Arc::clone(state));
    let published = PROC_PUBLISHED_MS.load(Ordering::Acquire);
    let cold =
        published == u64::MAX || now.saturating_sub(published) > STALE_AFTER.as_millis() as u64;
    if cold {
        wake_sampler(now);
    }
}

fn monotonic_ms() -> u64 {
    DEMAND_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Latest CPU/mem metrics (`< 50 ns` Arc clone).
pub fn metrics_snapshot() -> Arc<Metrics> {
    METRICS_SNAPSHOT.lock().clone()
}

/// Latest sensors sample (`< 50 ns` Arc clone).
pub fn sensors_snapshot() -> Arc<SensorSample> {
    SENSORS_SNAPSHOT.lock().clone()
}

fn has_active_consumer(demand: u64, now: u64) -> bool {
    let ui_visible = !crate::ui_visibility::main_hidden() && !crate::ui_visibility::ui_occluded();
    if ui_visible
        || BG_RECORD.load(Ordering::Relaxed)
        || crate::taskbar_mon::is_enabled()
        || crate::desktop_osd::is_active_consumer()
        || crate::overlay_inject::is_active()
        || crate::perf_recorder::active_session_count() > 0
        || crate::fan_autotune::passive::is_active()
    {
        return true;
    }
    demand != 0
        && now.saturating_sub(demand) <= 2_000
        && demand != SERVED_COLD_MS.load(Ordering::Relaxed)
}

/// Spawn the supervised sampler thread (idempotent).
pub fn start(state: Arc<AppState>) {
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("corepilot-sampler".into())
            .spawn(move || {
                let mut idle_ticks: u32 = 0;
                loop {
                    if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                        break;
                    }
                    let now = monotonic_ms();
                    let demand = PROC_DEMAND_MS.load(Ordering::Relaxed);
                    if !has_active_consumer(demand, now) {
                        process::sweep_exited();
                        std::thread::park_timeout(IDLE_PARK_INTERVAL);
                        continue;
                    }
                    let started = Instant::now();
                    if crate::hitch_probe::off(crate::hitch_probe::Src::Sampler) {
                        // Hitch probe A/B phase: no sampling (snapshots hold their last value).
                        std::thread::park_timeout(SAMPLE_INTERVAL);
                        continue;
                    }
                    let _span = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Sampler);

                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let logical = state.topo.logical_count.max(1) as f32;
                        let demand = PROC_DEMAND_MS.load(Ordering::Relaxed);
                        let wanted = demand != 0
                            && monotonic_ms().saturating_sub(demand) <= 2_000
                            && demand != SERVED_COLD_MS.load(Ordering::Relaxed);

                        // Keep ToolHelp thread walk outside `state.sys`.
                        let threads = wanted.then(|| process::thread_counts().unwrap_or_default());

                        // Only sysinfo's refresh + raw copy hold `state.sys`; per-PID OS
                        // detail/handle/version lookups run after releasing `state.sys`.
                        let (raw, metrics) = {
                            let mut sys = state.sys.lock();
                            let raw = threads.is_some().then(|| process::collect(&mut sys));
                            (raw, sysmon::sample(&mut sys))
                        };
                        let metrics_arc = Arc::new(metrics);
                        *METRICS_SNAPSHOT.lock() = Arc::clone(&metrics_arc);
                        METRICS_GEN.fetch_add(1, Ordering::Release);

                        match (raw, threads) {
                            (Some(raw), Some(threads)) => {
                                let procs = process::build_rows(raw, &threads, logical);
                                *PROC_SNAPSHOT.lock() = Arc::new(procs);
                                PROC_PUBLISHED_MS.store(monotonic_ms(), Ordering::Release);
                                if COLD_DEMAND_MS.load(Ordering::Relaxed) == demand {
                                    SERVED_COLD_MS.store(demand, Ordering::Relaxed);
                                }
                                PROC_GEN.fetch_add(1, Ordering::Release);
                            }
                            _ => {
                                idle_ticks = idle_ticks.wrapping_add(1);
                                if idle_ticks.is_multiple_of(IDLE_SWEEP_EVERY) {
                                    process::sweep_exited();
                                }
                            }
                        }

                        let sensors_arc = Arc::new(sensors::sample());
                        *SENSORS_SNAPSHOT.lock() = Arc::clone(&sensors_arc);
                        SENSORS_GEN.fetch_add(1, Ordering::Release);

                        if BG_RECORD.load(Ordering::Relaxed) {
                            HISTORY.lock().record(&metrics_arc, &sensors_arc);
                        }
                    }));
                    if res.is_err() {
                        tracing::warn!("corepilot-sampler tick panicked; continuing");
                    }
                    drop(_span); // the wait below is not sampling work

                    let elapsed = started.elapsed();
                    let remaining = SAMPLE_INTERVAL.saturating_sub(elapsed).max(MIN_GAP);
                    std::thread::park_timeout(remaining);
                }
            });
        match spawned {
            Ok(handle) => {
                let _ = SAMPLER_THREAD.set(handle.thread().clone());
            }
            Err(e) => {
                tracing::warn!("corepilot-sampler thread failed to spawn: {e}");
            }
        }
    });
}
