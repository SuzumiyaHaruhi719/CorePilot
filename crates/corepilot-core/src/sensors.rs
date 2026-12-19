//! System telemetry sampler: GPU utilization/VRAM (PDH + DXGI), disk activity
//! and throughput (PDH PhysicalDisk), network throughput (sysinfo), and live CPU
//! clock (PDH `% Processor Performance` scaled by the base MHz from the registry).
//!
//! State is kept internally in a `Lazy<Mutex<Sampler>>` so `sample()` can be
//! called repeatedly (~every 1.5s) without touching `AppState`. PDH queries are
//! opened once and re-collected on each call; the first call may read zero for
//! rate-based counters (PDH needs two samples) — that is expected.
//!
//! Fields that require a hardware sensor driver (CPU/GPU power and temperature)
//! are supplied by the `sensord` sidecar (LibreHardwareMonitor), spawned once on
//! the first `sample()` and read on a background thread. If the sidecar is
//! missing or fails to start, those four fields stay `None`, except CPU package
//! power / temperature, which then come from Windows' own counters where it has
//! them (`cpu_fallback`; never on a machine where the sidecar delivers them).
//! Any data source that fails to initialize or read is left `None` and never
//! fabricated.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use sysinfo::Networks;

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};

/// PDH success return code (`ERROR_SUCCESS`).
const PDH_SUCCESS: u32 = 0;
/// `DXGI_ADAPTER_FLAG_SOFTWARE` raw bit, used to skip the Microsoft Basic Render adapter.
const DXGI_SOFTWARE_FLAG: u32 = DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32;

