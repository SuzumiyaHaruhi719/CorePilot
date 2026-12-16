//! **Backend per-game performance-session recorder.**
//!
//! This is the reliable replacement for the old frontend recorder
//! (`src/hooks/usePerfRecorder.ts`). That recorder ran on a `setInterval` inside
//! the main WebView2 window; when a GPU-heavy game holds the foreground,
//! CorePilot's renderer is backgrounded/occluded and Chromium freezes its task
//! scheduler — so ~1 in 3 sessions was silently missed (reproduced on FurMark).
//!
//! A native background thread is immune to that freeze, so the SAMPLING now lives
//! here and the frontend only PERSISTS + DISPLAYS the result:
//!
//! * This thread (~5 Hz, [`SAMPLE_PERIOD`]) watches the foreground app via
//!   [`crate::fps::foreground_info`] and, while a recordable game runs, appends a
//!   [`PerfSampleOut`] (the exact camelCase shape of the frontend `PerfSample`)
//!   pulling the same metric sources the OSD/`fetchOsdData` reads.
//! * Recording config (master switch + record white/black list + OSD whitelist)
//!   is **pushed from the frontend** via [`perf_recorder_config`] — we never parse
//!   the store from Rust. Names are lowercased exe names.
//! * On finalize (game PID exits, a different target takes the foreground, or
//!   recording is disabled) the buffered session is emitted as a single
//!   `perf://session` event. The listener lives in the main window, which
//!   un-freezes the moment the game closes (it returns to the foreground), so the
//!   queued event is delivered exactly when we want the report to pop.
//!
//! Session model (v2): sessions are keyed **per PID** and run concurrently.
//! A session ends ONLY when its process exits, recording is disabled, or its
//! exe gets blacklisted — never because another window (even another game)
//! took the foreground. That is what makes one continuous report per game
//! run: alt-tabbing to anything, including a false-positive "game", no longer
//! finalizes/splits the real session.
//!
//! Junk-session filter: at finalize, a session is persisted only if the user
//! explicitly whitelisted the exe (record- or OSD-whitelist) OR it actually
//! *rendered like a game* — ≥ [`MIN_RENDERED_SECS`] cumulative seconds of
//! samples at ≥ [`crate::fps::GAME_FPS_MIN`] FPS. This is what solves the
//! launcher-and-game-share-one-exe problem (dcs.exe) together with the
//! handoff check in `finalize` (`has_live_same_exe_child`): the DCS launcher
//! plays a VIDEO background (≥20 fps, so FPS alone can't tell it apart) but
//! always spawns the game as a same-exe child and exits — that signature
//! discards it, while the real game PID passes — no blacklist needed. It
//! also drops storefront-library false positives (Steam installs tools, e.g.
//! Tacview) that idle below a game-like rate. When the ETW present pipeline
//! is down (no admin → every FPS is None), the filter bypasses itself rather
//! than discarding real sessions.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use once_cell::sync::Lazy;
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use crate::state::AppState;

/// Sampling cadence — ~5 Hz, matching the spec (the old frontend recorder ran at
/// ~1 Hz). A native thread can sustain this without the renderer-freeze risk.
const SAMPLE_PERIOD: Duration = Duration::from_millis(200);

/// A finalized session is only persisted if it accumulated at least this many
/// seconds of samples at a game-like present rate (≥ `fps::GAME_FPS_MIN`),
/// unless the exe is explicitly whitelisted. Launchers / tools / menus poked
/// for a moment never reach this; any real play session does.
const MIN_RENDERED_SECS: f64 = 30.0;

/// Upper bound on simultaneously-tracked sessions — belt-and-suspenders so a
/// pathological detection storm can't grow sample buffers without limit.
const MAX_CONCURRENT: usize = 4;

/// Stored samples per session before it is thinned (4 h at 5 Hz, ~24 MB).
/// Past the cap every other stored sample is dropped and the store stride
/// doubles, so memory stays bounded while preserving the newest sample.
const MAX_STORED_SAMPLES: usize = 72_000;

/// Gaps between consecutive samples longer than this (sleep/hibernate with the
/// game still running) are not integrated into energy or counted as played time.
const MAX_SAMPLE_GAP_MS: f64 = 60_000.0;

