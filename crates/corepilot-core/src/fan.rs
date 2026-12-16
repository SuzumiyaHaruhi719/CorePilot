//! Motherboard fan control — the CorePilot "FanXpert" engine.
//!
//! The single `sensord` sidecar (LibreHardwareMonitor) is the actuator: it
//! streams fan RPM / board temperatures / fan-control (PWM) state on stdout and
//! accepts `set <id> <pct>` / `auto <id>` commands on stdin. `crate::sidecar`
//! owns that process; it feeds every parsed stdout line to [`ingest`] and
//! carries our commands (never blocking the caller).
//!
//! This module keeps the latest snapshot (for the UI), the per-fan configuration
//! pushed from the frontend, and a background engine that — once per ~2 s — turns
//! each fan's mode into a concrete command:
//! * `auto`   → return the header to BIOS control (sent once on transition);
//! * `manual` → hold a fixed duty %;
//! * `curve`  → interpolate a temperature→duty curve against a chosen temp source.
//!
//! Everything degrades gracefully: with no sidecar, no controllable header, or no
//! temperature reading, the relevant step simply no-ops and nothing is fabricated.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

// --- snapshot streamed from the sidecar ----------------------------------------

#[derive(Default, Clone)]
struct Raw {
    /// (id, name, rpm)
    fans: Vec<(String, String, Option<f32>)>,
    /// (id, name, °C)
    temps: Vec<(String, String, Option<f32>)>,
    /// (id, name, pct, controllable, hardware)
    controls: Vec<(String, String, Option<f32>, bool, String)>,
    /// control id -> (duty sensord holds it at, sensord's re-writes never made the chip
    /// show that duty). See `RepairDriven` in sensord.
    follow: HashMap<String, (Option<f32>, bool)>,
    /// The helper is one that reports `want` / `stuck` (an older one does not: its silence
    /// must not read as "holds nothing").
    follow_known: bool,
    /// Whether the sidecar has produced at least one parseable line.
    got_any: bool,
    received_at: Option<Instant>,
}

static SNAP: Lazy<Mutex<Raw>> = Lazy::new(|| Mutex::new(Raw::default()));

/// Headers whose BIOS hand-back was lost: a sensord process died WITHOUT its own
/// reset while we drove them (crash, or a hang the watchdog had to terminate).
/// LibreHardwareMonitor restores only the defaults the SAME process saved, so a
/// fresh sidecar's `auto` is a no-op and the first `set` records the pinned
/// state as "default" — the fan would stay at the last software duty (e.g. 25 %)
/// while temps climb, with every `auto` reporting success. These stay under a
/// safe software curve until reboot, which is the only thing that resets the
/// chip's mode registers.
static DIRTY: Lazy<Mutex<HashSet<String>>> = Lazy::new(|| Mutex::new(HashSet::new()));

/// Built-in curve (against the CPU temperature) for a dirty header the user left
/// on auto — the BIOS curve we can no longer hand it back to. 100 % without a
/// reading.
const FAILSAFE_CURVE: [CurvePoint; 4] = [
    CurvePoint {
        temp_c: 40.0,
        duty: 35.0,
    },
    CurvePoint {
        temp_c: 60.0,
        duty: 55.0,
    },
    CurvePoint {
        temp_c: 75.0,
        duty: 80.0,
    },
    CurvePoint {
        temp_c: 85.0,
        duty: 100.0,
    },
];

/// Per-fan configuration last pushed from the frontend.
static FAN_CONFIG: Lazy<Mutex<Vec<FanChannelConfig>>> = Lazy::new(|| Mutex::new(Vec::new()));

/// Last command applied per control id: (mode, duty%) — used to avoid spamming
/// the sidecar with redundant writes and to detect auto-mode transitions.
static LAST: Lazy<Mutex<HashMap<String, (String, i32)>>> = Lazy::new(|| Mutex::new(HashMap::new()));

/// Current applied duty per control id while in CURVE mode (the smoothed value the
/// fan is actually being driven toward its target from). Decoupled from `LAST`
/// (which is rounded + shared with manual/auto) so the ramp accumulates at full
/// precision and ignores the 2% write-hysteresis. Entries are seeded on the first
/// curve tick (or after a mode change) so a fan starts easing from where it is,
/// not from 0.
static CURVE_DUTY: Lazy<Mutex<HashMap<String, f32>>> = Lazy::new(|| Mutex::new(HashMap::new()));

static ENGINE_STARTED: AtomicBool = AtomicBool::new(false);
static ENGINE_WAKE: Lazy<(Mutex<()>, parking_lot::Condvar)> =
    Lazy::new(|| (Mutex::new(()), parking_lot::Condvar::new()));

/// Set by [`wake_engine`], taken by the engine before it parks: a wake that lands while a
/// pass is running is kept. GPU fan writes happen only on the engine thread, so a lost wake
/// would leave a fan pinned at a manual duty under a config that says "auto".
static ENGINE_KICK: AtomicBool = AtomicBool::new(false);

/// Wake the background fan-engine thread (e.g. after config change, dirty header,
/// passive learning toggle, or process shutdown).
pub(crate) fn wake_engine() {
    let _parked = ENGINE_WAKE.0.lock();
    ENGINE_KICK.store(true, Ordering::SeqCst);
    ENGINE_WAKE.1.notify_all();
}

/// True when the fan engine has active software control (`curve`/`manual`),
/// dirty fail-safe headers, or passive drift learning enabled. When false, the
/// engine parks on [`ENGINE_WAKE`] at 0 wakeups/sec.
fn engine_needs_ticking() -> bool {
    if !DIRTY.lock().is_empty() {
        return true;
    }
    if FAN_CONFIG
        .lock()
        .iter()
        .any(|c| c.mode == "curve" || c.mode == "manual")
    {
        return true;
    }
    // A GPU fan write that failed is tried again: with every config on "auto" the engine
    // would park with the fan still held.
    if GPU_FAN_ERROR.lock().is_some() {
        return true;
    }
    crate::fan_autotune::passive::is_active()
}

/// True while an AI calibration sweep is running; pauses the engine so it does
/// not fight the sweep's manual duty writes.
static CALIBRATING: AtomicBool = AtomicBool::new(false);
static SIDECAR_GENERATION: AtomicU64 = AtomicU64::new(0);
static INGEST_GENERATION: AtomicU64 = AtomicU64::new(u64::MAX);

/// Try to take exclusive manual control of the fans (pauses the engine).
/// Returns false if a calibration/tune already holds it.
pub(crate) fn exclusive_begin() -> bool {
    let was = CALIBRATING.swap(true, Ordering::SeqCst);
    if !was {
        crate::sidecar::refresh_interval();
        // The engine hands the GPU fans back for the tune's duration (`release_gpu_for_tune`).
        wake_engine();
    }
    !was
}

/// Whether a calibration / auto-tune currently holds fan exclusivity. The
/// self-updater refuses to install during one: the tune parks fans at a test
/// duty and only its own completion path restores them, so killing the app
/// mid-sweep leaves the hardware pinned with nobody left to reset it.
pub(crate) fn exclusive_active() -> bool {
    CALIBRATING.load(Ordering::SeqCst)
}

/// Release exclusivity and force the engine to re-apply the user's config
/// (mirrors the tail of `fan_calibrate`).
pub(crate) fn exclusive_end() {
    CALIBRATING.store(false, Ordering::SeqCst);
    crate::sidecar::refresh_interval();
    forget_board();
    CURVE_DUTY.lock().clear();
    apply_once(false);
    wake_engine();
}

/// Last duty the engine applied to a control (manual or curve), if any.
pub(crate) fn last_applied_duty(control_id: &str) -> Option<f32> {
    LAST.lock().get(control_id).map(|(_, d)| *d as f32)
}

// --- GPU fans (NVML) -------------------------------------------------------------
//
// With an NVIDIA card sensord runs `--no-gpu` (NVML already owns the driver), so it
// reports no GPU fan control. The engine drives those fans itself through NVML under
// the ids LibreHardwareMonitor used to give them, so saved configs keep working.

/// Fan index of a GPU fan control id (`/gpu-nvidia/0/control/N`, N from 1).
fn gpu_fan_index(id: &str) -> Option<u32> {
    id.strip_prefix("/gpu-nvidia/0/control/")?
        .parse::<u32>()
        .ok()?
        .checked_sub(1)
}

fn gpu_fan_id(idx: u32) -> String {
    format!("/gpu-nvidia/0/control/{}", idx + 1)
}

/// GPU core temperature at which a driven GPU fan goes to 100 % whatever its config says,
/// and the one it has to fall below before the config counts again (no flapping at the edge).
const GPU_HOT_C: f32 = 88.0;
const GPU_COOL_C: f32 = 80.0;
static GPU_HOT: AtomicBool = AtomicBool::new(false);