fn serialize_arc_vec<S, T>(v: &Arc<Vec<T>>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
    T: Serialize,
{
    v.as_slice().serialize(serializer)
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SensorSample {
    pub gpu_pct: Option<f32>,        // overall GPU utilization %, 0..100
    pub gpu_name: Option<String>,    // primary adapter description
    pub vram_used: Option<u64>,      // dedicated VRAM used, bytes
    pub vram_total: Option<u64>,     // dedicated VRAM total, bytes
    pub disk_pct: Option<f32>,       // disk active time %, 0..100 (cap at 100)
    pub disk_read: Option<u64>,      // bytes/sec
    pub disk_write: Option<u64>,     // bytes/sec
    pub net_up: Option<u64>,         // bytes/sec
    pub net_down: Option<u64>,       // bytes/sec
    pub cpu_power: Option<f32>,      // watts
    pub gpu_power: Option<f32>,      // watts
    pub cpu_temp: Option<f32>,       // °C
    pub gpu_temp: Option<f32>,       // °C
    pub cpu_clock: Option<f64>,      // live CPU clock, MHz (base × % perf)
    /// Deep SMU/CPU sensors (per-core clk, CCD temp, voltages, TDC/EDC…).
    /// Shared via `Arc` so every 1.5s `sample()` does an O(1) refcount bump
    /// instead of deep-cloning ~120 heap-allocated `CpuSensor` structs.
    #[serde(serialize_with = "serialize_arc_vec")]
    pub cpu_sensors: Arc<Vec<CpuSensor>>,
}

/// A PDH query handle plus the counters opened against it. PDH handles are raw
/// pointers (`!Send`), so we wrap the sampler and only ever touch it behind the
/// module's mutex.
struct PdhQuery {
    query: PDH_HQUERY,
    disk_read: PDH_HCOUNTER,
    disk_write: PDH_HCOUNTER,
    disk_time: PDH_HCOUNTER,
    gpu_mem: Option<PDH_HCOUNTER>, // wildcard array: \GPU Adapter Memory(*)\Dedicated Usage
    // Live CPU clock: `% Processor Performance` is the % of the CPU's nominal/base
    // frequency and exceeds 100% under turbo/boost. Like the disk rate counters it
    // is averaged over two collects, so it shares this query's per-sample cadence.
    cpu_perf: Option<PDH_HCOUNTER>, // \Processor Information(_Total)\% Processor Performance
    cpu_freq: Option<PDH_HCOUNTER>, // \Processor Information(_Total)\Processor Frequency (base MHz fallback)
}

/// Latest power/temperature readings produced by the `sensord` sidecar.
///
/// The sidecar (LibreHardwareMonitor) is the only source of these four values;
/// everything stays `None` until/unless a reader thread parses a line for it.
/// Unlike `Sampler`, this state is plain `Send + Sync` data so the background
/// reader thread can update it directly behind its own mutex.
#[derive(Default, Clone, Copy)]
struct SidecarReadings {
    cpu_power: Option<f32>,
    gpu_power: Option<f32>,
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    received_at: Option<Instant>,
}

/// Shared, thread-safe store for the most recent sidecar readings.
static SIDECAR: Lazy<Mutex<SidecarReadings>> = Lazy::new(|| Mutex::new(SidecarReadings::default()));

/// One deep CPU sensor from the sidecar's `cpu` array (per-core clock, CCD temp,
/// VDDCR / SoC voltage, package power, TDC / EDC, … — many SMU-sourced). Read-only.
#[derive(Serialize, Clone)]
pub struct CpuSensor {
    pub name: String,
    /// LHM SensorType: Power | Voltage | Clock | Current | Temperature | Load | Factor.
    pub kind: String,
    pub value: Option<f32>,
}

/// Shared empty sentinel so `sidecar_gone()` and `deep 0` never allocate.
static EMPTY_CPU_SENSORS: Lazy<Arc<Vec<CpuSensor>>> = Lazy::new(|| Arc::new(Vec::new()));

/// Shared store of the most recent deep CPU sensors (kept out of the `Copy`
/// `SidecarReadings` so that stays a cheap value type, and wrapped in `Arc`
/// so `sample()` clones a pointer instead of ~120 `CpuSensor` strings).
static CPU_SENSORS: Lazy<Mutex<Arc<Vec<CpuSensor>>>> =
    Lazy::new(|| Mutex::new(Arc::clone(&EMPTY_CPU_SENSORS)));

/// One sidecar line (parsed once by `crate::sidecar`): pick out the power/temp
/// readings and the deep CPU sensor array.
pub(crate) fn ingest(json: &serde_json::Value) {
    if let Some(readings) = parse_sidecar_line(json) {
        *SIDECAR.lock() = SidecarReadings {
            received_at: Some(Instant::now()),
            ..readings
        };
    }
    crate::cpu_fallback::note_sidecar_line(json);
    if let Some(cs) = deep_cpu_sensors(json) {
        let mut slot = CPU_SENSORS.lock();
        if cs.is_empty() {
            if !slot.is_empty() {
                *slot = Arc::clone(&EMPTY_CPU_SENSORS);
            }
        } else {
            *slot = Arc::new(cs);
        }
    }
}

/// The sidecar exited: readings go to unavailable ("—") rather than stale.
pub(crate) fn sidecar_gone() {
    *SIDECAR.lock() = SidecarReadings::default();
    *CPU_SENSORS.lock() = Arc::clone(&EMPTY_CPU_SENSORS);
}

/// Backwards-compatible delegate to [`crate::sidecar::refresh_interval`].
pub fn refresh_sidecar_interval() {
    crate::sidecar::refresh_interval();
}

/// Backwards-compatible delegate to [`crate::sidecar::pid`].
pub fn sidecar_pid() -> Option<u32> {
    crate::sidecar::pid()
}

/// Backwards-compatible delegate to [`crate::sidecar::ensure`].
pub fn ensure_sidecar() {
    crate::sidecar::ensure();
}

/// Parse one compact JSON line from the sidecar into [`SidecarReadings`].
///
/// Expected shape (any field may be `null`):
/// `{"cpuPower":<num|null>,"cpuTemp":<num|null>,"gpuPower":<num|null>,"gpuTemp":<num|null>}`
/// Returns `None` if the line isn't valid JSON; unknown/missing fields become `None`.
fn parse_sidecar_line(json: &serde_json::Value) -> Option<SidecarReadings> {
    // Accept JSON numbers; reject NaN/inf and non-finite via f64 -> f32.
    let field = |key: &str| -> Option<f32> {
        let v = json.get(key)?;
        if v.is_null() {
            return None;
        }
        let n = v.as_f64()?;
        if n.is_finite() {
            Some(n as f32)
        } else {
            None
        }
    };

    Some(SidecarReadings {
        cpu_power: field("cpuPower"),
        gpu_power: field("gpuPower"),
        cpu_temp: field("cpuTemp"),
        gpu_temp: field("gpuTemp"),
        received_at: None,
    })
}

/// Parse the `cpu` array (deep SMU/CPU sensors) from a sidecar JSON line.
/// Returns `None` if the line isn't valid JSON or has no `cpu` array.
fn parse_cpu_sensors(json: &serde_json::Value) -> Option<Vec<CpuSensor>> {
    let arr = json.get("cpu")?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        let kind = item
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let value = item
            .get("value")
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite())
            .map(|n| n as f32);
        out.push(CpuSensor { name, kind, value });
    }
    Some(out)
}