/// Recording configuration pushed from the frontend. The frontend owns the
/// stores; it lowercases exe names and hands us flat lists so the recorder never
/// has to parse the tauri-store. Defaults: recording ON, empty lists (mirrors
/// `settings.perfRecording = true` and empty record/OSD target lists at startup).
#[derive(Default)]
struct RecorderConfig {
    /// Master switch (`settings.perfRecording`). When false we finalize any active
    /// session and record nothing.
    enabled: bool,
    /// Force-RECORD exe names (record white list — record even if not auto-detected
    /// as a game).
    white: Vec<String>,
    /// NEVER-record exe names (record black list — skip entirely, even if detected
    /// as a game; lets the user kill a false positive).
    black: Vec<String>,
    /// OSD whitelist exe names — also force-record, kept for back-compat so an
    /// existing OSD-whitelist setup (e.g. furmark) keeps recording.
    osd_white: Vec<String>,
}

/// Default config until the frontend pushes one: recording enabled (matches the
/// `perfRecording: true` default) with empty lists. So even if the frontend never
/// calls `perf_recorder_config` (it does, on mount), auto-detected games still
/// record.
static CONFIG: Lazy<Mutex<RecorderConfig>> = Lazy::new(|| {
    Mutex::new(RecorderConfig {
        enabled: true,
        white: Vec::new(),
        black: Vec::new(),
        osd_white: Vec::new(),
    })
});

/// Ensures the recorder thread is spawned at most once.
static RECORDER_STARTED: AtomicBool = AtomicBool::new(false);

/// Parks the recorder thread with 0 wakeups/sec while recording is disabled.
static WAKE_MU: Mutex<()> = Mutex::new(());
static WAKE_CV: Condvar = Condvar::new();

/// Wake the recorder thread immediately (used on config changes and shutdown).
pub fn wake_recorder() {
    let _g = WAKE_MU.lock();
    WAKE_CV.notify_all();
}

/// How many sessions are live right now. The `active` map itself is thread-local
/// to the recorder loop (deliberately — no lock on the 5 Hz path), so this
/// mirror is how the rest of the app can ask. Written once per tick.
///
/// The self-updater reads it: sessions only finalize when their process exits,
/// so quitting the app to install discards whatever is mid-recording.
static ACTIVE_SESSIONS: AtomicUsize = AtomicUsize::new(0);

/// Number of game sessions currently being recorded.
pub fn active_session_count() -> usize {
    ACTIVE_SESSIONS.load(Ordering::Relaxed)
}

/// One ~5 Hz performance sample. **Field names and nullability mirror the
/// persisted `PerfSample` (`perf-sessions/<uuid>.json`) exactly**.
#[derive(Default, Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct PerfSampleOut {
    /// Milliseconds since session start.
    pub t: f64,
    pub fps: Option<f64>,
    pub frametime_ms: Option<f64>,
    pub cpu_load: Option<f64>,
    pub cpu_temp: Option<f64>,
    pub cpu_power: Option<f64>,
    pub cpu_clock: Option<f64>,
    pub gpu_load: Option<f64>,
    pub gpu_temp: Option<f64>,
    pub gpu_power: Option<f64>,
    pub gpu_clock: Option<f64>,
    pub vram_load: Option<f64>,
    pub mem_load: Option<f64>,
    pub gpu_mem_clock: Option<f64>,
    pub gpu_mem_ctrl_load: Option<f64>,
    pub gpu_fan: Option<f64>,
    pub disk_load: Option<f64>,
    pub disk_read: Option<f64>,
    pub disk_write: Option<f64>,
    pub net_down: Option<f64>,
    pub net_up: Option<f64>,
}

/// Summary statistics computed from the full (pre-downsample) series.
#[derive(Default, Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct PerfSummaryOut {
    pub avg_fps: Option<f64>,
    pub min_fps: Option<f64>,
    pub max_fps: Option<f64>,
    pub low1: Option<f64>,
    pub low01: Option<f64>,
    pub avg_frametime_ms: Option<f64>,
    pub avg_cpu_load: Option<f64>,
    pub avg_cpu_temp: Option<f64>,
    pub max_cpu_temp: Option<f64>,
    pub avg_cpu_power: Option<f64>,
    pub max_cpu_power: Option<f64>,
    pub avg_cpu_clock: Option<f64>,
    pub avg_gpu_load: Option<f64>,
    pub avg_gpu_temp: Option<f64>,
    pub max_gpu_temp: Option<f64>,
    pub avg_gpu_power: Option<f64>,
    pub max_gpu_power: Option<f64>,
    pub avg_gpu_clock: Option<f64>,
    pub avg_vram_load: Option<f64>,
    pub max_vram_load: Option<f64>,
    pub avg_mem_load: Option<f64>,
    pub energy_wh: Option<f64>,
    pub co2_kg: Option<f64>,
}

