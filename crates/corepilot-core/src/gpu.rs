//! NVIDIA dGPU tuning / overclock backend via NVML (`nvml.dll`).
//!
//! Targets the primary NVIDIA GPU (index 0 — NVML only enumerates NVIDIA
//! adapters, so the RTX 4090 is index 0 even with an AMD iGPU present). The
//! AMD iGPU is invisible to NVML and unaffected.
//!
//! NVML is owned by one serialized state machine and sampled by one worker thread;
//! this prevents overlapping calls during driver replacement and permits recovery.
//! Nothing here may panic: NVML or device acquisition failures map to
//! `Err(String)` for the apply/reset commands, or to a struct with
//! `available: false` for the info command.
//!
//! SAFETY: NVML clamps requests to firmware-enforced limits and cannot
//! overvolt or otherwise damage hardware. We additionally clamp every value to
//! NVML-reported constraints before calling, so out-of-range values are never
//! passed to the driver.

use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor, TemperatureThreshold};
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::{Device, Nvml};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Convert milliwatts (NVML's power unit) to watts.
fn mw_to_w(mw: u32) -> f64 {
    f64::from(mw) / 1000.0
}

/// Convert watts to milliwatts, saturating into `u32` (NVML's power unit).
fn w_to_mw(w: f64) -> u32 {
    // Guard against NaN / negatives / overflow before the cast.
    let mw = (w * 1000.0).round();
    if !mw.is_finite() || mw <= 0.0 {
        0
    } else if mw >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        mw as u32
    }
}

/// Clamp `value` into `[min, max]` (handles min > max defensively).
fn clamp_u32(value: u32, min: u32, max: u32) -> u32 {
    if min > max {
        return value;
    }
    value.clamp(min, max)
}

/// GPU tuning snapshot returned to the frontend. When `available` is false the
/// numeric fields are zeroed/defaulted and should be ignored by the UI.
#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GpuOcInfo {
    /// Whether an NVIDIA GPU was found and queried. If false, ignore the rest.
    pub available: bool,
    pub name: String,
    pub driver_version: String,
    /// Current core (graphics) clock, MHz.
    pub graphics_clock: u32,
    /// Current memory clock, MHz.
    pub mem_clock: u32,
    /// Current SM (streaming-multiprocessor) clock, MHz.
    pub sm_clock: u32,
    /// Core temperature, °C.
    pub temperature: i32,
    /// Instantaneous board power draw, watts.
    pub power_usage_w: f64,
    /// Currently enforced power limit, watts.
    pub power_limit_w: f64,
    /// Minimum settable power limit, watts.
    pub power_limit_min_w: f64,
    /// Maximum settable power limit, watts.
    pub power_limit_max_w: f64,
    /// Fan speed as a percentage of maximum, 0..=100 (fan 0).
    pub fan_speed_pct: u32,
    /// GPU core utilization, 0..=100 %.
    pub utilization_gpu: u32,
    /// Memory-controller utilization, 0..=100 %.
    pub utilization_mem: u32,
    /// VRAM in use, bytes.
    pub mem_used_bytes: u64,
    /// Total VRAM, bytes.
    pub mem_total_bytes: u64,
    /// Highest supported graphics clock (MHz) at the top memory clock; 0 if unknown.
    pub max_graphics_clock_mhz: u32,
    /// Current thermal target (GPU_MAX threshold), °C — the temperature the card
    /// throttles to hold. This is the "temp limit" knob.
    pub temp_limit_c: u32,
    /// Minimum settable temp limit, °C.
    pub temp_limit_min_c: u32,
    /// Maximum settable temp limit, °C (firmware slowdown ceiling).
    pub temp_limit_max_c: u32,
    /// Whether reading/setting the power-management limit is supported.
    pub supports_power_limit: bool,
    /// Whether locked GPU core clocks are supported.
    pub supports_locked_clocks: bool,
    /// Whether manual fan control is supported.
    pub supports_fan_control: bool,
    /// Whether setting the temperature limit (thermal target) is supported.
    pub supports_temp_limit: bool,
    /// Whether NVAPI clock-offset overclocking is available (Afterburner-style).
    pub supports_clock_offset: bool,
    /// Core clock offset bounds (MHz).
    pub core_offset_min_mhz: i32,
    pub core_offset_max_mhz: i32,
    /// Memory clock offset bounds (MHz).
    pub mem_offset_min_mhz: i32,
    pub mem_offset_max_mhz: i32,
    /// Live GPU core voltage, mV (0 when unavailable or `voltage_valid` is false).
    pub core_voltage_mv: u32,
    /// Whether V/F curve voltage-cap undervolting is supported.
    pub supports_voltage_cap: bool,
    /// Whether core voltage boost % control is supported.
    pub supports_voltage_boost: bool,
    /// Minimum / maximum settable voltage cap, mV.
    pub voltage_cap_min_mv: u32,
    pub voltage_cap_max_mv: u32,
    /// Current core voltage boost percentage, 0..=100.
    pub voltage_boost_pct: u32,
    /// Detected active V/F curve voltage cap, mV, if a flattened plateau is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_voltage_cap_mv: Option<u32>,
    /// Whether `temperature` came from a *successful* NVML read. `available`
    /// only means the device was acquired; without this flag a failed
    /// temperature query was indistinguishable from a genuine 0 °C, and
    /// `sensors.rs` treats `Some(0.0)` as a real reading — permanently
    /// suppressing the LibreHardwareMonitor fallback (GPU stuck at 0 °C
    /// forever). `#[serde(skip)]` keeps the wire format the frontend sees
    /// byte-identical.
    #[serde(skip)]
    pub temp_valid: bool,
    /// Same guard for `power_usage_w` (0 W would suppress the sidecar too).
    #[serde(skip)]
    pub power_valid: bool,
    /// Same guard for `core_voltage_mv`.
    #[serde(skip)]
    pub voltage_valid: bool,
}

/// Requested tuning changes. Every field is optional; `None` means "leave as-is".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpuOcSettings {
    /// Target power limit in watts (clamped to NVML min/max constraints).
    pub power_limit_w: Option<f64>,
    /// Lower bound for locked core clock, MHz.
    pub core_clock_min_mhz: Option<u32>,
    /// Upper bound for locked core clock, MHz.
    pub core_clock_max_mhz: Option<u32>,
    /// Lower bound for locked memory clock, MHz.
    pub mem_clock_min_mhz: Option<u32>,
    /// Upper bound for locked memory clock, MHz.
    pub mem_clock_max_mhz: Option<u32>,
    /// Fan speed as a percentage, 0..=100 (applied to every fan).
    pub fan_speed_pct: Option<u32>,
    /// Temperature limit (thermal target), °C.
    pub temp_limit_c: Option<u32>,
    /// Core clock OFFSET in MHz (NVAPI, Afterburner-style; +/- shifts the curve).
    pub core_offset_mhz: Option<i32>,
    /// Memory clock OFFSET in MHz (NVAPI).
    pub mem_offset_mhz: Option<i32>,
    /// Core voltage cap in mV (flattens the V/F curve above this voltage for undervolting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voltage_limit_mv: Option<u32>,
    /// Core voltage boost percentage, 0..=100 (NVAPI voltage ceiling boost).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voltage_boost_pct: Option<u32>,
}