/// The deep CPU sensors of one sidecar line. A line from LibreHardwareMonitor
/// without ring-0 access (no PawnIO driver: package power AND Tctl exactly 0)
/// keeps only its loads, which come from Windows; its clocks, VIDs, rail
/// voltages, powers and temperatures are placeholders (0, or a fixed 1.55 V),
/// and are shown as missing rather than as readings. Any other line is
/// returned exactly as parsed.
fn deep_cpu_sensors(json: &serde_json::Value) -> Option<Vec<CpuSensor>> {
    let mut sensors = parse_cpu_sensors(json)?;
    if crate::cpu_fallback::line_without_driver(json) {
        sensors.retain(|s| s.kind == "Load");
    }
    Some(sensors)
}

/// Latest deep CPU sensors parsed from the sidecar (O(1) `Arc` clone).
pub fn cpu_sensors_arc() -> Arc<Vec<CpuSensor>> {
    Arc::clone(&CPU_SENSORS.lock())
}

/// Latest deep CPU sensors parsed from the sidecar (empty until one arrives or
/// if no hardware-sensor driver is available).
pub fn cpu_sensors() -> Vec<CpuSensor> {
    (**CPU_SENSORS.lock()).clone()
}

/// How old a sidecar reading may be and still count. A hung sidecar left the
/// last values in place for up to the watchdog's patience, and the auto-tune's
/// runaway check — running a 100 % synthetic load — read that frozen CPU temp.
const READING_MAX_AGE: Duration = Duration::from_secs(5);

/// Latest power/temperature readings as (cpu_temp, cpu_power, gpu_temp,
/// gpu_power). CPU fields come from the sidecar and drop to `None` once older
/// than [`READING_MAX_AGE`]. GPU fields prefer the sidecar when present (non-
/// NVIDIA) and fall back to NVML (`--no-gpu` omits GPU from `sensord`).
pub fn latest_readings() -> (Option<f32>, Option<f32>, Option<f32>, Option<f32>) {
    let s = *SIDECAR.lock();
    let fresh = s
        .received_at
        .is_some_and(|t| t.elapsed() <= READING_MAX_AGE);
    let cpu_t = fresh.then_some(s.cpu_temp).flatten();
    let cpu_p = fresh.then_some(s.cpu_power).flatten();
    let sidecar_gpu_t = fresh.then_some(s.gpu_temp).flatten();
    let sidecar_gpu_p = fresh.then_some(s.gpu_power).flatten();
    let (nvml_t, nvml_p) = if sidecar_gpu_t.is_none() || sidecar_gpu_p.is_none() {
        crate::gpu::gpu_temp_power()
    } else {
        (None, None)
    };
    (
        cpu_t,
        cpu_p,
        sidecar_gpu_t.or(nvml_t),
        sidecar_gpu_p.or(nvml_p),
    )
}

/// Persistent sampler state.
struct Sampler {
    /// PDH query; `None` if PDH failed to initialize (then all PDH fields stay None).
    pdh: Option<PdhQuery>,
    /// Network counters; cumulative byte totals from the previous sample, per interface.
    networks: Networks,
    prev_net: HashMap<String, (u64, u64)>, // name -> (total_received, total_transmitted)
    /// Timestamp of the previous sample, for computing per-second rates.
    last_instant: Option<Instant>,
    /// Cached DXGI adapter info (name + dedicated VRAM); queried once.
    gpu_name: Option<String>,
    vram_total: Option<u64>,
    dxgi_done: bool,
    /// Cached CPU base/nominal clock (MHz); resolved once (registry, else PDH).
    base_mhz: Option<f64>,
    base_mhz_done: bool,
}