/// The hot guard's latch: on at [`GPU_HOT_C`], off below [`GPU_COOL_C`], unchanged between
/// them and without a reading.
fn hot_latch(was: bool, temp: Option<f32>) -> bool {
    match temp {
        Some(t) if t >= GPU_HOT_C => true,
        Some(t) if t < GPU_COOL_C => false,
        _ => was,
    }
}

/// A tune or calibration owns the board fans and pauses the engine; a tune also loads the
/// GPU. A GPU fan the engine holds at a duty would sit there, unmanaged, for its duration:
/// hand each back to the driver curve. `exclusive_end` makes the engine apply the config again.
fn release_gpu_for_tune() {
    let sidecar = controllable_ids();
    let held: Vec<(String, u32)> = LAST
        .lock()
        .iter()
        .filter(|(id, (mode, _))| (mode == "manual" || mode == "curve") && !sidecar.contains(*id))
        .filter_map(|(id, _)| gpu_fan_index(id).map(|fan| (id.clone(), fan)))
        .collect();
    for (id, fan) in held {
        match crate::gpu::set_fan_auto(fan) {
            Ok(()) => {
                LAST.lock().insert(id, ("auto".to_string(), 0));
            }
            // Still held: the engine ticks while a config is manual/curve and tries again.
            Err(e) => tracing::warn!(%id, "could not hand the GPU fan back for the tune: {e}"),
        }
    }
}

/// The engine forgets what it applied to the board headers, so the next push sends every
/// duty again (the page's "send again"). Safe on the UI thread.
pub fn forget_applied() {
    forget_board();
}

/// Drop what the engine believes it applied to BOARD headers (a new sensord process, or a
/// tune that drove them itself). GPU fans NVML drives keep their record: the driver holds
/// what we wrote, and "auto" must still know to hand a fan back.
///
/// `has_nvml` takes the NVML mutex (held through every NVML call), so it is read BEFORE
/// `LAST` is locked: the UI thread takes `LAST` and must never wait behind NVML.
fn forget_board() {
    let nvml = crate::gpu::has_nvml();
    LAST.lock()
        .retain(|id, _| nvml && gpu_fan_index(id).is_some());
}

/// Whether the fan page's config holds a GPU fan on a duty or a curve (the GPU page then
/// leaves the fans alone). By id shape only: no NVML call, safe from any thread.
pub(crate) fn drives_gpu_fans() -> bool {
    FAN_CONFIG
        .lock()
        .iter()
        .any(|c| c.mode != "auto" && gpu_fan_index(&c.control_id).is_some())
}

/// Last NVML fan write that failed, for the fan page (`None` = the last one went through).
static GPU_FAN_ERROR: Lazy<Mutex<Option<String>>> = Lazy::new(|| Mutex::new(None));

/// Headers already reported as stuck, so the log gets one line per change.
static STUCK_LOGGED: Lazy<Mutex<HashSet<String>>> = Lazy::new(|| Mutex::new(HashSet::new()));

/// Per header: consecutive snapshots in which the duty the helper holds was not the one the
/// engine recorded; and the headers this was already logged for.
static WANT_MISS: Lazy<Mutex<HashMap<String, u8>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static WANT_LOGGED: Lazy<Mutex<HashSet<String>>> = Lazy::new(|| Mutex::new(HashSet::new()));

/// The helper's running count of repair writes, and when its growth was last logged.
static REPAIRS_SEEN: Lazy<Mutex<(u64, Option<Instant>)>> = Lazy::new(|| Mutex::new((0, None)));

/// Virtual temperature sensor id synthesized from NVML when `sensord` is
/// launched with `--no-gpu` on NVIDIA systems. Saved curves referencing legacy
/// LHM `/gpu-nvidia/.../temperature/...` ids also map onto this reading.
const NVML_GPU_TEMP_ID: &str = "nvml/gpu/0/temperature/0";

fn is_legacy_nvml_gpu_temp_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    lower.starts_with("/gpu-nvidia/") && lower.contains("/temperature/")
}

fn lookup_temp(temps: &HashMap<String, f32>, src: &str) -> Option<f32> {
    temps.get(src).copied().or_else(|| {
        if is_legacy_nvml_gpu_temp_id(src) {
            temps.get(NVML_GPU_TEMP_ID).copied()
        } else {
            None
        }
    })
}

/// Zero-allocation check for whether any configured fan channel is actively
/// steered (`curve` or `manual`) or failsafe-dirty.
pub(crate) fn has_active_control() -> bool {
    !DIRTY.lock().is_empty()
        || FAN_CONFIG
            .lock()
            .iter()
            .any(|c| c.mode == "curve" || c.mode == "manual")
}

/// Snapshot / restore the engine's per-fan configuration (tune abort path).
pub(crate) fn config_snapshot() -> Vec<FanChannelConfig> {
    FAN_CONFIG.lock().clone()
}
pub(crate) fn config_restore(cfgs: Vec<FanChannelConfig>) {
    *FAN_CONFIG.lock() = cfgs;
    wake_engine();
    crate::sidecar::refresh_interval();
}

/// Latest temperature readings by sensor id (curve sources). Synthesizes the
/// virtual NVML GPU Core sensor when `sensord` runs with `--no-gpu`.
pub(crate) fn temps_by_id() -> HashMap<String, f32> {
    let mut map: HashMap<String, f32> = {
        let raw = SNAP.lock();
        let fresh = raw
            .received_at
            .map(|t| t.elapsed() <= Duration::from_secs(10))
            .unwrap_or(false);
        if !fresh {
            HashMap::new()
        } else {
            raw.temps
                .iter()
                .filter_map(|(id, _, v)| v.map(|x| (id.clone(), x)))
                .collect()
        }
    };
    let has_gpu = map
        .keys()
        .any(|id| id == NVML_GPU_TEMP_ID || is_legacy_nvml_gpu_temp_id(id));
    if !has_gpu && crate::gpu::has_nvml() {
        if let Some(t) = crate::gpu::gpu_temp_power().0 {
            map.insert(NVML_GPU_TEMP_ID.to_string(), t);
        }
    }
    map
}

/// Resolve the preferred CPU (Tctl/Tdie-ish) and GPU temperature sensor ids
/// from the live snapshot, for binding synthesized curves.
pub(crate) fn resolve_source_ids() -> (Option<String>, Option<String>) {
    let (cpu, mut gpu) = {
        let raw = SNAP.lock();
        let find = |pats: &[&str]| -> Option<String> {
            for pat in pats {
                if let Some((id, _, _)) = raw
                    .temps
                    .iter()
                    .find(|(_, name, v)| v.is_some() && name.to_lowercase().contains(pat))
                {
                    return Some(id.clone());
                }
            }
            None
        };
        let cpu = find(&["tctl", "tdie", "cpu package", "package", "cpu"]);
        let gpu = find(&["gpu core", "gpu"]);
        (cpu, gpu)
    };
    if gpu.is_none() && crate::gpu::has_nvml() && crate::gpu::gpu_temp_power().0.is_some() {
        gpu = Some(NVML_GPU_TEMP_ID.to_string());
    }
    (cpu, gpu)
}

// --- shapes sent to / received from the frontend -------------------------------

/// One controllable fan header: its control plus the best-matched RPM reading.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct FanChannel {
    pub id: String,
    pub name: String,
    pub hw: String,
    pub pct: Option<f32>,
    pub controllable: bool,
    pub rpm: Option<f32>,
    pub rpm_name: Option<String>,
    /// What the engine last applied here: "auto" | "manual" | "curve" | "failsafe".
    /// `None` = nothing sent this session, the fan runs on whatever held it before
    /// (BIOS curve, driver curve).
    pub applied: Option<String>,
    /// Duty the engine last commanded (`None` under auto or when nothing was sent).
    pub target: Option<f32>,
    /// The chip keeps reading a different duty than the one written: the board locks the
    /// header, or another fan tool rewrites it.
    pub stuck: bool,
    /// A GPU fan the driver holds at a fixed duty that this session's engine did not send:
    /// left by an earlier exit that never handed it back, or set by another tool. It does
    /// not follow temperature until released ([`gpu_fans_release`]).
    pub held: bool,
    /// A GPU fan at the manual speed the GPU page set in this session.
    pub page_held: bool,
}

/// A temperature sensor usable as a curve source.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct FanTempSource {
    pub id: String,
    pub name: String,
    pub c: Option<f32>,
}