/// Payload handed to the runtime session callback when a session finalizes.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SessionPayload {
    pub meta: SessionMeta,
    pub summary: PerfSummaryOut,
    pub samples: Vec<PerfSampleOut>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub exe: String,
    pub name: String,
    pub path: Option<String>,
    pub started_at: f64,
    pub ended_at: f64,
    pub duration_sec: u64,
    pub cpu_name: Option<String>,
    pub gpu_name: Option<String>,
}

/// Live recording state, owned by the recorder thread (never shared).
struct ActiveSession {
    /// Lowercased exe name of the detected game.
    exe: String,
    /// Display name resolved at session start.
    name: String,
    /// Full executable path, resolved once at session start.
    path: Option<String>,
    /// Epoch ms when recording started (also the sample-`t` base).
    started_at: f64,
    cpu_name: Option<String>,
    gpu_name: Option<String>,
    samples: Vec<PerfSampleOut>,
    /// Samples whose FPS was ≥ `fps::GAME_FPS_MIN`.
    rendered_samples: u32,
    /// Store every `stride`-th tick's sample (doubles on thinning).
    stride: u64,
    /// Total ticks sampled so far.
    ticks: u64,
}

/// **Push recorder config.** Lowercases exe-name lists and updates shared state
/// read by the recorder thread on its next tick. Never fails.
pub fn perf_recorder_config(
    enabled: bool,
    white: Vec<String>,
    black: Vec<String>,
    osd_white: Vec<String>,
) {
    let lower = |v: Vec<String>| v.into_iter().map(|s| s.trim().to_lowercase()).collect();
    {
        let mut cfg = CONFIG.lock();
        cfg.enabled = enabled;
        cfg.white = lower(white);
        cfg.black = lower(black);
        cfg.osd_white = lower(osd_white);
    }
    wake_recorder();
}