/// Lowest temp limit we let the UI request, °C (sane floor).
const TEMP_LIMIT_FLOOR: u32 = 50;

/// Lowest *manual* fan speed we let the UI request, % of max. Auto fan control is
/// expressed as `fan_speed_pct == None` (the frontend omits the field), so any
/// value that reaches here is an explicit manual request — and a manual 0% would
/// pin the fans fully off and let the GPU overheat. We clamp the manual floor to
/// this value; restoring the automatic fan curve goes through `gpu_oc_reset`
/// (`set_default_fan_speed`), never through a 0% manual request.
pub(crate) const FAN_SPEED_FLOOR: u32 = 20;

/// Factory thermal target captured on first read, restored by reset.
static DEFAULT_TEMP_LIMIT: Lazy<Mutex<Option<u32>>> = Lazy::new(|| Mutex::new(None));

/// A manual GPU fan speed is in effect (set by apply, cleared by reset). NVML
/// keeps it after CorePilot exits — the GPU fan then stays fixed under game
/// load with nothing managing it until the driver reloads — so exit hands it
/// back to the driver curve, like the motherboard fans.
static MANUAL_FAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Record the factory thermal target, once. The value live at first read is
/// only the factory one on the first CorePilot run of a boot: after a restart
/// within the same boot (self-update, crash) it is whatever the user applied,
/// and "reset to stock" then restored THAT. So the first capture is persisted
/// with the boot time and reused for the rest of the boot.
fn capture_default_temp(live_c: u32) {
    let mut def = DEFAULT_TEMP_LIMIT.lock();
    if def.is_some() {
        return;
    }
    *def = Some(boot_default_temp(live_c));
}

fn boot_default_temp(live_c: u32) -> u32 {
    let Some(path) = std::env::var_os("APPDATA").map(|d| {
        std::path::PathBuf::from(d)
            .join("com.corepilot.app")
            .join("gpu-boot-defaults.json")
    }) else {
        return live_c;
    };
    // Boot time in unix seconds; `GetTickCount64` drift and the call's own
    // latency stay far inside the 60 s tolerance.
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let boot_s = now_s.saturating_sub(
        unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 1000,
    );
    let saved = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    if let Some(v) = saved {
        let same_boot = v["boot"].as_u64().is_some_and(|b| b.abs_diff(boot_s) <= 60);
        if let (true, Some(c)) = (same_boot, v["tempLimitC"].as_u64()) {
            return c as u32;
        }
    }
    let body = serde_json::json!({ "boot": boot_s, "tempLimitC": live_c });
    if let Err(e) = crate::persist::write_atomic_bytes(&path, body.to_string().as_bytes()) {
        tracing::debug!("could not record the boot's GPU defaults: {e}");
    }
    live_c
}

/// Fans NVML reports for the GPU, cached by the first successful read (0 = not read yet).
static FAN_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Number of GPU fans NVML can drive. Asks NVML until it has answered once: fan-engine
/// and blocking-pool threads only, never the UI thread.
pub(crate) fn fan_count() -> u32 {
    match FAN_COUNT.load(Ordering::Relaxed) {
        0 => fan_readings().len() as u32,
        n => n,
    }
}

/// One GPU fan as the fan page shows it.
#[derive(Clone, Copy, Default)]
pub(crate) struct GpuFan {
    pub pct: Option<f32>,
    pub rpm: Option<f32>,
    /// The driver holds it at a fixed duty (NVML policy "manual"), whoever asked for that:
    /// this process, an earlier one that never handed it back, or another tool. The setting
    /// lives in the driver and outlasts the process that made it.
    pub manual: bool,
}