/// Live fan state for the UI.
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct FanState {
    /// The sidecar produced fan/control data at least once.
    pub available: bool,
    /// At least one header is software-controllable on this board.
    pub supported: bool,
    pub channels: Vec<FanChannel>,
    pub temps: Vec<FanTempSource>,
    /// Control ids that can't be handed back to the BIOS until reboot (see
    /// [`DIRTY`]); CorePilot keeps them on a safe curve. Usually empty.
    pub dirty_headers: Vec<String>,
    /// The sensord helper process is alive (false = missing beside the exe, blocked, or
    /// restarting), so an empty header list can say why.
    pub helper_running: bool,
    /// Last GPU fan write NVML refused, if the latest one failed.
    pub gpu_error: Option<String>,
}

/// One point of a fan curve: at `temp_c` °C, run at `duty` %.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CurvePoint {
    pub temp_c: f32,
    pub duty: f32,
}

/// Default for the spin-up/spin-down smoothing fields: 100 = Immediate, i.e. the
/// fan reaches its curve target in a single tick. Used as the serde default so
/// configs saved/sent before these fields existed deserialize to today's exact
/// (instant) behavior.
fn default_spin_pct() -> f32 {
    100.0
}

/// Per-fan configuration pushed from the frontend.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FanChannelConfig {
    pub control_id: String,
    /// "auto" | "manual" | "curve".
    pub mode: String,
    #[serde(default)]
    pub manual_pct: f32,
    #[serde(default)]
    pub temp_source_id: Option<String>,
    #[serde(default)]
    pub curve: Vec<CurvePoint>,
    /// Minimum duty floor (a fan is never driven below this).
    #[serde(default)]
    pub min_duty: f32,
    /// Curve-mode ramp-UP smoothing, 0 (Smooth) .. 100 (Immediate). Caps how far
    /// the applied duty may rise toward the curve target each tick. Only used in
    /// curve mode; ignored by manual/auto.
    #[serde(default = "default_spin_pct")]
    pub spin_up_pct: f32,
    /// Curve-mode ramp-DOWN smoothing, 0 (Smooth) .. 100 (Immediate). Caps how far
    /// the applied duty may fall toward the curve target each tick.
    #[serde(default = "default_spin_pct")]
    pub spin_down_pct: f32,
    /// Optional SECOND temperature source (e.g. GPU core) for dual-source curves.
    /// The applied duty is max(curve@source, curve2@source2). Defaults keep old
    /// configs byte-identical in behavior.
    #[serde(default)]
    pub temp_source_id2: Option<String>,
    #[serde(default)]
    pub curve2: Vec<CurvePoint>,
}

// --- wiring from crate::sidecar (the sidecar owner) ----------------------------

/// The sidecar process exited. Clear the snapshot (the UI shows fans as
/// unavailable rather than stale values). `clean` = it ran its own fan reset on
/// the way out; otherwise every header we were driving is now [`DIRTY`].
pub(crate) fn sidecar_gone(clean: bool) {
    *SNAP.lock() = Raw::default();
    STUCK_LOGGED.lock().clear();
    WANT_MISS.lock().clear();
    *REPAIRS_SEEN.lock() = (0, None);
    SIDECAR_GENERATION.fetch_add(1, Ordering::SeqCst);
    if !clean {
        // GPU fans are NVML's, not this process's: they are never "dirty".
        let nvml = crate::gpu::has_nvml();
        let driven: Vec<String> = LAST
            .lock()
            .iter()
            .filter(|(id, (mode, _))| mode != "auto" && !(nvml && gpu_fan_index(id).is_some()))
            .map(|(id, _)| id.clone())
            .collect();
        if !driven.is_empty() {
            tracing::warn!(
                ?driven,
                "sensord died without its fan reset; headers kept on a fail-safe curve until reboot"
            );
            DIRTY.lock().extend(driven);
            wake_engine();
        }
    }
}

/// App exit: dirty headers can't be returned to the BIOS, and `autoall` (or
/// sensord's own EOF reset) would put back the PINNED state the new process
/// saved as "default". Park them at 100 % and make sensord forget them so they
/// stay there, safe, until reboot.
pub(crate) fn park_dirty_for_exit() {
    for id in DIRTY.lock().iter() {
        if send_set(id, 100.0) {
            let _ = send(&format!("forget {id}"));
        }
    }
    wake_engine();
}

/// Update the snapshot from one sidecar line (parsed once by `crate::sidecar`).
/// Lines without fan arrays are ignored; CPU/GPU fields are `sensors`' business.
pub(crate) fn ingest(json: &serde_json::Value) {

    let num = |v: &serde_json::Value, key: &str| -> Option<f32> {
        let n = v.get(key)?;
        if n.is_null() {
            return None;
        }
        let f = n.as_f64()?;
        if f.is_finite() {
            Some(f as f32)
        } else {
            None
        }
    };
    let text = |v: &serde_json::Value, key: &str| -> String {
        v.get(key)
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string()
    };

    let mut raw = Raw {
        received_at: Some(Instant::now()),
        ..Default::default()
    };

    if let Some(arr) = json.get("fans").and_then(|v| v.as_array()) {
        for f in arr {
            raw.fans
                .push((text(f, "id"), text(f, "name"), num(f, "rpm")));
        }
    }
    if let Some(arr) = json.get("temps").and_then(|v| v.as_array()) {
        for t in arr {
            raw.temps
                .push((text(t, "id"), text(t, "name"), num(t, "c")));
        }
    }
    if let Some(arr) = json.get("controls").and_then(|v| v.as_array()) {
        for c in arr {
            let controllable = c
                .get("controllable")
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            let id = text(c, "id");
            raw.follow_known |= c.get("stuck").is_some();
            let stuck = c.get("stuck").and_then(|x| x.as_bool()).unwrap_or(false);
            raw.follow.insert(id.clone(), (num(c, "want"), stuck));
            raw.controls.push((
                id,
                text(c, "name"),
                num(c, "pct"),
                controllable,
                text(c, "hw"),
            ));
        }
    }
    note_stuck(&raw);
    if let Some(total) = json.get("repairs").and_then(|v| v.as_u64()) {
        note_repairs(total);
    }

    // Only treat as a fan-bearing line if any of the arrays were present.
    raw.got_any =
        json.get("fans").is_some() || json.get("controls").is_some() || json.get("temps").is_some();

    if raw.got_any {
        let generation = SIDECAR_GENERATION.load(Ordering::SeqCst);
        let first_of_gen = INGEST_GENERATION.swap(generation, Ordering::SeqCst) != generation;
        if first_of_gen {
            forget_board();
            CURVE_DUTY.lock().clear();
        }
        let resend = !first_of_gen && reconcile_with_helper(&raw);
        *SNAP.lock() = raw;
        if first_of_gen || resend {
            wake_engine();
        }
    }
}

/// Does the duty the helper holds (`want`) match what the engine recorded (`mode`, `duty`)?
/// One point of slack: the command's `{:.0}` and the record's `.round()` break ties differently.
fn helper_agrees(mode: &str, duty: i32, want: Option<f32>) -> bool {
    match (mode, want) {
        ("auto", held) => held.is_none(),
        (_, Some(held)) => (held - duty as f32).abs() <= 1.0,
        (_, None) => false,
    }
}

/// The engine sends a duty once and then only on change, so a command the helper never
/// acted on (it was mid-reopen, the line was lost) would stay wrong for good. When the
/// helper has held something else for two snapshots in a row, forget the record: the next
/// pass sends it again. `true` = something was forgotten.
fn reconcile_with_helper(raw: &Raw) -> bool {
    // A tune writes duties of its own that the record does not follow.
    if !raw.follow_known || CALIBRATING.load(Ordering::SeqCst) {
        return false;
    }
    let mut last = LAST.lock();
    let mut miss = WANT_MISS.lock();
    let mut forgot = false;
    for (id, _, _, controllable, _) in &raw.controls {
        let Some((mode, duty)) = last.get(id).filter(|_| *controllable).cloned() else {
            miss.remove(id);
            continue;
        };
        let want = raw.follow.get(id).and_then(|f| f.0);
        if helper_agrees(&mode, duty, want) {
            miss.remove(id);
            continue;
        }
        let count = miss.entry(id.clone()).or_insert(0);
        *count += 1;
        if *count >= 2 {
            miss.remove(id);
            last.remove(id);
            forgot = true;
            if WANT_LOGGED.lock().insert(id.clone()) {
                tracing::warn!(
                    %id, %mode, duty, ?want,
                    "the fan helper holds another duty than the engine sent; sending again"
                );
            }
        }
    }
    forgot
}