/// Current epoch time in milliseconds (f64 so it matches persisted JSON numbers).
fn now_epoch_ms() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Resolve the CPU brand string the way `get_overview` does. `None` if unavailable.
fn cpu_name(state: &AppState) -> Option<String> {
    let sys = state.sys.lock();
    sys.cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolve the GPU name from NVML. `None` when unavailable.
fn gpu_name() -> Option<String> {
    let g = crate::gpu::gpu_oc_info_snapshot();
    if g.available && !g.name.is_empty() {
        Some(g.name)
    } else {
        None
    }
}

/// Resolve the full executable path for `pid` without locking `state.sys`.
fn exe_path(pid: u32) -> Option<String> {
    crate::fps::process_image_path(pid)
}

/// Pull one metric snapshot for `pid` and build a [`PerfSampleOut`].
///
/// The metric→field mapping mirrors the frontend `sample()` in
/// `usePerfRecorder.ts` (which reads `fetchOsdData`) and the in-frame OSD sampler
/// (`overlay_inject::publish_metrics`) one-for-one: prefer NVML for GPU
/// util/temp/power/clocks/VRAM, fall back to the PDH/sidecar aggregate; CPU
/// load/mem from the shared `System`; CPU temp/power/clock + disk + net from the
/// sensors sample. Unavailable metrics are `None` (→ `null`), never fabricated.
fn build_sample(session: &ActiveSession, pid: u32) -> PerfSampleOut {
    // CPU + memory and sensors come from the single-owner sampler snapshots, so
    // this 5 Hz path never locks `state.sys` or re-samples hardware (that pile-up
    // froze the app). ≤1 sampler tick stale — fine for a session recorder. Read
    // through the Arc — no struct clone needed at 5 Hz × sessions.
    let metrics = crate::sampler::metrics_snapshot();
    let sensors = crate::sampler::sensors_snapshot();
    // NVML GPU snapshot (cached at <=1 Hz off-thread).
    let gpu = crate::gpu::gpu_oc_info_snapshot();
    crate::telemetry::note_nvml_available(gpu.available);
    // Frame pacing for THIS pid (O(1) cached between ETW flush batches).
    let fps = crate::fps::stats_for_pid(pid);

    // GPU util/temp/power: prefer NVML, else the PDH/sidecar aggregate (identical
    // precedence to `osd.ts` / the frontend recorder).
    let gpu_load = if gpu.available {
        Some(gpu.utilization_gpu as f64)
    } else {
        sensors.gpu_pct.map(|v| v as f64)
    };
    let gpu_temp = if gpu.available {
        Some(gpu.temperature as f64)
    } else {
        sensors.gpu_temp.map(|v| v as f64)
    };
    let gpu_power = if gpu.available {
        Some(gpu.power_usage_w)
    } else {
        sensors.gpu_power.map(|v| v as f64)
    };
    // Clocks/fan/mem-ctrl only come from NVML; 0 means "unknown" → null.
    let nonzero = |v: u32| (v != 0).then_some(v as f64);
    let gpu_clock = if gpu.available {
        nonzero(gpu.graphics_clock)
    } else {
        None
    };
    let gpu_mem_clock = if gpu.available {
        nonzero(gpu.mem_clock)
    } else {
        None
    };
    let gpu_fan = if gpu.available {
        Some(gpu.fan_speed_pct as f64)
    } else {
        None
    };
    // GPU memory-controller utilization (NVML `utilization_mem`); the frontend
    // `PerfSample.gpuMemCtrlLoad` is optional and the old recorder never set it,
    // but we populate it when NVML exposes it (the report tolerates extra fields).
    let gpu_mem_ctrl_load = if gpu.available {
        Some(gpu.utilization_mem as f64)
    } else {
        None
    };

    // VRAM %: prefer NVML used/total, else the PDH/DXGI sidecar values.
    let vram_load = if gpu.available && gpu.mem_total_bytes > 0 {
        Some((gpu.mem_used_bytes as f64 / gpu.mem_total_bytes as f64) * 100.0)
    } else if let (Some(used), Some(total)) = (sensors.vram_used, sensors.vram_total) {
        if total > 0 {
            Some((used as f64 / total as f64) * 100.0)
        } else {
            None
        }
    } else {
        None
    };

    // RAM % from the system sample.
    let mem_load = if metrics.mem_total > 0 {
        Some((metrics.mem_used as f64 / metrics.mem_total as f64) * 100.0)
    } else {
        None
    };

    PerfSampleOut {
        t: now_epoch_ms() - session.started_at,
        fps: fps.fps,
        frametime_ms: fps.frametime_ms,
        cpu_load: Some(metrics.cpu_overall as f64),
        cpu_temp: sensors.cpu_temp.map(|v| v as f64),
        cpu_power: sensors.cpu_power.map(|v| v as f64),
        cpu_clock: sensors.cpu_clock,
        gpu_load,
        gpu_temp,
        gpu_power,
        gpu_clock,
        vram_load,
        mem_load,
        gpu_mem_clock,
        gpu_mem_ctrl_load,
        gpu_fan,
        disk_load: sensors.disk_pct.map(|v| v as f64),
        disk_read: sensors.disk_read.map(|v| v as f64),
        disk_write: sensors.disk_write.map(|v| v as f64),
        net_down: sensors.net_down.map(|v| v as f64),
        net_up: sensors.net_up.map(|v| v as f64),
    }
}

/// True when a finished `session` deserves a persisted report. Explicit user
/// intent (record- or OSD-whitelist) always keeps it; otherwise it must have
/// rendered at a game-like rate for ≥ [`MIN_RENDERED_SECS`] cumulative — this
/// is what silently drops launcher PIDs (dcs.exe launcher), storefront tools
/// (Steam-installed Tacview) and other junk. With the ETW present pipeline
/// down every FPS is `None`, so the render test would discard REAL sessions —
/// bypass it then (pre-filter behavior).
fn should_keep(session: &ActiveSession, white: &[String], osd_white: &[String]) -> bool {
    let whitelisted = white.contains(&session.exe) || osd_white.contains(&session.exe);
    should_keep_inner(
        session.rendered_samples,
        whitelisted,
        crate::fps::etw_alive(),
    )
}

/// Pure decision core of [`should_keep`] (split out for unit testing).
fn should_keep_inner(rendered_samples: u32, whitelisted: bool, etw_alive: bool) -> bool {
    whitelisted
        || !etw_alive
        || f64::from(rendered_samples) * SAMPLE_PERIOD.as_secs_f64() >= MIN_RENDERED_SECS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junk_filter() {
        let need = (MIN_RENDERED_SECS / SAMPLE_PERIOD.as_secs_f64()) as u32; // 150
        assert!(
            !should_keep_inner(0, false, true),
            "launcher/tool discarded"
        );
        assert!(!should_keep_inner(need - 1, false, true), "below threshold");
        assert!(should_keep_inner(need, false, true), "real game kept");
        assert!(should_keep_inner(0, true, true), "whitelist always kept");
        assert!(should_keep_inner(0, false, false), "ETW down → bypass");
    }

    fn at(t: f64, w: f64) -> PerfSampleOut {
        PerfSampleOut {
            t,
            cpu_power: Some(w),
            ..Default::default()
        }
    }

    #[test]
    fn energy_and_played_time_skip_sleep_gaps() {
        let eight_h = 8.0 * 3_600_000.0;
        let samples = vec![
            at(0.0, 100.0),
            at(2_000.0, 100.0),
            at(2_000.0 + eight_h, 100.0),
            at(4_000.0 + eight_h, 100.0),
        ];
        let wh = energy_wh(&samples).unwrap();
        assert!((wh - 100.0 * 4.0 / 3600.0).abs() < 1e-9, "{wh}");
        assert_eq!(active_ms(&samples), 4_000.0);
    }

    #[test]
    fn thinning_halves_and_keeps_the_newest() {
        let mut v: Vec<PerfSampleOut> = (0..10).map(|i| at(i as f64, 1.0)).collect();
        thin(&mut v);
        let ts: Vec<f64> = v.iter().map(|s| s.t).collect();
        assert_eq!(ts, [0.0, 2.0, 4.0, 6.0, 8.0, 9.0]);
    }
}

/// True when a LIVE process exists whose parent is `pid` and whose exe name
/// (lowercased) equals `exe` — the launcher→game handoff signature. A
/// launcher that shares its exe with the game (dcs.exe: `bin\DCS.exe` shows a
/// CEF launcher whose VIDEO background presents at ≥20 fps, defeating the
/// render filter, then spawns the game and exits) is caught here at finalize:
/// its just-spawned same-exe child is still alive, so the launcher session is
/// discarded regardless of its FPS profile. A real game quitting has no
/// same-exe child, so this never drops genuine sessions — unlike matching on
/// exe name alone, which would eat a quick quit-and-relaunch.
fn has_live_same_exe_child(pid: u32, exe: &str) -> bool {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                if entry.th32ParentProcessID == pid {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
                    if name == exe {
                        found = true;
                        break;
                    }
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(snapshot);
        found
    }
}

const CHART_POINTS: usize = 1200;

struct StatAcc {
    sum: f64,
    count: u64,
    min: f64,
    max: f64,
}

impl Default for StatAcc {
    fn default() -> Self {
        Self {
            sum: 0.0,
            count: 0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }
}

impl StatAcc {
    #[inline]
    fn push(&mut self, v: Option<f64>) {
        if let Some(x) = v {
            if x.is_finite() {
                self.sum += x;
                self.count += 1;
                if x < self.min {
                    self.min = x;
                }
                if x > self.max {
                    self.max = x;
                }
            }
        }
    }

    #[inline]
    fn avg(&self) -> Option<f64> {
        (self.count > 0).then(|| self.sum / self.count as f64)
    }

    #[inline]
    fn min(&self) -> Option<f64> {
        (self.count > 0).then_some(self.min)
    }

    #[inline]
    fn max(&self) -> Option<f64> {
        (self.count > 0).then_some(self.max)
    }
}

fn sum_power(s: &PerfSampleOut) -> Option<f64> {
    match (
        s.cpu_power.filter(|v| v.is_finite()),
        s.gpu_power.filter(|v| v.is_finite()),
    ) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    }
}
fn energy_wh(samples: &[PerfSampleOut]) -> Option<f64> {
    if samples.len() < 2 {
        return None;
    }
    let mut wh = 0.0;
    let mut any = false;
    for pair in samples.windows(2) {
        let dt = pair[1].t - pair[0].t;
        if !dt.is_finite() || dt <= 0.0 || dt > MAX_SAMPLE_GAP_MS {
            continue;
        }
        let a = sum_power(&pair[0]);
        let b = sum_power(&pair[1]);
        let Some(avg_w) = (match (a, b) {
            (None, None) => None,
            (Some(x), Some(y)) => Some((x + y) / 2.0),
            (Some(x), None) | (None, Some(x)) => Some(x),
        }) else {
            continue;
        };
        wh += avg_w * (dt / 3_600_000.0);
        any = true;
    }
    any.then_some(wh)
}

/// Single-pass summary computation (1 Vec for FPS percentiles via O(N) quickselect
/// instead of 22 temporary Vec allocations and 2 full O(N log N) sorts).
fn summarize_rust(samples: &[PerfSampleOut]) -> PerfSummaryOut {
    let mut fps_vals: Vec<f64> = Vec::with_capacity(samples.len());
    let mut fps = StatAcc::default();
    let mut frametime_ms = StatAcc::default();
    let mut cpu_load = StatAcc::default();
    let mut cpu_temp = StatAcc::default();
    let mut cpu_power = StatAcc::default();
    let mut cpu_clock = StatAcc::default();
    let mut gpu_load = StatAcc::default();
    let mut gpu_temp = StatAcc::default();
    let mut gpu_power = StatAcc::default();
    let mut gpu_clock = StatAcc::default();
    let mut vram_load = StatAcc::default();
    let mut mem_load = StatAcc::default();

    for s in samples {
        if let Some(v) = s.fps {
            if v.is_finite() {
                fps_vals.push(v);
                fps.push(Some(v));
            }
        }
        frametime_ms.push(s.frametime_ms);
        cpu_load.push(s.cpu_load);
        cpu_temp.push(s.cpu_temp);
        cpu_power.push(s.cpu_power);
        cpu_clock.push(s.cpu_clock);
        gpu_load.push(s.gpu_load);
        gpu_temp.push(s.gpu_temp);
        gpu_power.push(s.gpu_power);
        gpu_clock.push(s.gpu_clock);
        vram_load.push(s.vram_load);
        mem_load.push(s.mem_load);
    }

    let (low1, low01) = if fps_vals.is_empty() {
        (None, None)
    } else {
        let last = fps_vals.len() - 1;
        let idx1 = ((1.0 / 100.0) * last as f64).round() as usize;
        let idx01 = ((0.1 / 100.0) * last as f64).round() as usize;
        let cmp = |a: &f64, b: &f64| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal);
        let (_, &mut l1, _) = fps_vals.select_nth_unstable_by(idx1.min(last), cmp);
        let l01 = if idx01 >= idx1 {
            l1
        } else {
            let (_, &mut v, _) = fps_vals[..idx1].select_nth_unstable_by(idx01, cmp);
            v
        };
        (Some(l1), Some(l01))
    };

    let e = energy_wh(samples);
    PerfSummaryOut {
        avg_fps: fps.avg(),
        min_fps: fps.min(),
        max_fps: fps.max(),
        low1,
        low01,
        avg_frametime_ms: frametime_ms.avg(),
        avg_cpu_load: cpu_load.avg(),
        avg_cpu_temp: cpu_temp.avg(),
        max_cpu_temp: cpu_temp.max(),
        avg_cpu_power: cpu_power.avg(),
        max_cpu_power: cpu_power.max(),
        avg_cpu_clock: cpu_clock.avg(),
        avg_gpu_load: gpu_load.avg(),
        avg_gpu_temp: gpu_temp.avg(),
        max_gpu_temp: gpu_temp.max(),
        avg_gpu_power: gpu_power.avg(),
        max_gpu_power: gpu_power.max(),
        avg_gpu_clock: gpu_clock.avg(),
        avg_vram_load: vram_load.avg(),
        max_vram_load: vram_load.max(),
        avg_mem_load: mem_load.avg(),
        energy_wh: e,
        co2_kg: e.map(|v| v / 1000.0 * 0.55),
    }
}
fn quantize(v: Option<f64>) -> Option<f64> {
    v.map(|x| (x * 100.0).round() / 100.0)
}
fn quantize_sample(mut s: PerfSampleOut) -> PerfSampleOut {
    s.t = s.t.round();
    macro_rules! q { ($($f:ident),+) => { $(s.$f = quantize(s.$f);)+ }; }
    q!(
        fps,
        frametime_ms,
        cpu_load,
        cpu_temp,
        cpu_power,
        cpu_clock,
        gpu_load,
        gpu_temp,
        gpu_power,
        gpu_clock,
        vram_load,
        mem_load,
        gpu_mem_clock,
        gpu_mem_ctrl_load,
        gpu_fan,
        disk_load,
        disk_read,
        disk_write,
        net_down,
        net_up
    );
    s
}
fn downsample_rust(samples: Vec<PerfSampleOut>) -> Vec<PerfSampleOut> {
    if samples.len() <= CHART_POINTS {
        return samples.into_iter().map(quantize_sample).collect();
    }
    let step = samples.len() as f64 / CHART_POINTS as f64;
    let mut out: Vec<_> = (0..CHART_POINTS)
        .map(|i| samples[(i as f64 * step).floor() as usize].clone())
        .collect();
    out[CHART_POINTS - 1] = samples[samples.len() - 1].clone();
    out.into_iter().map(quantize_sample).collect()
}

