//! Process-wide event bus for asynchronous backend → UI notifications.
//!
//! Replaces Tauri's `app.emit(...)` channel. Background workers (disk scanner,
//! fan calibration/auto-tune, perf recorder, overlay injector, self-updater,
//! store mutations) publish strongly-typed [`CoreEvent`] values onto a single
//! `tokio::sync::broadcast` channel.
//!
//! When the GPUI window is closed to the tray there are zero UI receivers and
//! [`publish`] is a single atomic check + drop (zero allocations, zero wakeups).

use once_cell::sync::Lazy;
use tokio::sync::broadcast;
pub use tokio::sync::broadcast::error::RecvError;

use crate::automation::RunRecord;
use crate::disk_scan::ScanProgress;
use crate::fan::CalibProgress;
use crate::fan_autotune::io::{AbortInfo, AutoTuneProgress};
use crate::fan_autotune::passive::PassiveAdjustment;
use crate::overlay_inject::OverlayStatus;
use crate::store::PerfSessionMeta;

/// Logical store slice that changed (so open GPUI views can re-read only what
/// they care about).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreSection {
    Settings,
    Groups,
    Osd,
    OsdTargets,
    RecordTargets,
    PerfHistory,
    FanProfiles,
    FanAutotune,
    GpuProfiles,
    Tweaks,
    Ui,
}

/// Strongly-typed backend events broadcast to any open GPUI views.
#[derive(Debug, Clone)]
pub enum CoreEvent {
    DiskScanProgress(ScanProgress),
    FanCalibProgress(CalibProgress),
    FanAutotuneProgress(AutoTuneProgress),
    FanAutotuneAborted(AbortInfo),
    FanAutotunePassive(PassiveAdjustment),
    PerfSessionSaved(Box<PerfSessionMeta>),
    OverlayStatusChanged(Option<OverlayStatus>),
    UpdateProgress {
        downloaded: u64,
        total: Option<u64>,
    },
    UpdateState {
        phase: String,
        error: Option<String>,
    },
    StoreChanged(StoreSection),
    GpuStartupStatusChanged,
    /// Emitted when disabling the core scheduler automatically restores
    /// previously managed PIDs back to full-core affinity.
    AffinityRestored {
        restored: usize,
        failed: usize,
    },
    /// Emitted whenever a background Cron automation job completes.
    AutomationRun(RunRecord),
}

const BUS_CAPACITY: usize = 256;

static BUS: Lazy<broadcast::Sender<CoreEvent>> = Lazy::new(|| {
    let (tx, _rx) = broadcast::channel(BUS_CAPACITY);
    tx
});

/// Publish an event to all active subscribers. O(1) no-op when nobody is
/// listening (e.g. window closed to tray).
pub fn publish(event: CoreEvent) {
    if BUS.receiver_count() > 0 {
        let _ = BUS.send(event);
    }
}

/// Subscribe to future [`CoreEvent`] messages.
pub fn subscribe() -> broadcast::Receiver<CoreEvent> {
    BUS.subscribe()
}