/// How often the helper had to write a duty again because the board was not showing it:
/// logged when it grows, at most once a minute.
fn note_repairs(total: u64) {
    let mut seen = REPAIRS_SEEN.lock();
    if total < seen.0 {
        *seen = (total, seen.1);
    } else if total > seen.0 && seen.1.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
        tracing::warn!(
            total,
            new = total - seen.0,
            "sensord wrote fan duties again because the board did not show them"
        );
        *seen = (total, Some(Instant::now()));
    }
}

/// One log line when a header stops taking our duty, one when it takes it again: the
/// only trace of "the fans do not respond" that reaches the on-disk (warn) log.
fn note_stuck(raw: &Raw) {
    let mut logged = STUCK_LOGGED.lock();
    for (id, name, readback, _, _) in &raw.controls {
        let (want, stuck) = raw.follow.get(id).copied().unwrap_or((None, false));
        if stuck && logged.insert(id.clone()) {
            tracing::warn!(
                %id, %name, ?want, ?readback,
                "fan header does not take the duty written to it (board lock, or another fan tool rewrites it)"
            );
        } else if !stuck && logged.remove(id) {
            tracing::warn!(%id, %name, ?want, ?readback, "fan header takes its duty again");
        }
    }
}

// --- command transport ---------------------------------------------------------

/// Maximum length of a control id we will forward to the sidecar. LHM
/// identifiers are short paths; anything longer is almost certainly malformed.
const MAX_CONTROL_ID_LEN: usize = 256;

/// Whether a control id is safe to forward to the sidecar as a stdin text line.
///
/// The sidecar parses commands as space-delimited tokens terminated by a
/// newline, so an id containing whitespace, control characters (`\r`, `\n`, …),
/// or any byte outside the LHM identifier alphabet (`[A-Za-z0-9/_.:-]`) could
/// split into extra tokens / inject additional sidecar commands. Reject those.
fn is_valid_control_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_CONTROL_ID_LEN {
        return false;
    }
    id.chars()
        .all(|c| matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '/' | '_' | '.' | ':' | '-'))
}

/// Queue a raw line for the sidecar stdin (backwards-compatible delegate to
/// [`crate::sidecar::send`]). Never blocks.
pub fn send_command(cmd: &str) -> bool {
    crate::sidecar::send(cmd)
}

fn send(cmd: &str) -> bool {
    crate::sidecar::send(cmd)
}

pub(crate) fn send_set(id: &str, pct: f32) -> bool {
    // Never forward an id that could inject extra tokens/commands into the
    // sidecar's line-oriented stdin protocol.
    if !is_valid_control_id(id) {
        return false;
    }
    send(&format!("set {id} {:.0}", pct.clamp(0.0, 100.0)))
}

fn send_auto(id: &str) -> bool {
    if !is_valid_control_id(id) {
        return false;
    }
    send(&format!("auto {id}"))
}

// --- curve math ----------------------------------------------------------------