// SAFETY: the PDH handles inside `Sampler` are raw pointers and thus not `Send`
// by default. We only ever access `Sampler` from behind the module-global mutex
// below, and the handles are used solely on whichever thread holds that lock.
// PDH queries are documented as usable across threads when externally
// synchronized, which the mutex guarantees.
unsafe impl Send for Sampler {}

static SAMPLER: Lazy<Mutex<Sampler>> = Lazy::new(|| {
    Mutex::new(Sampler {
        pdh: PdhQuery::open(),
        networks: Networks::new_with_refreshed_list(),
        prev_net: HashMap::new(),
        last_instant: None,
        gpu_name: None,
        vram_total: None,
        dxgi_done: false,
        base_mhz: None,
        base_mhz_done: false,
    })
});

/// Convert a Rust `&str` into a NUL-terminated UTF-16 buffer for PCWSTR args.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl PdhQuery {
    /// Open a PDH query and add all English counters. Returns `None` if the
    /// query or the essential (disk) counters cannot be created.
    fn open() -> Option<PdhQuery> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != PDH_SUCCESS {
                return None;
            }

            let add = |path: &str| -> Option<PDH_HCOUNTER> {
                let buf = wide(path);
                let mut counter = PDH_HCOUNTER::default();
                let rc = PdhAddEnglishCounterW(query, PCWSTR(buf.as_ptr()), 0, &mut counter);
                if rc == PDH_SUCCESS {
                    Some(counter)
                } else {
                    None
                }
            };

            // Disk counters are the baseline; if they fail, abandon the query.
            let disk_read = add(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec");
            let disk_write = add(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec");
            let disk_time = add(r"\PhysicalDisk(_Total)\% Disk Time");

            let (Some(disk_read), Some(disk_write), Some(disk_time)) =
                (disk_read, disk_write, disk_time)
            else {
                // Essential counters missing: close the query we opened above so
                // its handle isn't leaked, then report PDH as unavailable.
                let _ = PdhCloseQuery(query);
                return None;
            };

            // VRAM usage is optional (counter name varies by driver/OS build).
            let gpu_mem = add(r"\GPU Adapter Memory(*)\Dedicated Usage");

            // CPU clock is optional too (graceful None if either counter is
            // missing): live % of base frequency, plus the static base-MHz
            // fallback counter used only if the registry `~MHz` read fails.
            let cpu_perf = add(r"\Processor Information(_Total)\% Processor Performance");
            let cpu_freq = add(r"\Processor Information(_Total)\Processor Frequency");

            // Prime the query so the first user-facing sample has a baseline.
            let _ = PdhCollectQueryData(query);

            Some(PdhQuery {
                query,
                disk_read,
                disk_write,
                disk_time,
                gpu_mem,
                cpu_perf,
                cpu_freq,
            })
        }
    }
}

/// Read a single scalar PDH counter as `f64` (PDH_FMT_DOUBLE). Returns `None`
/// on any error or invalid data.
unsafe fn read_scalar(counter: PDH_HCOUNTER) -> Option<f64> {
    let mut value = PDH_FMT_COUNTERVALUE::default();
    let rc = PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, None, &mut value);
    if rc != PDH_SUCCESS {
        return None;
    }
    // CStatus must be valid for the union value to be meaningful.
    if value.CStatus != PDH_SUCCESS {
        return None;
    }
    Some(value.Anonymous.doubleValue)
}

/// Read all instances of a wildcard PDH counter array as doubles. Returns the
/// list of per-instance values (instances with invalid status are skipped).
unsafe fn read_array(counter: PDH_HCOUNTER) -> Option<Vec<f64>> {
    // First call with a zero-sized buffer to learn the required size.
    let mut size: u32 = 0;
    let mut count: u32 = 0;
    let rc = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
    if rc != PDH_MORE_DATA || size == 0 {
        return None;
    }

    // Allocate a byte buffer of the requested size and reinterpret as items.
    let mut bytes = vec![0u8; size as usize];
    let items_ptr = bytes.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    let rc = PdhGetFormattedCounterArrayW(
        counter,
        PDH_FMT_DOUBLE,
        &mut size,
        &mut count,
        Some(items_ptr),
    );
    if rc != PDH_SUCCESS {
        return None;
    }

    let items = std::slice::from_raw_parts(items_ptr, count as usize);
    let mut out = Vec::with_capacity(count as usize);
    for item in items {
        if item.FmtValue.CStatus == PDH_SUCCESS {
            out.push(item.FmtValue.Anonymous.doubleValue);
        }
    }
    Some(out)
}

