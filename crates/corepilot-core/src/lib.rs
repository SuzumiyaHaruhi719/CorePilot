//! CorePilot native Rust backend & 24/7 headless daemon crate.
//!
//! Zero Tauri / WebView2 dependencies. Exposes hardware sampling, ETW present
//! FPS, AMD SMU & NVIDIA NVML/NVAPI tuning, motherboard fan engine & auto-tune,
//! NTFS MFT disk space analyzer, crash-safe zustand-compatible persistence,
//! native Win32/Direct2D taskbar & desktop OSD overlays, in-game DLL overlay
//! injector, system tray + global hotkeys, and the headless [`CoreRuntime`].

use std::sync::atomic::AtomicBool;

pub mod affinity;
pub mod automation;
pub mod compositor_health;
mod cpu_fallback;
pub mod debug_log;
pub mod desktop_osd;
pub mod disk_scan;
pub mod disk_scan_mft;
pub mod error;
pub mod events;
pub mod fan;
pub mod fan_autotune;
pub mod fps;
pub mod game_library;
pub mod gpu;
pub mod gpu_guard;
pub mod gpu_load;
pub mod hitch_probe;
pub mod inject;
pub mod load_gen;
pub mod netfix;
pub mod nvapi_oc;
pub mod optimize;
pub mod overlay;
pub mod overlay_inject;
pub mod perf_recorder;
pub mod persist;
pub mod process;
pub mod process_icon;
pub mod rtss_osd;
pub mod runtime;
pub mod sampler;
pub mod sensors;
pub mod serde_u64;
pub mod sidecar;
pub mod smu;
pub mod state;
pub mod store;
pub mod sysmon;
pub mod taskbar_mon;
pub mod telemetry;
pub mod topology;
pub mod tweaks;
pub mod ui_visibility;
pub mod updater;
pub mod win_util;
pub mod winsvc;

/// Global process-exit flag checked by all resident daemon threads and Win32
/// message loops so teardown is fast, clean, and race-free.
pub static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

// Ergonomic top-level re-exports for `corepilot-ui`.
pub use error::{CoreError, CoreResult};
pub use events::{CoreEvent, StoreSection};
pub use runtime::{CoreRuntime, GpuOcBlock, SessionState, StartupError, UiCommand};
pub use state::AppState;
pub use store::StoreBundle;