/// Linear interpolation of a temperature→duty curve. Points are sorted by
/// temperature; below the first point clamps to its duty, above the last clamps
/// to its duty. Returns 0 for an empty curve. Crate-visible: the auto-tune
/// validation drive reuses the exact engine interpolation.
pub(crate) fn interp(curve: &[CurvePoint], temp: f32) -> f32 {
    if curve.is_empty() {
        return 0.0;
    }
    let mut pts: Vec<&CurvePoint> = curve.iter().collect();
    pts.sort_by(|a, b| {
        a.temp_c
            .partial_cmp(&b.temp_c)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    if temp <= pts[0].temp_c {
        return pts[0].duty;
    }
    let last = pts[pts.len() - 1];
    if temp >= last.temp_c {
        return last.duty;
    }
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if temp >= a.temp_c && temp <= b.temp_c {
            let span = b.temp_c - a.temp_c;
            if span <= f32::EPSILON {
                return b.duty;
            }
            let f = (temp - a.temp_c) / span;
            return a.duty + f * (b.duty - a.duty);
        }
    }
    last.duty
}

/// Curve-mode duty target: primary curve at `t1`, optionally raised by the
/// secondary curve at `t2` (dual-source, e.g. case fans assisting the GPU).
/// A missing secondary reading silently degrades to the primary alone — a
/// sleeping/removed GPU must never destabilize a case fan.
fn combined_target(c: &FanChannelConfig, t1: f32, t2: Option<f32>) -> f32 {
    let base = interp(&c.curve, t1);
    match (c.curve2.is_empty(), t2) {
        (false, Some(t)) => base.max(interp(&c.curve2, t)),
        _ => base,
    }
}

// --- curve ramp smoothing -------------------------------------------------------

/// Smallest per-tick duty step at the "Smooth" extreme (spinPct = 0), in duty %.
/// Must be > 0 so even fully-smooth still creeps toward the target instead of
/// freezing; ~1%/tick at the ~2 s tick means a full 0→100 swing eases over ~3 min.
const MIN_RAMP_STEP: f32 = 1.0;

/// Max per-tick duty step for a given smoothing percentage. `spin_pct` is clamped
/// to [0,100]; the step grows linearly from [`MIN_RAMP_STEP`] (Smooth) to 100 — a
/// full-range jump — at 100 (Immediate). Because the step reaches the entire 0–100
/// duty range at 100, the applied duty always reaches the target in one tick there,
/// preserving the pre-smoothing (instant) behavior exactly.
fn max_ramp_step(spin_pct: f32) -> f32 {
    let p = spin_pct.clamp(0.0, 100.0) / 100.0;
    MIN_RAMP_STEP + p * (100.0 - MIN_RAMP_STEP)
}

/// Move `current` toward `target` by at most the step implied by the smoothing
/// percentages: `spin_up_pct` governs rising (target above current), `spin_down_pct`
/// governs falling. At 100 the step spans the full range, so the result is exactly
/// `target` (instant) — identical to today's behavior. Lower values cap the step so
/// the duty eases over several ticks.
fn ramp_toward(current: f32, target: f32, spin_up_pct: f32, spin_down_pct: f32) -> f32 {
    let delta = target - current;
    if delta == 0.0 {
        return target;
    }
    let step = if delta > 0.0 {
        max_ramp_step(spin_up_pct)
    } else {
        max_ramp_step(spin_down_pct)
    };
    if delta.abs() <= step {
        target
    } else if delta > 0.0 {
        current + step
    } else {
        current - step
    }
}

// --- engine --------------------------------------------------------------------

/// One pass: turn each configured fan's mode into a command: sensord for a board header,
/// NVML for a GPU fan. `gpu` = this is the engine thread and may talk to NVML; the callers
/// on the UI thread pass `false` and wake the engine, which does the GPU part.
fn apply_once(gpu: bool) {
    // An AI calibration sweep is driving the fans directly — don't fight it.
    if CALIBRATING.load(Ordering::SeqCst) {
        if gpu {
            release_gpu_for_tune();
        }
        return;
    }
    // Zero-allocation fast path when nothing is configured, dirty, or still held from a
    // config that is gone (handed back below).
    let has_cfg = !FAN_CONFIG.lock().is_empty();
    let has_dirty = !DIRTY.lock().is_empty();
    let has_held = LAST
        .lock()
        .values()
        .any(|(mode, _)| mode == "manual" || mode == "curve");
    if !has_cfg && !has_dirty && !has_held {
        return;
    }
    // Only headers the current snapshot reports as controllable (configs pushed
    // before the sidecar was up are kept, never sent to an unknown id).
    let controllable = controllable_ids();
    let gpu_fans = if gpu && crate::gpu::has_nvml() {
        crate::gpu::fan_count()
    } else {
        0
    };
    // Index of a GPU fan this pass drives through NVML (never an id sensord itself reports).
    let nvml_fan = |id: &str| -> Option<u32> {
        if controllable.contains(id) {
            return None;
        }
        gpu_fan_index(id).filter(|&i| i < gpu_fans)
    };
    let all_cfgs: Vec<FanChannelConfig> = FAN_CONFIG.lock().clone();
    let cfgs: Vec<&FanChannelConfig> = all_cfgs
        .iter()
        .filter(|c| controllable.contains(&c.control_id) || nvml_fan(&c.control_id).is_some())
        .collect();
    let dirty = DIRTY.lock().clone();
    if cfgs.is_empty() && dirty.is_empty() && !has_held {
        return;
    }

    // Snapshot temps by id for curve sources.
    let temps: HashMap<String, f32> = temps_by_id();
    let failsafe = failsafe_duty(&temps);
    // Only the engine's own passes move the latch (they are the ones that drive GPU fans).
    let gpu_hot = gpu && {
        let hot = hot_latch(
            GPU_HOT.load(Ordering::Relaxed),
            temps.get(NVML_GPU_TEMP_ID).copied(),
        );
        GPU_HOT.store(hot, Ordering::Relaxed);
        hot
    };

    // GPU writes wait until the locks below are released (an NVML call can take tens of
    // ms, and the UI thread takes the same locks): (id, fan, duty or None = driver curve,
    // what LAST held before, to put back if the write fails).
    type GpuOp = (String, u32, Option<f32>, Option<(String, i32)>);
    let gpu_ops: std::cell::RefCell<Vec<GpuOp>> = std::cell::RefCell::new(Vec::new());

    let mut last = LAST.lock();
    let mut curve_duty = CURVE_DUTY.lock();
    // Send one duty (`None` = hand the fan back). `false` = not sent, try again next pass.
    let write = |id: &str, duty: Option<f32>, before: Option<&(String, i32)>| -> bool {
        match (nvml_fan(id), duty) {
            (Some(fan), _) => {
                gpu_ops
                    .borrow_mut()
                    .push((id.to_string(), fan, duty, before.cloned()));
                true
            }
            (None, Some(pct)) => send_set(id, pct),
            (None, None) => send_auto(id),
        }
    };
    // A dirty header with no config of its own still needs managing.
    for id in dirty
        .iter()
        .filter(|id| !cfgs.iter().any(|c| &c.control_id == *id))
    {
        drive_failsafe(id, failsafe, &mut last);
    }
    for &c in &cfgs {
        let on_gpu = nvml_fan(&c.control_id).is_some();
        let before = last.get(&c.control_id).cloned();
        let floor = if on_gpu {
            c.min_duty.clamp(crate::gpu::FAN_SPEED_FLOOR as f32, 100.0)
        } else {
            c.min_duty.clamp(0.0, 100.0)
        };
        // A GPU fan the engine never drove, while the GPU page holds a manual speed of its
        // own: "auto" here records that and writes nothing. Without such a setting "auto"
        // hands the fan back once, which also frees a duty an earlier session left pinned.
        let leave_gpu_alone = on_gpu && before.is_none() && crate::gpu::page_holds_fans();
        match c.mode.as_str() {
            "manual" => {
                let target = if on_gpu && gpu_hot {
                    100.0
                } else {
                    c.manual_pct.clamp(floor, 100.0)
                };
                // Sent once, then on change: the helper (and NVML) keep the duty they were
                // given, the helper writes it again by itself when the board loses it, and
                // `reconcile_with_helper` catches a command it never acted on.
                let held = before
                    .as_ref()
                    .is_some_and(|(m, d)| m == "manual" && *d == target.round() as i32);
                if held {
                    continue;
                }
                if !write(&c.control_id, Some(target), before.as_ref()) {
                    continue;
                }
                last.insert(
                    c.control_id.clone(),
                    ("manual".to_string(), target.round() as i32),
                );
                // Leaving curve mode: drop the smoothed state so a later return to
                // curve re-seeds from the fan's live position, not a stale value.
                curve_duty.remove(&c.control_id);
            }
            "curve" => {
                // Fail safe: if the curve's temperature source is unconfigured,
                // unknown, or has no current reading, we cannot compute a duty.
                // Leaving the header at its last software duty could pin a fan
                // low while temps climb, so hand the header back to the BIOS
                // (auto) — or run hot-safe if the header is dirty.
                let reading = c
                    .temp_source_id
                    .as_deref()
                    .and_then(|src| lookup_temp(&temps, src));
                let Some(t) = reading else {
                    curve_duty.remove(&c.control_id);
                    if dirty.contains(&c.control_id) {
                        // No BIOS to fall back to: run hot-safe instead.
                        let peak = c.curve.iter().map(|p| p.duty).fold(failsafe, f32::max);
                        drive_failsafe(&c.control_id, peak.clamp(floor, 100.0), &mut last);
                        continue;
                    }
                    let already_auto = before.as_ref().is_some_and(|(m, _)| m == "auto");
                    if !already_auto {
                        if !leave_gpu_alone && !write(&c.control_id, None, before.as_ref()) {
                            continue;
                        }
                        last.insert(c.control_id.clone(), ("auto".to_string(), 0));
                    }
                    continue;
                };
                let t2 = c
                    .temp_source_id2
                    .as_deref()
                    .and_then(|src| lookup_temp(&temps, src));
                let target = combined_target(c, t, t2).clamp(floor, 100.0);
                // Smooth the approach to the target. Seed the per-channel applied
                // duty on first entry (or after a mode change away from curve)
                // from the last known curve duty, else straight to the target so
                // the very first apply isn't a forced ramp from 0.
                let prev_curve = last
                    .get(&c.control_id)
                    .map(|(m, _)| m == "curve")
                    .unwrap_or(false);
                let current = match curve_duty.get(&c.control_id) {
                    Some(&v) if prev_curve => v,
                    _ => target,
                };
                // Always re-clamp the smoothed value to the floor so the minimum-duty
                // guarantee holds even mid-ramp.
                let next = if on_gpu && gpu_hot {
                    100.0
                } else {
                    ramp_toward(current, target, c.spin_up_pct, c.spin_down_pct).clamp(floor, 100.0)
                };
                curve_duty.insert(c.control_id.clone(), next);

                let di = next.round() as i32;
                let changed = match last.get(&c.control_id) {
                    // Hysteresis: only re-issue when mode changed or duty moved >=2%…
                    Some((mode, prev)) => mode != "curve" || (di - prev).abs() >= 2,
                    None => true,
                };
                // …but while a ramp is still in progress (smoothed value hasn't yet
                // reached the target) keep issuing each tick so sub-2% steps aren't
                // swallowed by the hysteresis and the fan actually eases.
                let ramping = (next - target).abs() > f32::EPSILON;
                // A slow ramp moves by less than a point per tick: NVML takes whole points,
                // so the same one is not written twice.
                let same_point = before
                    .as_ref()
                    .is_some_and(|(m, d)| m == "curve" && *d == di);
                if (changed || ramping) && !(on_gpu && same_point) {
                    if !write(&c.control_id, Some(next), before.as_ref()) {
                        continue;
                    }
                    last.insert(c.control_id.clone(), ("curve".to_string(), di));
                }
            }
            _ if dirty.contains(&c.control_id) => {
                curve_duty.remove(&c.control_id);
                drive_failsafe(&c.control_id, failsafe.max(floor), &mut last);
            }
            _ => {
                // auto: hand back to BIOS, but only once per transition.
                let already_auto = before.as_ref().is_some_and(|(m, _)| m == "auto");
                curve_duty.remove(&c.control_id);
                if !already_auto {
                    if !leave_gpu_alone && !write(&c.control_id, None, before.as_ref()) {
                        continue;
                    }
                    last.insert(c.control_id.clone(), ("auto".to_string(), 0));
                }
            }
        }
    }
    // A fan the engine still holds whose config is gone (a loaded profile without it, a
    // cleared map) is "auto": hand it back instead of leaving it at its last duty under a
    // row that reads AUTO. A GPU fan waits for an engine pass (`nvml_fan` is `None` here
    // on the UI thread).
    let orphans: Vec<String> = last
        .iter()
        .filter(|(id, (mode, _))| {
            (mode == "manual" || mode == "curve")
                && !all_cfgs.iter().any(|c| &c.control_id == *id)
                && !dirty.contains(*id)
                && (controllable.contains(*id) || nvml_fan(id).is_some())
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in orphans {
        let before = last.get(&id).cloned();
        if write(&id, None, before.as_ref()) {
            last.insert(id.clone(), ("auto".to_string(), 0));
            curve_duty.remove(&id);
        }
    }
    drop(last);
    drop(curve_duty);

    let ops = gpu_ops.into_inner();
    // Only the engine's pass has GPU work (and with none left, nothing is failing any more).
    // Exit hands the GPU fans back (`gpu::restore_auto_fan_on_exit`): no write after it.
    if !gpu || crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
        return;
    }
    let mut failed: Option<String> = None;
    for (id, fan, duty, before) in ops {
        let res = match duty {
            Some(pct) => crate::gpu::set_fan(fan, pct),
            None => crate::gpu::set_fan_auto(fan),
        };
        if let Err(e) = res {
            // Not applied: put the record back so the next pass writes it again.
            let mut last = LAST.lock();
            match before {
                Some(prev) => last.insert(id.clone(), prev),
                None => last.remove(&id),
            };
            failed.get_or_insert(format!("{id}: {e}"));
        }
    }
    // One slot for the pass, logged when it changes: a second fan's success must not hide
    // the first one's failure, nor log it again every two seconds.
    let mut shown = GPU_FAN_ERROR.lock();
    if *shown != failed {
        if let Some(e) = &failed {
            tracing::warn!("GPU fan write failed: {e}");
        }
        *shown = failed;
    }
}

/// Duty for a dirty header with no usable curve: [`FAILSAFE_CURVE`] at the CPU
/// temperature, 100 % when there is no reading.
fn failsafe_duty(temps: &HashMap<String, f32>) -> f32 {
    resolve_source_ids()
        .0
        .and_then(|id| temps.get(&id).copied())
        .map_or(100.0, |t| interp(&FAILSAFE_CURVE, t))
}

/// Drive `id` at `duty`, re-sending only when it moved ≥2 % (same hysteresis as
/// the curve path).
fn drive_failsafe(id: &str, duty: f32, last: &mut HashMap<String, (String, i32)>) {
    let di = duty.round() as i32;
    let unchanged = last
        .get(id)
        .is_some_and(|(mode, prev)| mode == "failsafe" && (di - prev).abs() < 2);
    if !unchanged && send_set(id, duty) {
        last.insert(id.to_string(), ("failsafe".to_string(), di));
    }
}

/// Start the background fan engine (idempotent). Applies the active config every
/// ~2 s. Does nothing meaningful until the frontend pushes a config.
pub fn start_engine() {
    if ENGINE_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("fan-engine".into())
        .spawn(|| {
            // Make sure the LHM sidecar is running so fan/temp data flows even if the user opens
            // the Fan page before ever visiting Monitor (which is the only other thing that
            // spawns the sidecar). On this thread: its CreateProcess can take hundreds of ms
            // under AV, and `start_engine` runs before the first window.
            crate::sidecar::ensure();
            engine_loop();
        })
        .ok();
}

fn engine_loop() {
    loop {
        if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
            break;
        }
        {
            let _span = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Fan);
            apply_once(true);
            crate::fan_autotune::passive::tick();
        }
        let (lock, cv) = &*ENGINE_WAKE;
        let mut guard = lock.lock();
        if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
            break;
        }
        // A wake that arrived during the pass above: run again instead of parking.
        if ENGINE_KICK.swap(false, Ordering::SeqCst) {
            continue;
        }
        if engine_needs_ticking() {
            cv.wait_for(&mut guard, Duration::from_millis(2000));
        } else {
            // Idle (all auto / no configs / no dirty headers / passive off):
            // park cleanly at 0 wakeups/sec until config or shutdown wakes us.
            cv.wait(&mut guard);
        }
    }
}