pub type SessionCallback = Arc<dyn Fn(SessionPayload) + Send + Sync>;

/// Played time in ms: the span of the samples minus any sleep-sized gaps.
fn active_ms(samples: &[PerfSampleOut]) -> f64 {
    samples
        .windows(2)
        .map(|p| p[1].t - p[0].t)
        .filter(|dt| dt.is_finite() && *dt > 0.0 && *dt <= MAX_SAMPLE_GAP_MS)
        .sum()
}

/// Keep every other sample (the newest always survives so the end time stays exact).
fn thin(samples: &mut Vec<PerfSampleOut>) {
    let last = samples.len().saturating_sub(1);
    let mut i = 0;
    samples.retain(|_| {
        let keep = i % 2 == 0 || i == last;
        i += 1;
        keep
    });
}

/// Finalize a session: if it captured ≥1 sample AND passes [`should_keep`]
/// AND is not a launcher that just handed off to a same-exe child, invoke
/// `on_session` to persist + notify.
fn finalize(on_session: &SessionCallback, pid: u32, session: ActiveSession) {
    if session.samples.is_empty() {
        return;
    }
    {
        let cfg = CONFIG.lock();
        if !should_keep(&session, &cfg.white, &cfg.osd_white) {
            tracing::info!(
                "perf recorder: discarding junk session for {} ({} samples, {} game-rate)",
                session.exe,
                session.samples.len(),
                session.rendered_samples
            );
            return;
        }
    }
    if has_live_same_exe_child(pid, &session.exe) {
        tracing::info!(
            "perf recorder: discarding launcher session for {} (pid {pid} handed off to a same-exe child)",
            session.exe
        );
        return;
    }
    let ended_at = now_epoch_ms();
    let summary = summarize_rust(&session.samples);
    let slept = (ended_at - session.started_at) - active_ms(&session.samples);
    let played_ms = (ended_at - session.started_at)
        - if slept > MAX_SAMPLE_GAP_MS { slept } else { 0.0 };
    let payload = SessionPayload {
        meta: SessionMeta {
            exe: session.exe,
            name: session.name,
            path: session.path,
            started_at: session.started_at,
            ended_at,
            duration_sec: (played_ms / 1000.0).round().max(0.0) as u64,
            cpu_name: session.cpu_name,
            gpu_name: session.gpu_name,
        },
        summary,
        samples: downsample_rust(session.samples),
    };
    on_session(payload);
}