/// Read the CPU's base/nominal clock (MHz) from the registry value `~MHz`
/// (REG_DWORD) under `HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0`.
///
/// This is the same static base frequency Task Manager scales by `% Processor
/// Performance` to show the live "Speed". Returns `None` on any failure (key or
/// value missing, wrong type) so the caller can fall back to the PDH counter.
/// Note: CPU 0 is read on multi-socket systems, matching Task Manager.
fn read_base_mhz() -> Option<f64> {
    let sub = wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
    let value = wide("~MHz");
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        )
    };
    // RegGetValueW returns ERROR_SUCCESS on success; reject a zero/garbage value.
    if rc == ERROR_SUCCESS && data > 0 {
        Some(data as f64)
    } else {
        None
    }
}

/// Query DXGI once for the primary adapter's description and dedicated VRAM.
/// Picks the hardware adapter with the largest `DedicatedVideoMemory`, skipping
/// software adapters (Microsoft Basic Render Driver).
fn query_dxgi() -> (Option<String>, Option<u64>) {
    unsafe {
        let factory: IDXGIFactory1 = match CreateDXGIFactory1() {
            Ok(f) => f,
            Err(_) => return (None, None),
        };

        let mut best_name: Option<String> = None;
        let mut best_vram: Option<u64> = None;
        let mut best_bytes: u64 = 0;

        let mut index = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            // Skip the software/basic-render adapter.
            if desc.Flags & DXGI_SOFTWARE_FLAG != 0 {
                continue;
            }
            let vram = desc.DedicatedVideoMemory as u64;
            if best_name.is_none() || vram > best_bytes {
                best_bytes = vram;
                // Description is a fixed [u16; 128]; trim at first NUL.
                let end = desc
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.Description.len());
                let name = String::from_utf16_lossy(&desc.Description[..end])
                    .trim()
                    .to_string();
                best_name = if name.is_empty() { None } else { Some(name) };
                best_vram = Some(vram);
            }
        }

        (best_name, best_vram)
    }
}