// --- snapshot → UI state -------------------------------------------------------

/// Split an LHM sensor identifier into (hardware-prefix, channel-index) around the
/// given segment, e.g. `/lpc/nct6701d/0/control/1` with `"/control/"` →
/// (`/lpc/nct6701d/0`, `1`). Used to pair a Control with its Fan RPM sensor on the
/// SAME chip (matching prefix + index) — never across hardware (a GPU control must
/// not borrow the motherboard's Fan #2 RPM).
fn split_id<'a>(id: &'a str, seg: &str) -> Option<(&'a str, &'a str)> {
    let pos = id.find(seg)?;
    Some((&id[..pos], &id[pos + seg.len()..]))
}

fn build_state() -> FanState {
    let raw = SNAP.lock().clone();
    let fresh = raw
        .received_at
        .map(|t| t.elapsed() <= Duration::from_secs(10))
        .unwrap_or(false);

    let mut temps: Vec<FanTempSource> = raw
        .temps
        .iter()
        .map(|(id, name, c)| FanTempSource {
            id: id.clone(),
            name: name.clone(),
            c: if fresh { *c } else { None },
        })
        .collect();
    // Synthesize a virtual NVML GPU Core temp source when `sensord` runs with
    // `--no-gpu` on NVIDIA systems so users can bind GPU/dual-source fan curves.
    let has_gpu_temp = temps.iter().any(|t| {
        t.id == NVML_GPU_TEMP_ID
            || is_legacy_nvml_gpu_temp_id(&t.id)
            || t.name.to_ascii_lowercase().contains("gpu")
    });
    if !has_gpu_temp && crate::gpu::has_nvml() {
        temps.push(FanTempSource {
            id: NVML_GPU_TEMP_ID.to_string(),
            name: "GPU Core".to_string(),
            c: crate::gpu::gpu_temp_power().0,
        });
    }

    let last = LAST.lock().clone();
    let applied = |id: &str| last.get(id).map(|(mode, _)| mode.clone());
    let target = |id: &str| {
        last.get(id)
            .filter(|(mode, _)| mode != "auto")
            .map(|(_, duty)| *duty as f32)
    };

    let mut channels: Vec<FanChannel> = Vec::with_capacity(raw.controls.len() + 2);
    let mut supported = false;
    for (id, name, pct, controllable, hw) in raw.controls.iter() {
        if *controllable {
            supported = true;
        }
        // Pair to the RPM sensor on the SAME chip: same identifier prefix AND same
        // channel index (control/N ↔ fan/N). This keeps GPU controls paired with
        // GPU fans and motherboard controls with motherboard fans — never crossed.
        let paired = split_id(id, "/control/").and_then(|(cprefix, cidx)| {
            raw.fans.iter().find(|(fid, _, _)| {
                matches!(split_id(fid, "/fan/"), Some((fprefix, fidx)) if fprefix == cprefix && fidx == cidx)
            })
        });
        let (rpm, rpm_name) = match paired {
            Some((_, fname, frpm)) => (*frpm, Some(fname.clone())),
            None => (None, None),
        };
        channels.push(FanChannel {
            id: id.clone(),
            name: name.clone(),
            hw: hw.clone(),
            pct: if fresh { *pct } else { None },
            controllable: *controllable,
            rpm: if fresh { rpm } else { None },
            rpm_name,
            applied: applied(id),
            target: target(id),
            stuck: fresh && raw.follow.get(id).is_some_and(|f| f.1),
            held: false,
            page_held: false,
        });
    }
    // The GPU's own fans, read and driven through NVML when sensord leaves the GPU alone.
    if crate::gpu::has_nvml() && !channels.iter().any(|c| gpu_fan_index(&c.id).is_some()) {
        let page = crate::gpu::page_holds_fans();
        for (i, fan) in crate::gpu::fan_readings().into_iter().enumerate() {
            let id = gpu_fan_id(i as u32);
            let ours = matches!(applied(&id).as_deref(), Some("manual" | "curve"));
            channels.push(FanChannel {
                name: format!("GPU Fan {}", i + 1),
                hw: "GPU".to_string(),
                pct: fan.pct,
                controllable: true,
                rpm: fan.rpm,
                rpm_name: None,
                applied: applied(&id),
                target: target(&id),
                stuck: false,
                held: fan.manual && !ours && !page,
                page_held: fan.manual && !ours && page,
                id,
            });
        }
    }

    let mut dirty_headers: Vec<String> = DIRTY.lock().iter().cloned().collect();
    dirty_headers.sort();
    FanState {
        available: raw.got_any,
        supported,
        channels,
        temps,
        dirty_headers,
        helper_running: crate::sidecar::pid().is_some(),
        gpu_error: GPU_FAN_ERROR.lock().clone(),
    }
}

// --- Public Fan API ------------------------------------------------------------

/// Live fan headers + temperature sources for the Fan Control page.
pub async fn fan_info() -> FanState {
    crate::win_util::run_blocking_default("fan_info", || {
        crate::sidecar::ensure();
        build_state()
    })
    .await
}

/// Hand every GPU fan back to the driver's own curve now, whoever pinned it.
pub async fn gpu_fans_release() -> Result<(), String> {
    crate::win_util::run_blocking_err("gpu_fans_release", || {
        for fan in 0..crate::gpu::fan_count() {
            crate::gpu::set_fan_auto(fan)?;
            LAST.lock()
                .insert(gpu_fan_id(fan), ("auto".to_string(), 0));
        }
        crate::gpu::note_fans_released();
        Ok(())
    })
    .await
}

/// Maximum number of points we accept in a single fan curve.
const MAX_CURVE_POINTS: usize = 24;
/// Highest temperature (°C) a curve point may reference.
const MAX_CURVE_TEMP_C: f32 = 120.0;