/// Every GPU fan, for the fan page. Talks to NVML: never on the UI thread.
pub(crate) fn fan_readings() -> Vec<GpuFan> {
    use nvml_wrapper::enums::device::FanControlPolicy;
    with_device(|device| {
        let n = device.num_fans().unwrap_or(0);
        FAN_COUNT.store(n, Ordering::Relaxed);
        (0..n)
            .map(|i| GpuFan {
                pct: device.fan_speed(i).ok().map(|v| v as f32),
                rpm: device.fan_speed_rpm(i).ok().map(|v| v as f32),
                manual: matches!(device.fan_control_policy(i), Ok(FanControlPolicy::Manual)),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The GPU page holds a manual fan speed of its own in this session: its apply set one, and
/// neither its "auto" nor a reset has released it since. The fan page leaves such fans to it.
static PAGE_FAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn page_holds_fans() -> bool {
    PAGE_FAN.load(Ordering::SeqCst)
}

/// The fan page released the fans by hand: the GPU page's manual speed is gone with it.
pub(crate) fn note_fans_released() {
    PAGE_FAN.store(false, Ordering::SeqCst);
}

/// Exit has handed the fans back: no fan write may follow it.
static EXITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hold GPU fan `idx` at `pct` (the fan engine's write; never below [`FAN_SPEED_FLOOR`]).
pub(crate) fn set_fan(idx: u32, pct: f32) -> Result<(), String> {
    let duty = clamp_u32(pct.round() as u32, FAN_SPEED_FLOOR, 100);
    with_device(|device| {
        // In this order, under the NVML lock: exit either sees MANUAL_FAN and hands the fan
        // back after this write, or this call sees EXITING and does not write.
        MANUAL_FAN.store(true, Ordering::SeqCst);
        if EXITING.load(Ordering::SeqCst) {
            return Err("exiting".to_string());
        }
        device.set_fan_speed(idx, duty).map_err(|e| e.to_string())
    })?
}

/// Hand GPU fan `idx` back to the driver's own curve.
pub(crate) fn set_fan_auto(idx: u32) -> Result<(), String> {
    with_device(|device| device.set_default_fan_speed(idx).map_err(|e| e.to_string()))?
}

/// Exit: return a manual GPU fan to the driver's automatic curve.
pub(crate) fn restore_auto_fan_on_exit() {
    EXITING.store(true, Ordering::SeqCst);
    if !MANUAL_FAN.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let restored = with_device(|device| {
        let n = device.num_fans().unwrap_or(0);
        (0..n)
            .filter(|&i| device.set_default_fan_speed(i).is_ok())
            .count()
    });
    tracing::info!(?restored, "exit: GPU fans handed back to the driver curve");
}

/// Cached one-time probe: is the GPU_MAX threshold settable on this GPU?
static TEMP_LIMIT_SETTABLE: Lazy<Mutex<Option<bool>>> = Lazy::new(|| Mutex::new(None));

/// `true` for `NvmlError::NotSupported`, used to distinguish "capability
/// absent" from a genuine failure when probing `supports_*` flags.
fn is_unsupported(err: &NvmlError) -> bool {
    matches!(err, NvmlError::NotSupported)
}

/// NVML is process-global and can be torn down while Windows replaces the driver.
/// Keep the handle and every device operation behind one mutex so no two callers
/// can enter nvml.dll during that teardown window.
enum NvmlState {
    Ready(Box<Nvml>),
    Lost {
        retry_at: Instant,
        backoff: Duration,
    },
    Absent {
        retry_at: Instant,
        backoff: Duration,
    },
}

/// Lock-free mirror of [`NVML`] for [`has_nvml`]: 0 = never tried, 1 = ready, 2 = the last
/// init or device lookup failed. Written wherever the state is assigned.
static NVML_SEEN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

static NVML: Lazy<Mutex<NvmlState>> = Lazy::new(|| {
    Mutex::new(NvmlState::Absent {
        retry_at: Instant::now(),
        backoff: Duration::from_secs(5),
    })
});
static GPU_SNAPSHOT: Lazy<Mutex<Arc<GpuOcInfo>>> =
    Lazy::new(|| Mutex::new(Arc::new(GpuOcInfo::default())));
/// Demand stamp for the FULL snapshot (~20 NVML calls) — `gpu_oc_info_snapshot`
/// consumers only (GPU tab, overlay, recorder, taskbar plate).
static GPU_DEMAND_MS: AtomicU64 = AtomicU64::new(0);
/// Demand stamp for the two-call temperature/power read. Kept separate from
/// `GPU_DEMAND_MS` so the once-per-second `gpu_temp_power` telemetry caller
/// cannot pin the worker into running the full ~20-call snapshot forever.
static GPU_LIGHT_DEMAND_MS: AtomicU64 = AtomicU64::new(0);
static GPU_THREAD: std::sync::Once = std::sync::Once::new();
static GPU_THREAD_HANDLE: std::sync::OnceLock<thread::Thread> = std::sync::OnceLock::new();

/// Wake the NVML worker thread (on cold→warm demand transitions and `runtime::shutdown()`).
pub fn wake() {
    if let Some(t) = GPU_THREAD_HANDLE.get() {
        t.unpark();
    }
}

/// Device facts that cannot change while one NVML session lives: name, driver
/// version, power-limit range, max graphics clock, acoustic-threshold range.
/// Cleared whenever NVML (re)initialises.
#[derive(Clone)]
struct GpuStatic {
    name: String,
    driver_version: String,
    /// `Ok((min_w, max_w))`, or `Err(unsupported)`.
    power_range: Result<(f64, f64), bool>,
    max_graphics_clock: u32,
    acoustic_min: Option<u32>,
    acoustic_max: Option<u32>,
}

static GPU_STATIC: Lazy<Mutex<Option<GpuStatic>>> = Lazy::new(|| Mutex::new(None));

fn read_static(device: &Device) -> GpuStatic {
    GpuStatic {
        name: device.name().unwrap_or_default(),
        driver_version: device.nvml().sys_driver_version().unwrap_or_default(),
        power_range: match device.power_management_limit_constraints() {
            Ok(c) => Ok((mw_to_w(c.min_limit), mw_to_w(c.max_limit))),
            Err(e) => Err(is_unsupported(&e)),
        },
        max_graphics_clock: max_graphics_clock(device),
        acoustic_min: device
            .temperature_threshold(TemperatureThreshold::AcousticMin)
            .ok(),
        acoustic_max: device
            .temperature_threshold(TemperatureThreshold::AcousticMax)
            .ok(),
    }
}

/// The cached facts, read on first use per NVML session. A transient failure
/// (empty name, a non-"unsupported" power-range error) is not cached, so the
/// next snapshot retries instead of freezing a wrong value.
fn static_info(device: &Device) -> GpuStatic {
    if let Some(s) = GPU_STATIC.lock().clone() {
        return s;
    }
    let s = read_static(device);
    let complete = !s.name.is_empty() && !matches!(s.power_range, Err(false));
    if complete {
        *GPU_STATIC.lock() = Some(s.clone());
    }
    s
}

/// The lightweight fields `gpu_temp_power` / `gpu_light_telemetry` need. `None`
/// means the NVML read failed, so the caller falls back to the sidecar / PDH
/// instead of believing a fabricated 0.
#[derive(Clone, Copy, Default)]
struct GpuLight {
    temp_c: Option<f32>,
    power_w: Option<f32>,
    util_gpu: Option<f32>,
}

static GPU_LIGHT: Lazy<Mutex<GpuLight>> = Lazy::new(|| Mutex::new(GpuLight::default()));

/// Monotonic epoch in milliseconds (immune to NTP / wall-clock jumps).
fn now_ms() -> u64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

fn is_gpu_lost(err: &NvmlError) -> bool {
    matches!(
        err,
        NvmlError::GpuLost
            | NvmlError::Uninitialized
            | NvmlError::DriverNotLoaded
            | NvmlError::Unknown
            | NvmlError::LibraryNotFound
    )
}

fn mark_failed(lost: bool, backoff: Duration) -> NvmlState {
    let next = (backoff * 2).min(Duration::from_secs(60));
    let retry_at = Instant::now() + backoff;
    if lost {
        NvmlState::Lost {
            retry_at,
            backoff: next,
        }
    } else {
        NvmlState::Absent {
            retry_at,
            backoff: next,
        }
    }
}

/// Hold NVML's mutex for device acquisition and the entire closure. The old
/// shared handle allowed sampler and recorder calls to overlap in nvml.dll.
fn with_device<T>(f: impl FnOnce(&mut Device<'_>) -> T) -> Result<T, String> {
    let mut state = NVML.lock();
    let _span = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Nvml);
    if !matches!(*state, NvmlState::Ready(_)) {
        let (retry_at, backoff, was_lost) = match &*state {
            NvmlState::Lost { retry_at, backoff } => (*retry_at, *backoff, true),
            NvmlState::Absent { retry_at, backoff } => (*retry_at, *backoff, false),
            NvmlState::Ready(_) => unreachable!(),
        };
        if Instant::now() < retry_at {
            return Err("NVML不可用 / NVML unavailable".into());
        }
        match Nvml::init() {
            Ok(n) => {
                // A new session (first start, or after a driver reset/TDR): the
                // device facts may differ, so re-read them.
                *GPU_STATIC.lock() = None;
                crate::nvapi_oc::invalidate_vf_cache();
                *state = NvmlState::Ready(Box::new(n));
                NVML_SEEN.store(1, Ordering::Relaxed);
            }
            Err(e) => {
                *state = mark_failed(was_lost || is_gpu_lost(&e), backoff);
                NVML_SEEN.store(2, Ordering::Relaxed);
                return Err(format!("NVML不可用 / NVML unavailable: {e}"));
            }
        }
    }
    let nvml = match &mut *state {
        NvmlState::Ready(n) => n,
        _ => unreachable!(),
    };
    match nvml.device_by_index(0) {
        Ok(mut device) => Ok(f(&mut device)),
        Err(e) => {
            if is_gpu_lost(&e) {
                let old = std::mem::replace(
                    &mut *state,
                    NvmlState::Absent {
                        retry_at: Instant::now(),
                        backoff: Duration::from_secs(5),
                    },
                );
                drop(old);
                *state = mark_failed(true, Duration::from_secs(5));
                NVML_SEEN.store(2, Ordering::Relaxed);
            }
            Err(format!("No NVIDIA GPU at index 0: {e}"))
        }
    }
}

/// A demand stamp counts as live for 3 s after the last request.
fn demand_fresh(stamp: u64, now: u64) -> bool {
    stamp != 0 && now.saturating_sub(stamp) <= 3_000
}

/// Four cheap NVML calls (temperature, energy, power, utilization) — the
/// trimmed body behind [`gpu_temp_power`] and [`gpu_light_telemetry`].
fn read_temp_power() -> GpuLight {
    with_device(|device| {
        let power_range = static_info(device).power_range;
        let energy_w = energy_power_w(device);
        GpuLight {
            temp_c: device
                .temperature(TemperatureSensor::Gpu)
                .ok()
                .map(|t| t as f32),
            power_w: device
                .power_usage()
                .ok()
                .map(|mw| board_power_w(mw_to_w(mw), energy_w))
                .filter(|&w| plausible_power_w(w, &power_range))
                .map(|w| w as f32),
            util_gpu: device.utilization_rates().ok().map(|u| u.gpu as f32),
        }
    })
    .unwrap_or_default()
}

fn start_gpu_thread() {
    GPU_THREAD.call_once(|| {
        let spawned = thread::Builder::new()
            .name("corepilot-gpu-nvml".into())
            .spawn(|| loop {
                if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    break;
                }
                let now = now_ms();
                if crate::hitch_probe::off(crate::hitch_probe::Src::Nvml) {
                    // Hitch probe A/B phase: no NVML polling (readings hold their last value).
                } else if demand_fresh(GPU_DEMAND_MS.load(Ordering::Relaxed), now) {
                    // Full snapshot (~20 NVML calls). It already contains the
                    // light fields, so a full consumer keeps telemetry fresh.
                    let info = build_gpu_info();
                    *GPU_LIGHT.lock() = GpuLight {
                        temp_c: info.temp_valid.then_some(info.temperature as f32),
                        power_w: info.power_valid.then_some(info.power_usage_w as f32),
                        util_gpu: info.available.then_some(info.utilization_gpu as f32),
                    };
                    *GPU_SNAPSHOT.lock() = Arc::new(info);
                } else if demand_fresh(GPU_LIGHT_DEMAND_MS.load(Ordering::Relaxed), now) {
                    // Telemetry-only demand: three NVML reads, not twenty.
                    *GPU_LIGHT.lock() = read_temp_power();
                } else {
                    // Both demand stamps are cold: park completely (0 Hz wakeup
                    // in idle tray) until a consumer stamps demand or shutdown runs.
                    thread::park();
                    continue;
                }
                // Cap NVML polling to 1 Hz even while recording a game session:
                // 5 Hz NVML power/util/clock IOCTLs induce RTX 40-series DPC /
                // frametime spikes during active gameplay. `park_timeout` lets
                // `shutdown()` wake immediately.
                thread::park_timeout(Duration::from_millis(1000));
            });
        // Panicking here (the old `.expect`) would kill the caller — now the
        // sampler thread, once per second — AND poison this `Once`, so every
        // later caller panics too and all telemetry dies. Warn instead and
        // leave the snapshots at their defaults (`available: false`).
        match spawned {
            Ok(handle) => {
                let _ = GPU_THREAD_HANDLE.set(handle.thread().clone());
            }
            Err(e) => {
                tracing::warn!("corepilot-gpu-nvml thread failed to spawn: {e}");
            }
        }
    });
}

fn request_snapshot() {
    let now = now_ms();
    let prev = GPU_DEMAND_MS.swap(now, Ordering::Relaxed);
    start_gpu_thread();
    if !demand_fresh(prev, now) {
        wake();
    }
}

/// Fast, side-effect-free probe for whether NVML is active or available on this
/// system (NVIDIA GPU present). Used by `sensors.rs` and `sidecar.rs` to avoid
/// redundant GPU polling (PDH adapter memory / LHM GPU lock) when NVML handles
/// NVIDIA telemetry directly.
///
/// Reads [`NVML_SEEN`], never the `NVML` mutex: that one is held through every NVML call
/// and through `Nvml::init`, and this is asked from the UI thread (a fan config push).
pub(crate) fn has_nvml() -> bool {
    match NVML_SEEN.load(Ordering::Relaxed) {
        1 => true,
        // An init or a device lookup already failed.
        2 => false,
        _ => {
            static NVML_DLL_PRESENT: Lazy<bool> = Lazy::new(|| {
                let sys_root =
                    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                std::path::Path::new(&sys_root)
                    .join("System32")
                    .join("nvml.dll")
                    .exists()
            });
            *NVML_DLL_PRESENT
        }
    }
}

/// Lightweight telemetry reads use the published snapshot, never NVML directly.
/// `None` on any field means the NVML read failed (or the GPU is absent), so
/// `sensors.rs` can fall back to the LibreHardwareMonitor sidecar / PDH.
pub fn gpu_light_telemetry() -> (Option<f32>, Option<f32>, Option<f32>) {
    // Stamp only the LIGHT demand: requesting the full snapshot here made the
    // worker run all ~20 NVML calls every second.
    let now = now_ms();
    let prev = GPU_LIGHT_DEMAND_MS.swap(now, Ordering::Relaxed);
    start_gpu_thread();
    if !demand_fresh(prev, now) {
        wake();
    }
    let light = *GPU_LIGHT.lock();
    (light.temp_c, light.power_w, light.util_gpu)
}

/// Read the last published GPU temperature, power, & utilization WITHOUT
/// stamping demand or waking the NVML worker thread.
pub fn gpu_light_telemetry_cached() -> (Option<f32>, Option<f32>, Option<f32>) {
    let light = *GPU_LIGHT.lock();
    (light.temp_c, light.power_w, light.util_gpu)
}

/// Lightweight telemetry reads use the published snapshot, never NVML directly.
/// `None` on either field means the NVML read failed (or the GPU is absent), so
/// `sensors.rs` can fall back to the LibreHardwareMonitor sidecar.
pub fn gpu_temp_power() -> (Option<f32>, Option<f32>) {
    let (t, p, _) = gpu_light_telemetry();
    (t, p)
}

/// Read the last published GPU temperature & power WITHOUT stamping demand or
/// waking the NVML worker thread. Used when the UI is hidden/occluded and no
/// game session is active so idle tray never pins NVML at 1 Hz.
pub fn gpu_temp_power_cached() -> (Option<f32>, Option<f32>) {
    let (t, p, _) = gpu_light_telemetry_cached();
    (t, p)
}

/// Highest graphics clock (MHz) a reading may show before it is taken for a
/// driver fault rather than a clock: the rated maximum (`max_clock_info`),
/// raised by the largest positive V/F offset in effect, plus a sixteenth of the
/// maximum for boost-table slack. `None` (no ceiling) when the maximum is unknown.
///
/// Driver 610.91 on an RTX 5080 Laptop GPU (rated 3090 MHz) returns graphics
/// clocks like 5565, 22679 or 36097 MHz while the GPU sits in P4 at 0 % load;
/// shown as they came, the core clock read like a memory clock.
fn core_clock_ceiling(max_mhz: u32, offset_mhz: i32) -> Option<u32> {
    (max_mhz > 0).then(|| max_mhz + offset_mhz.max(0).unsigned_abs() + max_mhz / 16)
}

/// `mhz` when it is at or under `ceiling`, else 0, which every consumer shows
/// as unavailable.
fn plausible_clock(mhz: u32, ceiling: Option<u32>) -> u32 {
    match ceiling {
        Some(c) if mhz > c => {
            note_implausible(Implausible::Clock, f64::from(mhz), f64::from(c));
            0
        }
        _ => mhz,
    }
}

/// Whether a board power reading can be real: at most one and a half times the
/// highest power limit the board accepts. The same driver reports 340–540 W,
/// slowly falling, for the idle 130 W laptop GPU. With no known limit, any
/// reading passes.
fn plausible_power_w(w: f64, power_range: &Result<(f64, f64), bool>) -> bool {
    match power_range {
        Ok((_, max)) if *max > 0.0 && w > max * 1.5 => {
            note_implausible(Implausible::Power, w, max * 1.5);
            false
        }
        _ => true,
    }
}

/// The previous total-energy reading (mJ) and when it was taken.
static ENERGY_PREV: Lazy<Mutex<Option<(u64, Instant)>>> = Lazy::new(|| Mutex::new(None));

/// Average board power (W) since the previous call, from NVML's total-energy
/// counter. `None` on the first call, when the calls are under 0.2 s or over
/// 5 s apart (an average over a parked worker's gap says nothing about now),
/// or when the counter is unsupported or went backwards.
fn energy_power_w(device: &Device) -> Option<f64> {
    let now = Instant::now();
    let mj = device.total_energy_consumption().ok()?;
    let (mj0, t0) = ENERGY_PREV.lock().replace((mj, now))?;
    let dt = now.duration_since(t0).as_secs_f64();
    if !(0.2..=5.0).contains(&dt) || mj < mj0 {
        return None;
    }
    Some((mj - mj0) as f64 / 1000.0 / dt)
}

/// The board power to show: NVML's power reading, unless the energy counter
/// shows that reading is stale — more than twice the counter's average plus
/// 20 W — and then the counter's average.
///
/// Driver 610.91 on an RTX 5080 Laptop GPU answers every other power read of
/// the idle, Optimus-parked GPU with a figure left over from its last wake,
/// decaying from ~550 W over many minutes (139.5, 139.2, 139.0 W, one per
/// second), while its energy counter climbs at 18–26 W. Where the two agree, as
/// on every working card, the reading is shown unchanged.
fn board_power_w(reported_w: f64, energy_w: Option<f64>) -> f64 {
    match energy_w {
        Some(e) if reported_w > 2.0 * e + 20.0 => {
            note_implausible(Implausible::StalePower, reported_w, 2.0 * e + 20.0);
            e
        }
        _ => reported_w,
    }
}

/// The kinds of NVML reading that are not shown as read.
#[derive(Clone, Copy)]
enum Implausible {
    /// A graphics clock over its ceiling: shown as unavailable.
    Clock,
    /// A board power over its ceiling: shown as unavailable.
    Power,
    /// A board power the energy counter contradicts: the counter's average is shown.
    StalePower,
}

/// One log line per kind and session the first time a reading is not shown
/// as read, so a missing or replaced value can be traced to the driver.
fn note_implausible(kind: Implausible, value: f64, limit: f64) {
    use std::sync::atomic::AtomicBool;
    static NOTED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
    let (i, what, then) = match kind {
        Implausible::Clock => (0, "graphics clock", "shown as unavailable"),
        Implausible::Power => (1, "board power", "shown as unavailable"),
        Implausible::StalePower => (2, "board power", "the energy counter's average is shown"),
    };
    if !NOTED[i].swap(true, Ordering::Relaxed) {
        tracing::warn!(
            "NVML reported an implausible {what} ({value:.0}, limit {limit:.0}); {then}"
        );
    }
}

/// Highest attainable graphics clock (MHz). Prefers `max_clock_info`, which is
/// reliable on all NVIDIA GPUs including Ada (RTX 40-series) where the
/// `supported_graphics_clocks` enumeration returns `NotSupported`. Falls back to
/// the enumeration for older parts. Returns 0 only if both are unavailable.
fn max_graphics_clock(device: &Device) -> u32 {
    if let Ok(m) = device.max_clock_info(Clock::Graphics) {
        if m > 0 {
            return m;
        }
    }
    let mem_clocks = match device.supported_memory_clocks() {
        Ok(v) => v,
        Err(_) => return 0,
    };
    let Some(&top_mem) = mem_clocks.iter().max() else {
        return 0;
    };
    device
        .supported_graphics_clocks(top_mem)
        .ok()
        .and_then(|gc| gc.into_iter().max())
        .unwrap_or(0)
}

/// Return the latest worker-published snapshot. Readers only clone an `Arc`;
/// NVML calls happen on `corepilot-gpu-nvml`, not on the UI or sampler thread.
pub async fn gpu_oc_info() -> GpuOcInfo {
    (*gpu_oc_info_arc()).clone()
}

/// Zero-copy shared `Arc` snapshot of [`GpuOcInfo`] (O(1) clone).
pub fn gpu_oc_info_arc() -> Arc<GpuOcInfo> {
    request_snapshot();
    GPU_SNAPSHOT.lock().clone()
}

/// Synchronous body of [`gpu_oc_info`], for callers already off the main thread
/// (overlay sampler, perf recorder, CLI).
pub fn gpu_oc_info_snapshot() -> GpuOcInfo {
    (*gpu_oc_info_arc()).clone()
}

/// Async V/F curve snapshot off the UI thread.
pub async fn gpu_vf_curve() -> crate::nvapi_oc::VfCurveSnapshot {
    crate::win_util::run_blocking_default("gpu_vf_curve", crate::nvapi_oc::vf_curve_snapshot).await
}

fn build_gpu_info() -> GpuOcInfo {
    // The whole snapshot is built inside `with_device` so the borrowed `Device`
    // never outlives its `Nvml`. Device-acquisition failure → `available: false`.
    with_device(|device| {
        let mut info = GpuOcInfo {
            available: true,
            ..Default::default()
        };

        let st = static_info(device);
        info.name = st.name;
        info.driver_version = st.driver_version;

        // Graphics and SM clocks are checked against their ceiling once the V/F
        // offset in effect is known (below). The memory clock has no ceiling:
        // NVML adds a memory offset to it 1:1 (a +1100 MHz 4090 reads 11601 MHz
        // against a 10501 MHz maximum).
        let raw_graphics_clock = device.clock_info(Clock::Graphics).unwrap_or(0);
        info.mem_clock = device.clock_info(Clock::Memory).unwrap_or(0);
        let raw_sm_clock = device.clock_info(Clock::SM).unwrap_or(0);

        // Keep the failure visible: a zeroed field is only trustworthy when the
        // matching `*_valid` flag is set (see `GpuOcInfo::temp_valid`).
        match device.temperature(TemperatureSensor::Gpu) {
            Ok(t) => {
                info.temperature = t as i32;
                info.temp_valid = true;
            }
            Err(_) => info.temperature = 0,
        }

        let energy_w = energy_power_w(device);
        match device
            .power_usage()
            .map(|mw| board_power_w(mw_to_w(mw), energy_w))
        {
            Ok(w) if plausible_power_w(w, &st.power_range) => {
                info.power_usage_w = w;
                info.power_valid = true;
            }
            _ => info.power_usage_w = 0.0,
        }

        // Power limit + constraints. `supports_power_limit` is true only if both the
        // enforced limit and the constraints are readable (and not NotSupported).
        let enforced = device.enforced_power_limit();
        info.supports_power_limit = !matches!(&enforced, Err(e) if is_unsupported(e))
            && st.power_range.is_ok()
            && enforced.is_ok();
        if let Ok(limit) = enforced {
            info.power_limit_w = mw_to_w(limit);
        }
        if let Ok((min_w, max_w)) = st.power_range {
            info.power_limit_min_w = min_w;
            info.power_limit_max_w = max_w;
        }

        // Fan: probe fan 0. NotSupported (or no fans) => manual control unavailable.
        let fan0 = device.fan_speed(0);
        info.supports_fan_control = fan0.is_ok();
        info.fan_speed_pct = fan0.unwrap_or(0);

        if let Ok(util) = device.utilization_rates() {
            info.utilization_gpu = util.gpu;
            info.utilization_mem = util.memory;
        }

        if let Ok(mem) = device.memory_info() {
            info.mem_used_bytes = mem.used;
            info.mem_total_bytes = mem.total;
        }

        // Locked-clocks support: presence of supported graphics clocks is the
        // proxy. A non-zero max also feeds the UI's slider range.
        info.max_graphics_clock_mhz = st.max_graphics_clock;
        // Core-clock locking (NVML) is replaced by NVAPI clock OFFSETS — the lock
        // crippled GeForce to its minimum; offsets are the real Afterburner control.
        info.supports_locked_clocks = false;
        info.supports_clock_offset = crate::nvapi_oc::available();
        let (c_lo, c_hi, m_lo, m_hi) = crate::nvapi_oc::ranges();
        info.core_offset_min_mhz = c_lo;
        info.core_offset_max_mhz = c_hi;
        info.mem_offset_min_mhz = m_lo;
        info.mem_offset_max_mhz = m_hi;
        // Largest V/F offset in effect, from the live curve (any tool's offset
        // shows there); the top of the offset range when the curve is unreadable.
        let mut top_core_offset_mhz = c_hi;
        if info.supports_clock_offset {
            if let Some(mv) = crate::nvapi_oc::current_voltage_mv() {
                info.core_voltage_mv = mv;
                info.voltage_valid = true;
            }
            let vf = crate::nvapi_oc::vf_curve_snapshot();
            info.supports_voltage_cap = vf.supported;
            info.supports_voltage_boost = vf.supports_voltage_boost;
            info.voltage_cap_min_mv = vf.cap_min_mv;
            info.voltage_cap_max_mv = vf.cap_max_mv;
            info.voltage_boost_pct = vf.voltage_boost_pct;
            info.active_voltage_cap_mv = vf.active_voltage_cap_mv;
            if vf.supported {
                if let Some(top) = vf.points.iter().map(|p| p.delta_mhz).max() {
                    top_core_offset_mhz = top;
                }
            }
        }
        let clock_ceiling = core_clock_ceiling(st.max_graphics_clock, top_core_offset_mhz);
        info.graphics_clock = plausible_clock(raw_graphics_clock, clock_ceiling);
        info.sm_clock = plausible_clock(raw_sm_clock, clock_ceiling);

        // Temp limit (thermal target). On consumer GeForce the GPU_MAX threshold is
        // NOT settable via NVML, but the ACOUSTIC_CURR threshold IS — it's the
        // temperature the card tries to hold (what Afterburner calls "temp limit").
        // Read current, capture the factory default once, and probe set-ability a
        // single time with a no-op set, caching the result.
        if let Ok(cur) = device.temperature_threshold(TemperatureThreshold::AcousticCurr) {
            info.temp_limit_c = cur;
            info.temp_limit_min_c = st.acoustic_min.unwrap_or(TEMP_LIMIT_FLOOR);
            info.temp_limit_max_c = st.acoustic_max.unwrap_or(90);
            capture_default_temp(cur);
            let cached = *TEMP_LIMIT_SETTABLE.lock();
            let settable = match cached {
                Some(v) => v,
                None => {
                    let ok = device
                        .set_temperature_threshold(TemperatureThreshold::AcousticCurr, cur as i32)
                        .is_ok();
                    *TEMP_LIMIT_SETTABLE.lock() = Some(ok);
                    ok
                }
            };
            info.supports_temp_limit = settable;
        }

        info
    })
    .unwrap_or_default()
}

/// Apply the requested tuning changes. Each control is attempted independently;
/// successes are kept even if other controls fail. Returns `Err` only when
/// *every* requested control failed (or NVML/device init failed). The app runs
/// elevated, which is required for these mutations.
/// Async wrapper: NVML writes can be slow under GPU-tool contention — keep off UI thread.
pub async fn gpu_oc_apply(settings: GpuOcSettings) -> Result<(), String> {
    crate::win_util::run_blocking_err("gpu_oc_apply", move || gpu_oc_apply_impl(settings)).await
}

/// Synchronous body of [`gpu_oc_apply`], also called directly by the CLI probe
/// (which has no async runtime), mirroring `gpu_engine_loads_now`.
pub fn gpu_oc_apply_impl(settings: GpuOcSettings) -> Result<(), String> {
    // Read before `with_device`: nothing that could reach the NVML mutex again may run
    // inside its closure.
    let fans_page_drives = crate::fan::drives_gpu_fans();
    // All mutations run inside `with_device`; the closure returns the collapsed
    // per-control result, and `?` propagates a device-acquisition failure.
    with_device(|device| {
        // Count requested controls so we can return Err only if ALL of them failed.
        let mut requested = 0usize;
        let mut failures: Vec<String> = Vec::new();

        // --- Power limit (clamp to constraints, W -> mW) ---
        if let Some(target_w) = settings.power_limit_w {
            requested += 1;
            match device.power_management_limit_constraints() {
                Ok(c) => {
                    let target_mw = w_to_mw(target_w);
                    let clamped = clamp_u32(target_mw, c.min_limit, c.max_limit);
                    if let Err(e) = device.set_power_management_limit(clamped) {
                        failures.push(format!("power limit: {e}"));
                    }
                }
                Err(e) => failures.push(format!("power limit constraints unavailable: {e}")),
            }
        }

        // --- Temperature limit (thermal target = GPU_MAX threshold) ---
        if let Some(target_c) = settings.temp_limit_c {
            requested += 1;
            // Capture the factory thermal target BEFORE the first mutation so reset
            // can restore the true default. `gpu_oc_info` also seeds this, but on a
            // startup auto-apply path apply runs first — without this, reset would
            // have no baseline (or worse, a baseline equal to an already-applied
            // value). Read the live current threshold and store it once.
            if DEFAULT_TEMP_LIMIT.lock().is_none() {
                if let Ok(cur) = device.temperature_threshold(TemperatureThreshold::AcousticCurr) {
                    capture_default_temp(cur);
                }
            }
            let lo = device
                .temperature_threshold(TemperatureThreshold::AcousticMin)
                .unwrap_or(TEMP_LIMIT_FLOOR);
            let hi = device
                .temperature_threshold(TemperatureThreshold::AcousticMax)
                .unwrap_or(90);
            let clamped = clamp_u32(target_c, lo, hi);
            if let Err(e) =
                device.set_temperature_threshold(TemperatureThreshold::AcousticCurr, clamped as i32)
            {
                failures.push(format!("temp limit: {e}"));
            }
        }

        // --- Fan speed (clamp to FAN_SPEED_FLOOR..=100, apply to every fan) ---
        // A manual request only ever arrives via `Some(pct)`; "auto" is `None` and is
        // restored through `gpu_oc_reset`. So we never honour a manual 0% (which would
        // stop the fans entirely) — clamp up to the safe floor and cap at 100.
        if fans_page_drives {
            // The Fans page holds these fans on its own duty or curve: two writers would
            // take turns, so this page leaves them and says so.
            if settings.fan_speed_pct.is_some() {
                requested += 1;
                failures.push(
                    "风扇转速：显卡风扇正由「风扇」页的配置控制 / fan speed: the GPU fans are driven from the Fans page"
                        .into(),
                );
            }
        } else if let Some(pct) = settings.fan_speed_pct {
            requested += 1;
            let clamped = clamp_u32(pct, FAN_SPEED_FLOOR, 100);
            match device.num_fans() {
                Ok(n) if n > 0 => {
                    let mut any_ok = false;
                    let mut fan_errs: Vec<String> = Vec::new();
                    for idx in 0..n {
                        match device.set_fan_speed(idx, clamped) {
                            Ok(()) => any_ok = true,
                            Err(e) => fan_errs.push(format!("fan {idx}: {e}")),
                        }
                    }
                    // Only count fan control as failed if no fan accepted the value.
                    if any_ok {
                        MANUAL_FAN.store(true, std::sync::atomic::Ordering::SeqCst);
                        PAGE_FAN.store(true, std::sync::atomic::Ordering::SeqCst);
                    } else {
                        failures.push(format!("fan speed: {}", fan_errs.join("; ")));
                    }
                }
                Ok(_) => failures.push("fan speed: device reports no fans".into()),
                Err(e) => failures.push(format!("fan speed: num_fans failed: {e}")),
            }
        } else {
            // "Auto" (no fan value): hand back every fan the driver holds at a fixed duty,
            // whoever set it (this session, or an earlier one that exited without doing so:
            // the setting lives in the driver). It used to mean "leave as-is", which left
            // fans pinned under an Auto switch.
            use nvml_wrapper::enums::device::FanControlPolicy;
            let n = device.num_fans().unwrap_or(0);
            let pinned = MANUAL_FAN.load(std::sync::atomic::Ordering::SeqCst)
                || (0..n).any(|i| {
                    matches!(device.fan_control_policy(i), Ok(FanControlPolicy::Manual))
                });
            if pinned {
                requested += 1;
                let errs: Vec<String> = (0..n)
                    .filter_map(|i| device.set_default_fan_speed(i).err())
                    .map(|e| e.to_string())
                    .collect();
                if errs.len() < n as usize {
                    MANUAL_FAN.store(false, std::sync::atomic::Ordering::SeqCst);
                    PAGE_FAN.store(false, std::sync::atomic::Ordering::SeqCst);
                } else {
                    failures.push(format!("fan auto: {}", errs.join("; ")));
                }
            }
        }

        // --- NVAPI voltage & clock tuning (strict P-state-safe order) ---
        // Memory offset (`SetPstates20`) MUST run before `apply_core_vf` so
        // `SetPstates20` cannot wipe a custom V/F curve plateau.
        if let Some(pct) = settings.voltage_boost_pct {
            requested += 1;
            if let Err(e) = crate::nvapi_oc::set_voltage_boost_pct(pct) {
                failures.push(format!("voltage boost: {e}"));
            }
        }
        if let Some(off) = settings.mem_offset_mhz {
            requested += 1;
            if let Err(e) = crate::nvapi_oc::set_mem_offset(off) {
                failures.push(format!("mem offset: {e}"));
            }
        }
        if settings.core_offset_mhz.is_some() || settings.voltage_limit_mv.is_some() {
            requested += 1;
            if let Err(e) =
                crate::nvapi_oc::apply_core_vf(settings.core_offset_mhz, settings.voltage_limit_mv)
            {
                failures.push(format!("core / voltage curve: {e}"));
            }
        }

        apply_result(requested, failures)
    })??;
    *GPU_SNAPSHOT.lock() = Arc::new(build_gpu_info());
    Ok(())
}

/// Outcome of an apply. Every control in it was asked for by name, so ONE that did not take
/// is an error the user sees (the rest stay applied): it used to be `Ok` whenever anything
/// succeeded, and a refused fan or offset write read as "applied".
fn apply_result(requested: usize, failures: Vec<String>) -> Result<(), String> {
    if failures.is_empty() {
        return Ok(());
    }
    let all = failures.len() >= requested;
    Err(format!(
        "{}{}",
        if all { "" } else { "部分未生效 / partly applied: " },
        failures.join("; ")
    ))
}

/// Async wrapper: NVML writes off the UI thread.
pub async fn gpu_oc_reset() -> Result<(), String> {
    crate::win_util::run_blocking_err("gpu_oc_reset", gpu_oc_reset_impl).await
}

/// Reset all tuning controls to stock. Each reset is attempted independently;
/// returns `Err` only when every attempted reset failed.
/// Synchronous body of [`gpu_oc_reset`], also called directly by the CLI probe.
pub fn gpu_oc_reset_impl() -> Result<(), String> {
    with_device(|device| {
        let mut requested = 0usize;
        let mut failures: Vec<String> = Vec::new();

        // --- Reset NVAPI voltage boost, V/F curve, and clock offsets ---
        if crate::nvapi_oc::available() {
            requested += 1;
            if let Err(e) = crate::nvapi_oc::reset_voltage_and_vf() {
                failures.push(format!("reset voltage / clock offset: {e}"));
            }
        }

        // --- Reset core locked clocks (clears any lock left by older builds) ---
        requested += 1;
        if let Err(e) = device.reset_gpu_locked_clocks() {
            failures.push(format!("reset core clocks: {e}"));
        }

        // --- Reset memory locked clocks (only count it if the GPU supports it) ---
        match device.reset_mem_locked_clocks() {
            Ok(()) => requested += 1,
            Err(NvmlError::NotSupported) => { /* not supported: not a failure */ }
            Err(e) => {
                requested += 1;
                failures.push(format!("reset memory clocks: {e}"));
            }
        }

        // --- Restore default power limit ---
        requested += 1;
        match device.power_management_limit_default() {
            Ok(default_mw) => {
                if let Err(e) = device.set_power_management_limit(default_mw) {
                    failures.push(format!("restore default power limit: {e}"));
                }
            }
            Err(NvmlError::NotSupported) => {
                // No settable power limit on this part: drop the count so a GPU
                // without power-limit support isn't reported as a failed reset.
                requested -= 1;
            }
            Err(e) => failures.push(format!("default power limit unavailable: {e}")),
        }

        // --- Restore default fan curve for every fan ---
        match device.num_fans() {
            Ok(n) if n > 0 => {
                requested += 1;
                let mut any_ok = false;
                let mut fan_errs: Vec<String> = Vec::new();
                for idx in 0..n {
                    match device.set_default_fan_speed(idx) {
                        Ok(()) => any_ok = true,
                        Err(e) => fan_errs.push(format!("fan {idx}: {e}")),
                    }
                }
                if any_ok {
                    MANUAL_FAN.store(false, std::sync::atomic::Ordering::SeqCst);
                    PAGE_FAN.store(false, std::sync::atomic::Ordering::SeqCst);
                } else {
                    failures.push(format!("reset fans: {}", fan_errs.join("; ")));
                }
            }
            // No fans / not supported: nothing to reset, not counted.
            Ok(_) => {}
            Err(NvmlError::NotSupported) => {}
            Err(e) => {
                requested += 1;
                failures.push(format!("reset fans: num_fans failed: {e}"));
            }
        }

        // --- Restore factory thermal target ---
        let default_c = *DEFAULT_TEMP_LIMIT.lock();
        if let Some(default_c) = default_c {
            match device
                .set_temperature_threshold(TemperatureThreshold::AcousticCurr, default_c as i32)
            {
                Ok(()) => requested += 1,
                Err(NvmlError::NotSupported) => {}
                Err(e) => {
                    requested += 1;
                    failures.push(format!("reset temp limit: {e}"));
                }
            }
        }

        finish(requested, failures)
    })??;
    *GPU_SNAPSHOT.lock() = Arc::new(build_gpu_info());
    Ok(())
}

/// Collapse a RESET's per-control outcomes into a single result: `Ok` if nothing
/// was requested or at least one requested control succeeded; `Err` listing the
/// failures only when every one failed (a reset tries controls a card may not have).
fn finish(requested: usize, failures: Vec<String>) -> Result<(), String> {
    if requested == 0 {
        return Ok(());
    }
    if failures.len() >= requested {
        Err(failures.join("; "))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod apply_result_tests {
    use super::{apply_result, GpuOcSettings};

    // One refused control is an error naming it; it used to be `Ok` whenever anything took.
    #[test]
    fn one_refused_control_fails_the_apply() {
        assert_eq!(apply_result(0, vec![]), Ok(()));
        assert_eq!(apply_result(3, vec![]), Ok(()));
        let partly = apply_result(3, vec!["fan speed: refused".into()]).unwrap_err();
        assert!(partly.contains("partly applied") && partly.contains("fan speed: refused"));
        let all = apply_result(1, vec!["power limit: no".into()]).unwrap_err();
        assert_eq!(all, "power limit: no");
    }

    #[test]
    fn settings_serde_backwards_compatible_with_legacy_json() {
        let legacy = r#"{"powerLimitW":450.0,"coreOffsetMhz":120,"memOffsetMhz":100}"#;
        let parsed: GpuOcSettings = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.power_limit_w, Some(450.0));
        assert_eq!(parsed.core_offset_mhz, Some(120));
        assert_eq!(parsed.mem_offset_mhz, Some(100));
        assert_eq!(parsed.voltage_limit_mv, None);
        assert_eq!(parsed.voltage_boost_pct, None);

        let reserialized = serde_json::to_string(&parsed).unwrap();
        assert!(!reserialized.contains("voltageLimitMv"));
        assert!(!reserialized.contains("voltageBoostPct"));

        let with_uv = GpuOcSettings {
            voltage_limit_mv: Some(950),
            voltage_boost_pct: Some(25),
            ..parsed
        };
        let json = serde_json::to_string(&with_uv).unwrap();
        assert!(json.contains("\"voltageLimitMv\":950"));
        assert!(json.contains("\"voltageBoostPct\":25"));
        let roundtrip: GpuOcSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, with_uv);
    }
}

#[cfg(test)]
mod plausibility_tests {
    use super::{board_power_w, core_clock_ceiling, plausible_clock, plausible_power_w};

    /// Readings from the laptop's driver, one second apart: every other power
    /// read is the stale decaying figure, while the energy counter averages 18–26 W.
    #[test]
    fn stale_power_gives_way_to_the_energy_counter() {
        for (reported, energy) in [(139.5, 19.4), (139.2, 18.5), (138.0, 18.6)] {
            assert_eq!(board_power_w(reported, Some(energy)), energy, "{reported} W");
        }
        // The fresh reads stay as reported.
        for (reported, energy) in [(34.2, 24.6), (34.2, 26.3), (30.2, 24.0)] {
            assert_eq!(board_power_w(reported, Some(energy)), reported, "{reported} W");
        }
    }

    /// Where the reading and the counter agree, or the counter is missing, the
    /// reading is shown unchanged; a load step inside one second is no reason to
    /// replace it either.
    #[test]
    fn a_working_cards_power_reading_is_never_replaced() {
        for (reported, energy) in [(59.43, Some(58.0)), (450.0, Some(440.0)), (600.0, Some(310.0)), (25.0, Some(20.0))] {
            assert_eq!(board_power_w(reported, energy), reported, "{reported} W");
        }
        assert_eq!(board_power_w(539.0, None), 539.0);
    }

    /// RTX 5080 Laptop GPU, driver 610.91: rated 3090 MHz, no offset. The
    /// faulty readings are ones `nvidia-smi` printed at 0 % load in P4.
    #[test]
    fn laptop_driver_garbage_clocks_are_dropped_real_ones_kept() {
        let ceiling = core_clock_ceiling(3090, 0);
        assert_eq!(ceiling, Some(3283));
        for bad in [36_097, 22_679, 7387, 6825, 5565, 4575, 4012, 3547, 3330] {
            assert_eq!(plausible_clock(bad, ceiling), 0, "{bad} MHz");
        }
        for good in [0, 180, 990, 1837, 2400, 3090] {
            assert_eq!(plausible_clock(good, ceiling), good, "{good} MHz");
        }
    }

    /// RTX 4090 desktop: rated 3150 MHz, run with a +160 MHz core offset.
    /// Every clock it can reach, offset included, stays shown.
    #[test]
    fn desktop_overclocked_clocks_are_never_dropped() {
        let ceiling = core_clock_ceiling(3150, 160);
        assert_eq!(ceiling, Some(3506));
        for good in [210, 2610, 2900, 3150, 3310] {
            assert_eq!(plausible_clock(good, ceiling), good, "{good} MHz");
        }
        // The whole offset range on top of the maximum is still allowed.
        let full = core_clock_ceiling(3150, 1000).unwrap();
        assert!(full >= 4150);
        // A negative offset never lowers the ceiling below the rated maximum.
        assert_eq!(core_clock_ceiling(3150, -500), core_clock_ceiling(3150, 0));
    }

    #[test]
    fn unknown_maximum_filters_nothing() {
        assert_eq!(core_clock_ceiling(0, 0), None);
        assert_eq!(plausible_clock(36_097, None), 36_097);
    }

    #[test]
    fn board_power_over_one_and_a_half_limits_is_dropped() {
        let laptop = Ok((5.0, 130.0));
        for bad in [539.0, 355.49, 344.88, 196.0] {
            assert!(!plausible_power_w(bad, &laptop), "{bad} W");
        }
        for good in [0.0, 28.31, 94.0, 130.0, 160.0, 195.0] {
            assert!(plausible_power_w(good, &laptop), "{good} W");
        }
        let desktop = Ok((150.0, 600.0));
        for good in [59.43, 450.0, 600.0, 650.0, 900.0] {
            assert!(plausible_power_w(good, &desktop), "{good} W");
        }
        // No readable limit: nothing to compare against, the reading stands.
        assert!(plausible_power_w(539.0, &Err(true)));
        assert!(plausible_power_w(539.0, &Ok((0.0, 0.0))));
    }

    /// The real snapshot path on this machine's GPU at the app's 1 Hz rate:
    /// `cargo test -p corepilot-core --lib gpu::plausibility_tests::live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live() {
        for _ in 0..15 {
            let info = super::build_gpu_info();
            let mhz = |v: u32| if v > 0 { format!("{v} MHz") } else { "—".into() };
            println!(
                "shown: core {}, mem {}, power {}, temp {} °C, load {} %",
                mhz(info.graphics_clock),
                mhz(info.mem_clock),
                if info.power_valid { format!("{:.1} W", info.power_usage_w) } else { "—".into() },
                info.temperature,
                info.utilization_gpu,
            );
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}