/// Begin tracking a freshly-detected foreground game.
fn start(state: &AppState, exe: &str, pid: u32) -> ActiveSession {
    let path = exe_path(pid);
    ActiveSession {
        exe: exe.to_lowercase(),
        name: crate::store::game_display_name(exe),
        path,
        started_at: now_epoch_ms(),
        cpu_name: cpu_name(state),
        gpu_name: gpu_name(),
        samples: Vec::new(),
        rendered_samples: 0,
        stride: 1,
        ticks: 0,
    }
}

/// One recorder tick over the pid-keyed session map.
/// `check_fg` is throttled to ~1 Hz while a game is actively recording so we
/// avoid 5 Hz `OpenProcess` + `QueryFullProcessImageNameW` + `game_library`
/// syscalls during gameplay while still sampling FPS/frametimes at 5 Hz.
fn tick(
    state: &AppState,
    on_session: &SessionCallback,
    active: &mut HashMap<u32, ActiveSession>,
    check_fg: bool,
) -> bool {
    let _span = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Recorder);
    // 1. Check enabled BEFORE any OS queries, and always publish 0 when disabled.
    if !CONFIG.lock().enabled {
        for (pid, cur) in active.drain() {
            finalize(on_session, pid, cur);
        }
        if ACTIVE_SESSIONS.swap(0, Ordering::Relaxed) != 0 {
            crate::sidecar::refresh_interval();
        }
        return false;
    }

    if check_fg || active.is_empty() {
        let fg = crate::fps::foreground_info_now();

        // 2. Reap exited processes → finalize their reports.
        let dead: Vec<u32> = active
            .keys()
            .copied()
            .filter(|&pid| !crate::fps::pid_alive(pid))
            .collect();
        for pid in dead {
            if let Some(cur) = active.remove(&pid) {
                finalize(on_session, pid, cur);
            }
        }

        let exe_lc: Option<String> = fg.exe.as_deref().map(|e| e.trim().to_lowercase());

        // 3. Match lists under lock (zero Vec clones per tick).
        let (rec_black, rec_white, osd_whitelisted) = {
            let cfg = CONFIG.lock();
            active.retain(|_, s| !cfg.black.contains(&s.exe));
            let listed = |list: &[String]| exe_lc.as_ref().is_some_and(|e| list.contains(e));
            (listed(&cfg.black), listed(&cfg.white), listed(&cfg.osd_white))
        };

        // 4. Start a session for a newly-foregrounded recordable target.
        if !rec_black
            && (fg.is_game || rec_white || osd_whitelisted)
            && fg.pid != 0
            && !active.contains_key(&fg.pid)
            && active.len() < MAX_CONCURRENT
        {
            if let Some(exe) = exe_lc {
                let was_empty = active.is_empty();
                active.insert(fg.pid, start(state, &exe, fg.pid));
                if was_empty {
                    ACTIVE_SESSIONS.store(active.len(), Ordering::Relaxed);
                    crate::sampler::wake();
                    crate::sidecar::refresh_interval();
                }
            }
        }
    }

    // 5. Sample every live session (5 Hz FPS/frametime capture, bounded memory).
    for (pid, live) in active.iter_mut() {
        let s = build_sample(live, *pid);
        if s.fps.is_some_and(|f| f >= crate::fps::GAME_FPS_MIN) {
            live.rendered_samples += 1;
        }
        live.ticks += 1;
        if live.ticks.is_multiple_of(live.stride) {
            live.samples.push(s);
            if live.samples.len() >= MAX_STORED_SAMPLES {
                thin(&mut live.samples);
                live.stride *= 2;
            }
        }
    }

    let prev = ACTIVE_SESSIONS.swap(active.len(), Ordering::Relaxed);
    if (prev == 0) != active.is_empty() {
        crate::sidecar::refresh_interval();
    }
    true
}