/// Sanitize one config coming over IPC: bound the mode, clamp the duties, and
/// cap/clamp the curve. Returns `None` if the mode is not recognized.
fn sanitize_config(c: &FanChannelConfig) -> Option<FanChannelConfig> {
    // Mode allow-list: anything else is dropped rather than silently treated as
    // a fail-safe (the engine only ever knows these three).
    let mode = match c.mode.as_str() {
        "auto" => "auto",
        "manual" => "manual",
        "curve" => "curve",
        _ => return None,
    };

    // Bound the curve: cap the point count, clamp each point's temperature and
    // duty into a sane physical range so interpolation can never be driven by
    // out-of-range / non-finite values from the frontend.
    let curve: Vec<CurvePoint> = c
        .curve
        .iter()
        .take(MAX_CURVE_POINTS)
        .map(|p| CurvePoint {
            temp_c: clamp_finite(p.temp_c, 0.0, MAX_CURVE_TEMP_C),
            duty: clamp_finite(p.duty, 0.0, 100.0),
        })
        .collect();

    // The secondary (GPU-assist) curve gets the same bounds as the primary.
    let curve2: Vec<CurvePoint> = c
        .curve2
        .iter()
        .take(MAX_CURVE_POINTS)
        .map(|p| CurvePoint {
            temp_c: clamp_finite(p.temp_c, 0.0, MAX_CURVE_TEMP_C),
            duty: clamp_finite(p.duty, 0.0, 100.0),
        })
        .collect();

    Some(FanChannelConfig {
        control_id: c.control_id.clone(),
        mode: mode.to_string(),
        manual_pct: clamp_finite(c.manual_pct, 0.0, 100.0),
        temp_source_id: c.temp_source_id.clone(),
        curve,
        min_duty: clamp_finite(c.min_duty, 0.0, 100.0),
        // Smoothing percentages: clamp to [0,100] (NaN → 0 = fully Smooth, which
        // still creeps via MIN_RAMP_STEP and so can never freeze a fan). Missing
        // fields are defaulted to 100 = Immediate by serde before we get here.
        spin_up_pct: clamp_finite(c.spin_up_pct, 0.0, 100.0),
        spin_down_pct: clamp_finite(c.spin_down_pct, 0.0, 100.0),
        temp_source_id2: c.temp_source_id2.clone(),
        curve2,
    })
}

/// Clamp into `[lo, hi]`, mapping NaN to `lo` (never trust a non-finite value
/// from IPC to reach hardware).
fn clamp_finite(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_nan() {
        lo
    } else {
        v.clamp(lo, hi)
    }
}

/// The set of control ids that are currently software-controllable, taken from
/// the latest sidecar snapshot. A config whose `control_id` is not in this set
/// is dropped — IPC may not name an unknown or non-controllable header.
pub(crate) fn controllable_ids() -> std::collections::HashSet<String> {
    SNAP.lock()
        .controls
        .iter()
        .filter(|(_, _, _, controllable, _)| *controllable)
        .map(|(id, _, _, _, _)| id.clone())
        .collect()
}

/// Replace the engine's per-fan configuration. Applied immediately and then on
/// each engine tick. A fan the engine holds whose config is no longer in the list
/// (an empty list included) counts as `auto` and is handed back.
///
/// Every config is validated against the live hardware before it can drive a
/// fan: only currently-controllable control ids are accepted, modes are
/// restricted to `auto`/`manual`/`curve`, and all duties/curve points are
/// clamped to physical ranges. Anything that fails validation is dropped.
pub fn fan_set_config(configs: Vec<FanChannelConfig>) -> crate::error::CoreResult<()> {
    let received = configs.len();

    // An empty push is a legitimate "stop managing" signal: clear the config; the
    // engine pass this wakes hands back whatever it was still holding.
    if received == 0 {
        *FAN_CONFIG.lock() = Vec::new();
        wake_engine();
        crate::sidecar::refresh_interval();
        return Ok(());
    }

    // Before the sidecar's first snapshot nothing is controllable yet: that's
    // startup order (the UI pushes at launch), not a bad config, and rejecting it
    // left the curves unapplied until the user next edited a fan. Keep the
    // sanitized configs; apply_once re-checks ids against every snapshot.
    let ready = SNAP.lock().got_any;
    let controllable = controllable_ids();

    let validated: Vec<FanChannelConfig> = configs
        .iter()
        .filter(|c| is_valid_control_id(&c.control_id))
        // A GPU fan id passes by its shape: the engine checks it against the card, on its
        // own thread (this one is the UI's and must not wait for NVML).
        .filter(|c| {
            !ready || controllable.contains(&c.control_id) || gpu_fan_index(&c.control_id).is_some()
        })
        .filter_map(sanitize_config)
        .collect();

    if validated.is_empty() {
        return Err(crate::error::CoreError::from(format!(
            "no valid fan configurations: all {received} dropped (unknown/non-controllable control id, unsupported mode, or no controllable fan headers detected yet)"
        )));
    }

    *FAN_CONFIG.lock() = validated;
    // The engine pass this wakes applies it within milliseconds on its own thread. This one is
    // the UI's (a curve drag calls in per step) and a pass waits on the sidecar's locks; it
    // applies here only while there is no engine yet.
    if !ENGINE_STARTED.load(Ordering::SeqCst) {
        apply_once(false);
    }
    wake_engine();
    crate::sidecar::refresh_interval();
    Ok(())
}

// --- AI calibration (per-fan PWM↔RPM sweep) ------------------------------------
//
// The CorePilot equivalent of FanXpert's "AI Tuning": for each controllable
// header, step the PWM duty across its range, let the fan settle, and record the
// resulting RPM. From that we derive the lowest duty the fan reliably spins at
// (its quietest stable speed), its max RPM, and the duty beyond which RPM no
// longer climbs — enough for the UI to build a no-stall curve tailored per fan.
// Implementation is our own (no third-party fan-control code).

/// One measured (duty %, RPM) sample from a calibration sweep.
/// Round-trips over IPC (auto-tune results store + re-ingest calibrations).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CalibPoint {
    pub duty: f32,
    pub rpm: f32,
}

/// The result of calibrating one fan header.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FanCalibration {
    pub control_id: String,
    pub name: String,
    /// Lowest duty at which the fan reliably spins (its quietest stable speed).
    pub min_start_duty: f32,
    pub max_rpm: f32,
    /// Lowest duty whose RPM already reaches ~97% of max (higher is wasted noise).
    pub saturation_duty: f32,
    pub points: Vec<CalibPoint>,
    /// True when the header never produced any RPM (no fan, or RPM not wired).
    pub disconnected: bool,
}

/// Progress event payload, published as `CoreEvent::FanCalibProgress` after every step.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CalibProgress {
    pub control_id: String,
    pub name: String,
    pub fan_index: usize,
    pub fan_total: usize,
    pub duty: f32,
    pub rpm: Option<f32>,
}

/// RPM currently paired to `control_id` in the latest snapshot (same chip prefix
/// + channel index as [`build_state`]). `None` if unread / unpaired.
pub(crate) fn paired_rpm(control_id: &str) -> Option<f32> {
    let raw = SNAP.lock();
    let (cprefix, cidx) = split_id(control_id, "/control/")?;
    raw.fans
        .iter()
        .find_map(|(fid, _, frpm)| match split_id(fid, "/fan/") {
            Some((fprefix, fidx)) if fprefix == cprefix && fidx == cidx => *frpm,
            _ => None,
        })
}

/// Human name of a control id from the latest snapshot (falls back to the id).
fn control_name(control_id: &str) -> String {
    SNAP.lock()
        .controls
        .iter()
        .find(|(id, _, _, _, _)| id == control_id)
        .map(|(_, name, _, _, _)| name.clone())
        .unwrap_or_else(|| control_id.to_string())
}

/// Duty steps for the sweep — denser at the low end, where start/stop lives.
const CALIB_STEPS: [f32; 13] = [
    0.0, 8.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0,
];
/// Settle time per step before reading RPM (≈2 sidecar samples at ~1 Hz).
const CALIB_SETTLE_MS: u64 = 2500;
/// RPM at or below this is treated as "not spinning".
const CALIB_MIN_RPM: f32 = 150.0;

/// Sweep one header and derive its calibration. Hands the header back to the
/// BIOS at the end so it is never left pinned by the sweep.
fn calibrate_one(control_id: &str, idx: usize, total: usize) -> FanCalibration {
    let name = control_name(control_id);
    let mut points: Vec<CalibPoint> = Vec::new();

    for &duty in CALIB_STEPS.iter() {
        send_set(control_id, duty);
        std::thread::sleep(Duration::from_millis(CALIB_SETTLE_MS));
        let rpm = paired_rpm(control_id);
        crate::events::publish(crate::events::CoreEvent::FanCalibProgress(CalibProgress {
            control_id: control_id.to_string(),
            name: name.clone(),
            fan_index: idx,
            fan_total: total,
            duty,
            rpm,
        }));
        if let Some(r) = rpm {
            points.push(CalibPoint {
                duty,
                rpm: r.max(0.0),
            });
        }
    }
    send_auto(control_id);

    let max_rpm = points.iter().map(|p| p.rpm).fold(0.0_f32, f32::max);
    let disconnected = max_rpm < CALIB_MIN_RPM;
    let min_start_duty = points
        .iter()
        .find(|p| p.rpm >= CALIB_MIN_RPM)
        .map(|p| p.duty)
        .unwrap_or(0.0);
    let sat_threshold = max_rpm * 0.97;
    let saturation_duty = points
        .iter()
        .find(|p| max_rpm > 0.0 && p.rpm >= sat_threshold)
        .map(|p| p.duty)
        .unwrap_or(100.0);

    FanCalibration {
        control_id: control_id.to_string(),
        name,
        min_start_duty,
        max_rpm,
        saturation_duty,
        points,
        disconnected,
    }
}