/// Sample current telemetry. Maintains its own persistent state; safe to call
/// repeatedly. Any field whose source is unavailable is left `None`.
pub fn sample() -> SensorSample {
    // Launch the hardware-sensor sidecar on first call (no-op thereafter). If it
    // is missing or fails to start, power/temperature simply stay `None`.
    crate::sidecar::ensure();

    let mut s = SAMPLER.lock();
    let mut out = SensorSample::default();

    // --- DXGI adapter (cached after first successful/attempted query) ---
    if !s.dxgi_done {
        let (name, vram) = query_dxgi();
        s.gpu_name = name;
        s.vram_total = vram;
        s.dxgi_done = true;
    }
    out.gpu_name = s.gpu_name.clone();
    out.vram_total = s.vram_total;

    // --- Network throughput (bytes/sec) via sysinfo cumulative totals ---
    s.networks.refresh(true);
    let now = Instant::now();
    let elapsed = s
        .last_instant
        .map(|prev| now.duration_since(prev).as_secs_f64())
        .unwrap_or(0.0);

    let mut cur_net: HashMap<String, (u64, u64)> = HashMap::new();
    let mut up_delta: u64 = 0;
    let mut down_delta: u64 = 0;
    for (name, data) in s.networks.iter() {
        let rx = data.total_received();
        let tx = data.total_transmitted();
        if let Some(&(prev_rx, prev_tx)) = s.prev_net.get(name) {
            down_delta = down_delta.saturating_add(rx.saturating_sub(prev_rx));
            up_delta = up_delta.saturating_add(tx.saturating_sub(prev_tx));
        }
        cur_net.insert(name.clone(), (rx, tx));
    }
    s.prev_net = cur_net;

    // Only emit a rate once we have a positive elapsed interval (second call on).
    if elapsed > 0.0 {
        out.net_down = Some((down_delta as f64 / elapsed) as u64);
        out.net_up = Some((up_delta as f64 / elapsed) as u64);
    } else {
        out.net_down = Some(0);
        out.net_up = Some(0);
    }
    s.last_instant = Some(now);

    let ui_visible = !crate::ui_visibility::main_hidden() && !crate::ui_visibility::ui_occluded();
    let recording = crate::perf_recorder::active_session_count() > 0;
    // Skip wildcard `\GPU Adapter Memory(*)\Dedicated Usage` PDH array reads
    // when the main UI is hidden/occluded and NVML is available (all overlays,
    // taskbar monitor, and perf_recorder prefer NVML VRAM directly).
    let read_pdh_vram = ui_visible || !crate::gpu::has_nvml();

    // --- PDH counters (disk + GPU + CPU clock) ---
    // CPU-clock pieces read inside the (immutable) `s.pdh` borrow below, then
    // applied to `out`/the base-MHz cache afterward.
    let mut resolved_base_mhz: Option<f64> = None;
    let mut base_mhz_resolved = false;
    let mut cpu_perf_pct: Option<f64> = None;
    if let Some(pdh) = s.pdh.as_ref() {
        unsafe {
            // A single collect updates every counter on the query.
            if PdhCollectQueryData(pdh.query) == PDH_SUCCESS {
                out.disk_read = read_scalar(pdh.disk_read).map(|v| v.max(0.0) as u64);
                out.disk_write = read_scalar(pdh.disk_write).map(|v| v.max(0.0) as u64);
                out.disk_pct = read_scalar(pdh.disk_time).map(|v| (v.max(0.0) as f32).min(100.0));

                // VRAM used: sum dedicated usage across adapter-memory instances.
                if read_pdh_vram {
                    if let Some(mem) = pdh.gpu_mem {
                        if let Some(values) = read_array(mem) {
                            let sum: f64 = values.iter().filter(|v| v.is_finite() && **v >= 0.0).sum();
                            out.vram_used = Some(sum as u64);
                        }
                    }
                }

                // Live CPU clock (MHz), the way Task Manager derives "Speed":
                // base_MHz × (% Processor Performance / 100). The percentage is
                // averaged over the two most recent collects (this query's normal
                // cadence) and exceeds 100% under turbo/boost. Resolve the base
                // MHz once: registry `~MHz` first, else the static PDH frequency
                // counter as a fallback. Reads happen here (counters are freshly
                // collected); the cache write-back is below to satisfy the borrow
                // checker, since `s` is borrowed immutably by `s.pdh` above.
                if !s.base_mhz_done {
                    resolved_base_mhz = read_base_mhz().or_else(|| {
                        pdh.cpu_freq
                            .and_then(|c| read_scalar(c))
                            .filter(|v| *v > 0.0)
                    });
                    base_mhz_resolved = true;
                }
                cpu_perf_pct = pdh.cpu_perf.and_then(|c| read_scalar(c));
            }
        }
    }

    // Whole-GPU utilization: on NVIDIA prefer NVML `util_gpu` below (since
    // `telemetry` parks on NVIDIA outside the Task Manager GPU Engines view),
    // falling back to `telemetry::gpu_snapshot().engine.aggregate` on AMD/Intel.
    let pdh_gpu_pct = crate::telemetry::gpu_snapshot().engine.aggregate;

    // Apply the once-resolved base MHz and compute the live clock. Done outside
    // the `s.pdh` borrow above (which is immutable) so we can mutate the cache.
    if base_mhz_resolved {
        s.base_mhz = resolved_base_mhz;
        s.base_mhz_done = true;
    }
    if let (Some(base), Some(perf)) = (s.base_mhz, cpu_perf_pct) {
        if perf.is_finite() && perf >= 0.0 {
            out.cpu_clock = Some(base * perf / 100.0);
        }
    }

    // Release SAMPLER before any GPU/driver call: NVML reads must NEVER run while
    // holding the telemetry lock, or a slow NVML call (e.g. under Armoury Crate /
    // AURA contention) would stall every other get_sensors behind this one. `s` is
    // unused from here on, so this only makes the existing drop explicit + earlier.
    drop(s);

    // CPU power/temperature come from the `sensord` sidecar (LibreHardwareMonitor
    // reading MSRs); NVML can't read those. GPU power/temperature/utilization
    // prefer NVML so Orbital Hub / HistoryRings / StatusBar stay consistent with
    // the GPU tab (and keep live GPU% when `telemetry` PDH is parked on NVIDIA).
    // When idle in tray (not visible and not recording), read the cached NVML
    // light snapshot without stamping demand so `corepilot-gpu-nvml` stays parked
    // unless an active consumer (taskbar plate / OSD) explicitly polls GPU info.
    {
        let readings = *SIDECAR.lock();
        let fresh = readings
            .received_at
            .map(|t| t.elapsed() <= Duration::from_secs(10))
            .unwrap_or(false);
        out.cpu_power = fresh.then_some(readings.cpu_power).flatten();
        out.cpu_temp = fresh.then_some(readings.cpu_temp).flatten();
        let (nvml_temp, nvml_power, nvml_util) = if ui_visible || recording {
            crate::gpu::gpu_light_telemetry()
        } else {
            crate::gpu::gpu_light_telemetry_cached()
        };
        out.gpu_temp = nvml_temp.or_else(|| fresh.then_some(readings.gpu_temp).flatten());
        out.gpu_power = nvml_power.or_else(|| fresh.then_some(readings.gpu_power).flatten());
        out.gpu_pct = nvml_util.or(pdh_gpu_pct);
    }

    // Only where sensord has never delivered CPU package power / temperature
    // this session (it cannot start, or runs without its driver): Windows' own
    // Energy Meter and ACPI thermal zone. A no-op wherever sensord works.
    crate::cpu_fallback::apply(&mut out.cpu_power, &mut out.cpu_temp);

    out.cpu_sensors = cpu_sensors_arc();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_line(text: &str) -> serde_json::Value {
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    }

    fn as_tuples(v: &[CpuSensor]) -> Vec<(String, String, Option<f32>)> {
        v.iter()
            .map(|s| (s.name.clone(), s.kind.clone(), s.value))
            .collect()
    }

    #[test]
    fn deep_sensors_of_a_working_sidecar_are_passed_through_unchanged() {
        let json = first_line(include_str!("testdata/sensord_desktop_9950x3d.jsonl"));
        let parsed = parse_cpu_sensors(&json).unwrap();
        let deep = deep_cpu_sensors(&json).unwrap();
        assert!(parsed.len() > 100);
        assert_eq!(as_tuples(&deep), as_tuples(&parsed));
    }

    #[test]
    fn deep_sensors_without_the_driver_keep_only_windows_loads() {
        let json = first_line(include_str!("testdata/sensord_laptop_hx370_no_pawnio.jsonl"));
        let parsed = parse_cpu_sensors(&json).unwrap();
        assert!(parsed.iter().any(|s| s.kind == "Voltage" && s.value == Some(1.55)));
        let deep = deep_cpu_sensors(&json).unwrap();
        assert!(!deep.is_empty());
        assert!(deep.iter().all(|s| s.kind == "Load"));
        assert_eq!(
            deep.len(),
            parsed.iter().filter(|s| s.kind == "Load").count()
        );
    }

    /// The whole `sample()` path on this machine, sensord included. Copy
    /// `binaries/sensord-x86_64-pc-windows-msvc.exe` to the test binary's folder
    /// as `sensord.exe` first, or leave it out for the "sensord cannot start" path:
    /// `cargo test -p corepilot-core --lib sensors::tests::live_sample -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_sample() {
        for tick in 0..12 {
            let s = sample();
            println!(
                "t={:>4.1}s sensord pid {:?}, start failures {}: CPU {:?} W {:?} °C | \
                 GPU {:?} W {:?} °C | CPU clock {:?} MHz | deep sensors {}",
                tick as f32 * 1.5,
                crate::sidecar::pid(),
                crate::sidecar::start_failures(),
                s.cpu_power,
                s.cpu_temp,
                s.gpu_power,
                s.gpu_temp,
                s.cpu_clock.map(f64::round),
                s.cpu_sensors.len(),
            );
            std::thread::sleep(Duration::from_millis(1500));
        }
        crate::sidecar::graceful_stop(Duration::from_secs(3));
    }
}
