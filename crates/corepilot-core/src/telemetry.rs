//! Background GPU PDH telemetry collector (demand-gated & gaming-safe).
//!
//! The `\GPU Engine(*)` PDH wildcard collect enumerates 1,000+ DXGKRNL engine
//! instances across all processes and can cause 5–20 ms WDDM/DXGKRNL stalls
//! (1% low FPS drops) if run blindly every second while gaming!
//!
//! Therefore this collector is **strictly demand-gated**:
//! - When the UI is closed to tray or occluded behind a fullscreen game AND an
//!   NVIDIA GPU is already being sampled by NVML (or no UI view demands per-PID
//!   GPU engine breakdowns), this thread performs **ZERO** PDH collects and
//!   parks quietly until needed.
//! - When an unoccluded UI view actively requests per-process GPU% or per-engine
//!   charts (`touch_gpu_pdh_demand`), the thread unparks immediately and collects
//!   at 1 Hz, publishing an immutable `Arc<GpuFullSnapshot>` for O(1) reads.
//! - On non-NVIDIA GPUs without NVML, when a background consumer (desktop OSD or
//!   perf recorder) needs whole-GPU utilization while hidden, it falls back to a
//!   gentle 2 s cadence.

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, OnceLock,
};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use crate::process::{collect_gpu, GpuFullSnapshot};

static GPU_SNAPSHOT: Lazy<Mutex<Arc<GpuFullSnapshot>>> =
    Lazy::new(|| Mutex::new(Arc::new(GpuFullSnapshot::default())));

static STARTED: OnceLock<()> = OnceLock::new();
static TELEMETRY_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();
static DEMAND_EPOCH: OnceLock<Instant> = OnceLock::new();

/// Monotonic ms of the most recent active UI request for per-process / per-engine
/// PDH GPU utilization (`process::build_rows` / `process::gpu_engine_loads`).
static GPU_PDH_DEMAND_MS: AtomicU64 = AtomicU64::new(0);
static LAST_WAKE_MS: AtomicU64 = AtomicU64::new(0);

/// True once NVML is observed available (RTX/GeForce cards). When true, whole-GPU
/// utilization comes from NVML rather than PDH `\GPU Engine(*)`, so hidden/gaming
/// mode needs ZERO wildcard PDH collects.
static NVML_AVAILABLE: AtomicBool = AtomicBool::new(false);

const INTERVAL_ACTIVE: Duration = Duration::from_millis(1000);
const INTERVAL_NON_NVML_BG: Duration = Duration::from_millis(2000);
const INTERVAL_PARKED: Duration = Duration::from_secs(15);
const MIN_GAP: Duration = Duration::from_millis(100);
const DEMAND_TTL_MS: u64 = 3_500;

fn monotonic_ms() -> u64 {
    DEMAND_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Record whether NVML is currently supplying GPU metrics on this machine.
pub(crate) fn note_nvml_available(available: bool) {
    if available {
        NVML_AVAILABLE.store(true, Ordering::Relaxed);
    }
}

/// Fast, zero-syscall hint for whether `nvml.dll` is already mapped into this
/// process (loaded by `gpu.rs` on the first telemetry tick on NVIDIA systems).
fn nvml_active() -> bool {
    if NVML_AVAILABLE.load(Ordering::Relaxed) {
        return true;
    }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        if GetModuleHandleW(w!("nvml.dll")).is_ok() {
            NVML_AVAILABLE.store(true, Ordering::Relaxed);
            return true;
        }
    }
    false
}

/// Stamp active UI demand for per-PID / per-engine PDH GPU utilization.
/// Ignored when the main UI is hidden or occluded so an occluded tab can never
/// trigger DXGKRNL stalls behind a fullscreen game.
pub(crate) fn touch_gpu_pdh_demand() {
    if crate::ui_visibility::main_hidden() || crate::ui_visibility::ui_occluded() {
        return;
    }
    let now = monotonic_ms();
    let prev = GPU_PDH_DEMAND_MS.swap(now, Ordering::Relaxed);
    if now.saturating_sub(prev) > DEMAND_TTL_MS {
        wake_thread(now);
    }
}

/// Wake the telemetry thread immediately (rate-limited to avoid wake storms).
pub fn wake() {
    wake_thread(monotonic_ms());
}

fn wake_thread(now: u64) {
    let last = LAST_WAKE_MS.load(Ordering::Relaxed);
    if now.saturating_sub(last) >= 250
        && LAST_WAKE_MS
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        if let Some(t) = TELEMETRY_THREAD.get() {
            t.unpark();
        }
    }
}

/// Clone the latest GPU snapshot (O(1) `Arc` clone).
pub(crate) fn gpu_snapshot() -> Arc<GpuFullSnapshot> {
    start();
    GPU_SNAPSHOT.lock().clone()
}

fn should_collect_now() -> Option<(Duration, bool)> {
    let ui_visible = !crate::ui_visibility::main_hidden() && !crate::ui_visibility::ui_occluded();
    let now = monotonic_ms();
    let demand = GPU_PDH_DEMAND_MS.load(Ordering::Relaxed);
    let ui_demands_pdh = ui_visible && demand != 0 && now.saturating_sub(demand) <= DEMAND_TTL_MS;

    if ui_demands_pdh {
        return Some((INTERVAL_ACTIVE, true));
    }

    // Never run wildcard `\GPU Engine(*)` PDH collects while a game is in the
    // foreground on an NVIDIA system (NVML already provides GPU util/temp/power).
    if nvml_active() {
        return None;
    }

    // Non-NVIDIA fallback: only collect whole-GPU utilization when the UI is
    // visible OR a background consumer (recorder/OSD/taskbar/overlay) is active.
    if ui_visible
        || crate::perf_recorder::active_session_count() > 0
        || crate::taskbar_mon::is_enabled()
        || crate::desktop_osd::is_active_consumer()
        || crate::overlay_inject::is_active()
    {
        return Some((INTERVAL_NON_NVML_BG, false));
    }

    None
}

/// Spawn the demand-gated, supervised collector thread (idempotent).
pub fn start() {
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("corepilot-telemetry".into())
            .spawn(|| loop {
                if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    break;
                }
                let Some((interval, collect_vram)) = should_collect_now() else {
                    std::thread::park_timeout(INTERVAL_PARKED);
                    continue;
                };
                let started = Instant::now();
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    *GPU_SNAPSHOT.lock() = Arc::new(collect_gpu(collect_vram));
                }));
                if res.is_err() {
                    tracing::warn!("corepilot-telemetry tick panicked; continuing");
                }
                let elapsed = started.elapsed();
                std::thread::park_timeout(interval.saturating_sub(elapsed).max(MIN_GAP));
            });
        match spawned {
            Ok(handle) => {
                let _ = TELEMETRY_THREAD.set(handle.thread().clone());
            }
            Err(e) => {
                tracing::warn!("corepilot-telemetry thread failed to spawn: {e}");
            }
        }
    });
}