/// Sweep the given headers in sequence (caller must already hold calibration
/// exclusivity — i.e. `CALIBRATING` is true).
pub(crate) fn calibrate_headers(targets: &[String]) -> Vec<FanCalibration> {
    let total = targets.len();
    let mut out = Vec::with_capacity(total);
    for (i, id) in targets.iter().enumerate() {
        out.push(calibrate_one(id, i, total));
    }
    out
}

/// Run an AI calibration sweep over the given controllable headers (or all of
/// them when the list is empty).
pub async fn fan_calibrate(
    control_ids: Vec<String>,
) -> crate::error::CoreResult<Vec<FanCalibration>> {
    crate::sidecar::ensure();

    let controllable = controllable_ids();
    let mut targets: Vec<String> = if control_ids.is_empty() {
        controllable.iter().cloned().collect()
    } else {
        control_ids
            .into_iter()
            .filter(|id| is_valid_control_id(id) && controllable.contains(id))
            .collect()
    };
    targets.sort();
    if targets.is_empty() {
        return Err(crate::error::CoreError::from(
            "no controllable fan headers to calibrate".to_string(),
        ));
    }
    if CALIBRATING.swap(true, Ordering::SeqCst) {
        return Err(crate::error::CoreError::from(
            "a fan calibration is already running".to_string(),
        ));
    }

    crate::sidecar::refresh_interval();
    wake_engine(); // the engine hands the GPU fans back for the sweep
    let result = tokio::task::spawn_blocking(move || calibrate_headers(&targets)).await;

    CALIBRATING.store(false, Ordering::SeqCst);
    crate::sidecar::refresh_interval();
    // Force the engine to re-apply the user's real config now (LAST is stale after
    // the sweep drove the fans directly, so clear it first to defeat hysteresis).
    // Also drop the smoothed curve duties so each fan re-seeds its ramp from the
    // post-sweep live position rather than a pre-sweep value.
    forget_board();
    CURVE_DUTY.lock().clear();
    apply_once(false);
    wake_engine();

    match result {
        Ok(out) => Ok(out),
        Err(e) => Err(crate::error::CoreError::from(format!(
            "calibration task failed: {e}"
        ))),
    }
}

// --- tests ----------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // The UI pushes at launch, before the sidecar's first snapshot: keep the
    // config instead of rejecting it; once headers are known, unknown ids fail.
    #[test]
    fn config_pushed_before_sidecar_is_kept() {
        let c = FanChannelConfig {
            mode: "auto".into(),
            ..cfg(vec![], vec![])
        };
        *SNAP.lock() = Raw::default();
        assert!(fan_set_config(vec![c.clone()]).is_ok());
        assert_eq!(config_snapshot().len(), 1);
        SNAP.lock().got_any = true;
        assert!(fan_set_config(vec![c]).is_err());
        *FAN_CONFIG.lock() = Vec::new();
    }

    fn cfg(curve: Vec<CurvePoint>, curve2: Vec<CurvePoint>) -> FanChannelConfig {
        FanChannelConfig {
            control_id: "lpc/nct/0/control/0".into(),
            mode: "curve".into(),
            manual_pct: 0.0,
            temp_source_id: Some("t1".into()),
            curve,
            min_duty: 0.0,
            spin_up_pct: 100.0,
            spin_down_pct: 100.0,
            temp_source_id2: Some("t2".into()),
            curve2,
        }
    }

    fn pts(v: &[(f32, f32)]) -> Vec<CurvePoint> {
        v.iter()
            .map(|&(temp_c, duty)| CurvePoint { temp_c, duty })
            .collect()
    }

    #[test]
    fn combined_target_takes_max_of_both_curves() {
        let c = cfg(
            pts(&[(30.0, 20.0), (80.0, 100.0)]),
            pts(&[(30.0, 30.0), (80.0, 90.0)]),
        );
        // Primary says 20% at 30°C; secondary at 60°C → 66% — secondary wins.
        assert_eq!(combined_target(&c, 30.0, Some(60.0)).round(), 66.0);
        // Secondary reading missing → primary alone.
        assert_eq!(combined_target(&c, 30.0, None).round(), 20.0);
    }

    #[test]
    fn combined_target_without_curve2_matches_primary_exactly() {
        let mut c = cfg(pts(&[(30.0, 20.0), (80.0, 100.0)]), Vec::new());
        c.temp_source_id2 = None;
        for t in [25.0_f32, 42.5, 80.0, 95.0] {
            assert_eq!(combined_target(&c, t, Some(70.0)), interp(&c.curve, t));
        }
    }

    #[test]
    fn sanitize_clamps_curve2_like_curve() {
        let mut c = cfg(
            pts(&[(30.0, 20.0)]),
            pts(&[(f32::NAN, 250.0), (200.0, -5.0)]),
        );
        c.curve2.extend((0..40).map(|i| CurvePoint {
            temp_c: i as f32,
            duty: 50.0,
        }));
        let s = sanitize_config(&c).expect("curve mode is valid");
        assert!(s.curve2.len() <= MAX_CURVE_POINTS);
        for p in &s.curve2 {
            assert!((0.0..=MAX_CURVE_TEMP_C).contains(&p.temp_c));
            assert!((0.0..=100.0).contains(&p.duty));
        }
    }

    #[test]
    fn legacy_config_json_without_dual_source_fields_deserializes() {
        let j = r#"{"controlId":"a/control/0","mode":"curve","curve":[{"tempC":30,"duty":20}]}"#;
        let c: FanChannelConfig = serde_json::from_str(j).expect("legacy shape parses");
        assert!(c.temp_source_id2.is_none());
        assert!(c.curve2.is_empty());
    }

    #[test]
    fn hot_guard_latches_between_its_two_temperatures() {
        assert!(!hot_latch(false, Some(87.9)));
        assert!(hot_latch(false, Some(88.0)));
        // Stays on while cooling through the band, and without a reading.
        assert!(hot_latch(true, Some(84.0)));
        assert!(hot_latch(true, None));
        assert!(!hot_latch(true, Some(79.9)));
        assert!(!hot_latch(false, None));
    }

    // What makes the engine send a duty again: the helper holding something else.
    #[test]
    fn helper_agreement_allows_one_point_of_rounding() {
        assert!(helper_agrees("manual", 63, Some(62.0)));
        assert!(helper_agrees("curve", 40, Some(40.0)));
        assert!(!helper_agrees("manual", 100, Some(35.0)));
        // The helper holds nothing although a duty was sent, or still holds one under "auto".
        assert!(!helper_agrees("manual", 50, None));
        assert!(!helper_agrees("auto", 0, Some(50.0)));
        assert!(helper_agrees("auto", 0, None));
        assert!(helper_agrees("failsafe", 80, Some(80.0)));
    }

    // The GPU fans keep the ids LibreHardwareMonitor gave them (N from 1), so a config
    // saved before sensord ran with --no-gpu still names the same fan.
    #[test]
    fn gpu_fan_ids_are_the_legacy_control_ids() {
        assert_eq!(gpu_fan_index("/gpu-nvidia/0/control/1"), Some(0));
        assert_eq!(gpu_fan_index(&gpu_fan_id(1)), Some(1));
        assert_eq!(gpu_fan_index("/gpu-nvidia/0/control/0"), None);
        assert_eq!(gpu_fan_index("/gpu-nvidia/0/control/x"), None);
        assert_eq!(gpu_fan_index("/lpc/nct6701d/0/control/1"), None);
        assert_eq!(gpu_fan_index("/gpu-nvidia/0/temperature/0"), None);
        assert!(is_valid_control_id(&gpu_fan_id(0)));
    }

    #[test]
    fn legacy_nvidia_gpu_temp_id_maps_to_nvml() {
        let mut temps = HashMap::new();
        temps.insert(NVML_GPU_TEMP_ID.to_string(), 67.5);
        assert_eq!(lookup_temp(&temps, NVML_GPU_TEMP_ID), Some(67.5));
        assert_eq!(lookup_temp(&temps, "/gpu-nvidia/0/temperature/0"), Some(67.5));
        assert_eq!(lookup_temp(&temps, "/gpu-nvidia/0/temperature/2"), Some(67.5));
        assert_eq!(lookup_temp(&temps, "/amdcpu/0/temperature/2"), None);
    }
}