/// Start the long-lived recorder thread. Idempotent.
pub fn start_recorder(state: Arc<AppState>, on_session: SessionCallback) {
    if RECORDER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("corepilot-perf-recorder".into())
        .spawn(move || {
            let mut active: HashMap<u32, ActiveSession> = HashMap::new();
            let mut sub_tick: u32 = 0;
            loop {
                if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    break;
                }
                let check_fg = active.is_empty() || sub_tick.is_multiple_of(5);
                sub_tick = sub_tick.wrapping_add(1);
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    tick(&state, &on_session, &mut active, check_fg)
                }));
                let enabled = match result {
                    Ok(v) => v,
                    Err(_e) => {
                        tracing::warn!("perf recorder tick panicked; continuing");
                        true
                    }
                };
                if !enabled {
                    sub_tick = 0;
                    // Disabled → park on Condvar with 0 wakeups/sec until re-enabled.
                    let mut guard = WAKE_MU.lock();
                    if !CONFIG.lock().enabled && !crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                        WAKE_CV.wait(&mut guard);
                    }
                } else {
                    let sleep_for = if active.is_empty() {
                        sub_tick = 0;
                        Duration::from_millis(1000)
                    } else {
                        SAMPLE_PERIOD
                    };
                    let mut guard = WAKE_MU.lock();
                    let _ = WAKE_CV.wait_for(&mut guard, sleep_for);
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod parity_tests {
    use super::*;

    fn sample(t: f64, fps: Option<f64>, cpu_power: Option<f64>) -> PerfSampleOut {
        PerfSampleOut {
            t,
            fps,
            cpu_power,
            ..Default::default()
        }
    }

    #[test]
    fn summary_and_downsample_match_ts_fixture() {
        // Fixture mirrors the TypeScript reference: finite-only aggregates,
        // round(p / 100 * (n - 1)) percentile index, trapezoid energy, and
        // first/last-preserving evenly spaced downsampling.
        let input = vec![
            sample(0.0, Some(10.0), Some(100.0)),
            sample(1000.0, Some(20.0), Some(200.0)),
            sample(2000.0, None, None),
            sample(3000.0, Some(30.0), Some(300.0)),
        ];
        let out = summarize_rust(&input);
        assert_eq!(out.avg_fps, Some(20.0));
        assert_eq!(out.min_fps, Some(10.0));
        assert_eq!(out.max_fps, Some(30.0));
        assert_eq!(out.low1, Some(10.0));
        assert_eq!(out.low01, Some(10.0));
        assert!((out.energy_wh.unwrap() - 0.18055555555555555).abs() < 1e-15);
        assert!((out.co2_kg.unwrap() - 0.00009930555555555556).abs() < 1e-16);
        assert_eq!(downsample_rust(input.clone()).len(), input.len());
        let q = quantize_sample(sample(1.234, Some(12.3456), None));
        assert_eq!(q.t, 1.0);
        assert_eq!(q.fps, Some(12.35));
    }
}
