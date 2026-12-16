//! Shared navigation model & application-wide runtime seam for `corepilot-ui`.

use std::sync::Arc;

use corepilot_core::{CoreRuntime, StoreBundle};
use corepilot_theme::ef::EfTone;
use corepilot_theme::{EndfieldMode, FxTier, Lang};
use gpui_kit::{AnyWindowHandle, App, Global, SharedString};

/// Top-level 5 spatial chambers of CorePilot.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum SpatialChamber {
    /// Chamber 0: Floating Holographic Orbital Command Terminal.
    #[default]
    Orbital,
    /// Chamber 1: Hardware 3D Architectural Cyclorama (`CPU`, `GPU`, `Fans`, `SMU`).
    HardwareBay,
    /// Chamber 2: Full-Stage 3D Telemetry Matrix + Virtualized Task Manager + Live Perf + Game Reports.
    ControlNexus,
    /// Chamber 3: Storage Topography MFT Realtime Disk Space Treemap.
    StorageTopography,
    /// Chamber 4: Frosted Glass Settings, Tactical OSD/Taskbar Designer, Quick & Deep Optimize.
    ProtocolsOverlay,
}

impl SpatialChamber {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Orbital => "00",
            Self::HardwareBay => "01",
            Self::ControlNexus => "02",
            Self::StorageTopography => "03",
            Self::ProtocolsOverlay => "04",
        }
    }

    pub const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Orbital, Lang::Zh) => "中枢",
            (Self::Orbital, Lang::En) => "ORBITAL",
            (Self::HardwareBay, Lang::Zh) => "硬件整备",
            (Self::HardwareBay, Lang::En) => "HARDWARE",
            (Self::ControlNexus, Lang::Zh) => "实时中枢",
            (Self::ControlNexus, Lang::En) => "NEXUS",
            (Self::StorageTopography, Lang::Zh) => "存储地形",
            (Self::StorageTopography, Lang::En) => "STORAGE",
            (Self::ProtocolsOverlay, Lang::Zh) => "系统协议",
            (Self::ProtocolsOverlay, Lang::En) => "PROTOCOLS",
        }
    }

    pub const fn en_subtitle(self) -> &'static str {
        match self {
            Self::Orbital => "ORBITAL COMMAND DECK",
            Self::HardwareBay => "HARDWARE CONFIGURATION BAY",
            Self::ControlNexus => "REALTIME CONTROL NEXUS",
            Self::StorageTopography => "STORAGE TOPOGRAPHY",
            Self::ProtocolsOverlay => "SYSTEM PROTOCOLS & SETTINGS",
        }
    }
}

/// Hardware "Operator" units inside `HardwareBay` (modeled on Endfield Operator Carousel).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum HardwareUnit {
    #[default]
    CpuCores,
    GpuEngine,
    ThermalFans,
    AmdSmu,
}

impl HardwareUnit {
    pub const ALL: [Self; 4] = [Self::CpuCores, Self::GpuEngine, Self::ThermalFans, Self::AmdSmu];

    pub const fn index(self) -> usize {
        match self {
            Self::CpuCores => 0,
            Self::GpuEngine => 1,
            Self::ThermalFans => 2,
            Self::AmdSmu => 3,
        }
    }

    pub const fn from_index(ix: usize) -> Self {
        match ix {
            0 => Self::CpuCores,
            1 => Self::GpuEngine,
            2 => Self::ThermalFans,
            _ => Self::AmdSmu,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::CpuCores => "01",
            Self::GpuEngine => "02",
            Self::ThermalFans => "03",
            Self::AmdSmu => "04",
        }
    }

    pub const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::CpuCores, Lang::Zh) => "核心矩阵",
            (Self::CpuCores, Lang::En) => "CPU CORES",
            (Self::GpuEngine, Lang::Zh) => "图形核心",
            (Self::GpuEngine, Lang::En) => "GPU ENGINE",
            (Self::ThermalFans, Lang::Zh) => "热控声学",
            (Self::ThermalFans, Lang::En) => "THERMAL",
            (Self::AmdSmu, Lang::Zh) => "AMD SMU",
            (Self::AmdSmu, Lang::En) => "AMD SMU",
        }
    }

    pub const fn en_tag(self) -> &'static str {
        match self {
            Self::CpuCores => "MULTI-CCD AFFINITY MATRIX",
            Self::GpuEngine => "NVAPI / NVML OVERCLOCK BAY",
            Self::ThermalFans => "ACOUSTIC CURVE & AUTOTUNE",
            Self::AmdSmu => "RYZEN SMU / CURVE OPTIMIZER",
        }
    }
}

/// Sub-sections inside `ControlNexus` (right-edge white pop-out glass rail).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum NexusSection {
    #[default]
    Overview,
    Processes,
    Details,
    Reports,
    StartupSvc,
}

impl NexusSection {
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Processes,
        Self::Details,
        Self::Reports,
        Self::StartupSvc,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Processes => 1,
            Self::Details => 2,
            Self::Reports => 3,
            Self::StartupSvc => 4,
        }
    }

    pub const fn from_index(ix: usize) -> Self {
        match ix {
            0 => Self::Overview,
            1 => Self::Processes,
            2 => Self::Details,
            3 => Self::Reports,
            _ => Self::StartupSvc,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Overview => "01",
            Self::Processes => "02",
            Self::Details => "03",
            Self::Reports => "04",
            Self::StartupSvc => "05",
        }
    }

    pub const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Overview, Lang::Zh) => "性能示波",
            (Self::Overview, Lang::En) => "PERF",
            (Self::Processes, Lang::Zh) => "进程矩阵",
            (Self::Processes, Lang::En) => "PROCS",
            (Self::Details, Lang::Zh) => "详细线程",
            (Self::Details, Lang::En) => "DETAIL",
            (Self::Reports, Lang::Zh) => "游戏简报",
            (Self::Reports, Lang::En) => "REPORT",
            (Self::StartupSvc, Lang::Zh) => "启动服务",
            (Self::StartupSvc, Lang::En) => "SVC",
        }
    }
}

/// Sub-sections inside `ProtocolsOverlay` (verbatim `// SETTINGS` top `[Q] [YELLOW] [E]` bar).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ProtocolSection {
    #[default]
    OsdTaskbar,
    Optimize,
    Settings,
}

impl ProtocolSection {
    pub const ALL: [Self; 3] = [Self::OsdTaskbar, Self::Optimize, Self::Settings];

    pub const fn index(self) -> usize {
        match self {
            Self::OsdTaskbar => 0,
            Self::Optimize => 1,
            Self::Settings => 2,
        }
    }

    pub const fn from_index(ix: usize) -> Self {
        match ix {
            0 => Self::OsdTaskbar,
            1 => Self::Optimize,
            _ => Self::Settings,
        }
    }

    pub const fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::OsdTaskbar, Lang::Zh) => "游戏OSD与任务栏",
            (Self::OsdTaskbar, Lang::En) => "OSD & TASKBAR",
            (Self::Optimize, Lang::Zh) => "优化与深度调优",
            (Self::Optimize, Lang::En) => "OPTIMIZE & TWEAKS",
            (Self::Settings, Lang::Zh) => "系统设置",
            (Self::Settings, Lang::En) => "SETTINGS",
        }
    }
}

/// Explicit navigation target dispatched by orbital buttons, links, or tray commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavTarget {
    Orbital,
    Hardware(HardwareUnit),
    Nexus(NexusSection),
    NexusReport(String),
    Storage { auto_scan_system: bool },
    Protocol(ProtocolSection),
}

/// Application-wide runtime handle registered as a GPUI [`Global`].
///
/// Never holds strong `Entity<MainView>` handles — only the headless `Arc<CoreRuntime>`
/// and `Option<AnyWindowHandle>` so destroying the GPUI window frees 100% of UI resources.
pub struct CorePilotGlobal {
    pub runtime: Arc<CoreRuntime>,
    pub main_window: Option<AnyWindowHandle>,
    pub nav_tx: async_channel::Sender<NavTarget>,
    pub update_modal_open: bool,
    /// Direction (hub centre -> clicked key) of the last hub launch; the shell consumes it for the chamber swap.
    pub launch_vector: Option<(f32, f32)>,
}

impl Global for CorePilotGlobal {}

/// The shell side of `CorePilotGlobal`: the toasts and the theme request the views queued and the
/// updater's install flag. Its own global because `main.rs` builds `CorePilotGlobal` field by
/// field; it is created by the first request, and `RootShell` observes it to drain the toasts and
/// the theme request (and drains what is already queued when it is created).
#[derive(Default)]
pub struct ShellInbox {
    /// Queued toasts, oldest first.
    toasts: Vec<(EfTone, SharedString)>,
    /// The newest theme request not yet applied. A newer one replaces it: the shell's theme path
    /// ends on the newest request whether the older one was applied first or not.
    theme: Option<EndfieldMode>,
    update_installing: bool,
}

impl Global for ShellInbox {}

impl CorePilotGlobal {
    pub fn runtime(cx: &App) -> Arc<CoreRuntime> {
        cx.global::<Self>().runtime.clone()
    }

    pub fn navigate(cx: &App, target: NavTarget) {
        let _ = cx.global::<Self>().nav_tx.try_send(target);
    }

    pub fn open_update_modal(cx: &mut App) {
        cx.global_mut::<Self>().update_modal_open = true;
    }

    /// Close the updater modal. While an update install runs it stays open (R4 §8): the shell's
    /// Escape and the dialog's scrim both end here.
    pub fn close_update_modal(cx: &mut App) {
        if !Self::update_installing(cx) {
            cx.global_mut::<Self>().update_modal_open = false;
        }
    }

    pub fn is_update_modal_open(cx: &App) -> bool {
        cx.global::<Self>().update_modal_open
    }

    /// Record the direction of a hub launch just before navigating.
    pub fn set_launch_vector(cx: &mut App, v: (f32, f32)) {
        cx.global_mut::<Self>().launch_vector = Some(v);
    }

    /// Take the recorded launch direction, leaving none behind.
    pub fn take_launch_vector(cx: &mut App) -> Option<(f32, f32)> {
        cx.global_mut::<Self>().launch_vector.take()
    }

    /// Queue a toast; the shell shows it exactly as its own toasts (S6).
    pub fn toast(cx: &mut App, tone: EfTone, text: impl Into<SharedString>) {
        cx.default_global::<ShellInbox>()
            .toasts
            .push((tone, text.into()));
    }

    /// Take the queued toasts, oldest first. With none queued the inbox is not touched, so its
    /// observers are not notified again.
    pub fn take_toasts(cx: &mut App) -> Vec<(EfTone, SharedString)> {
        let queued = cx
            .try_global::<ShellInbox>()
            .is_some_and(|inbox| !inbox.toasts.is_empty());
        if queued {
            std::mem::take(&mut cx.global_mut::<ShellInbox>().toasts)
        } else {
            Vec::new()
        }
    }

    /// Ask the shell to show `mode` (R4.1 F). Queued in the inbox with the toasts; the shell applies
    /// it through the path of its own theme button (dip, swap, persist), and a request for the mode
    /// already shown does nothing.
    pub fn request_theme(cx: &mut App, mode: EndfieldMode) {
        cx.default_global::<ShellInbox>().theme = Some(mode);
    }

    /// Take the queued theme request, leaving none behind. With none queued the inbox is not
    /// touched, so its observers are not notified again.
    pub fn take_theme_request(cx: &mut App) -> Option<EndfieldMode> {
        let queued = cx
            .try_global::<ShellInbox>()
            .is_some_and(|inbox| inbox.theme.is_some());
        if queued {
            cx.global_mut::<ShellInbox>().theme.take()
        } else {
            None
        }
    }

    /// Set while an update install runs: the updater modal sets it when the install starts and
    /// clears it when the install ends in any way.
    pub fn set_update_installing(cx: &mut App, installing: bool) {
        if Self::update_installing(cx) != installing {
            cx.default_global::<ShellInbox>().update_installing = installing;
        }
    }

    /// Whether an update install is running; the updater modal cannot be closed meanwhile.
    pub fn update_installing(cx: &App) -> bool {
        cx.try_global::<ShellInbox>()
            .is_some_and(|inbox| inbox.update_installing)
    }
}

/// Map persisted `StoreBundle` settings into runtime theme (Alabaster Light default), language, and FX tier.
pub fn sync_theme_globals_from_store(store: &StoreBundle, cx: &mut App) {
    let mode = if store.settings.theme.eq_ignore_ascii_case("dark") {
        EndfieldMode::Obsidian
    } else {
        EndfieldMode::Alabaster
    };
    let lang = if store.settings.language.eq_ignore_ascii_case("en") {
        Lang::En
    } else {
        Lang::Zh
    };
    let fx_tier = if store.settings.reduce_motion {
        FxTier::Eco
    } else {
        match store.settings.fx_tier {
            corepilot_core::store::FxTier::Eco => FxTier::Eco,
            corepilot_core::store::FxTier::Tactical => FxTier::Tactical,
            corepilot_core::store::FxTier::Overdrive => FxTier::Overdrive,
        }
    };
    corepilot_theme::apply_mode(mode, cx);
    cx.set_global(lang);
    cx.set_global(fx_tier);

    // Sync GPUI's reduced-motion flag with CorePilot's explicit user settings so
    // turning off Windows system animations does NOT disable CorePilot's own
    // Endfield motion unless `follow_system_motion` (or `reduce_motion` / Eco)
    // is explicitly enabled.
    let motion_pref = resolve_motion_preference(
        store.settings.reduce_motion,
        store.settings.follow_system_motion,
        fx_tier,
    );
    gpui_kit::base::set_reduce_motion_preference(motion_pref, cx);
}

fn resolve_motion_preference(
    reduce_motion: bool,
    follow_system_motion: bool,
    fx_tier: FxTier,
) -> gpui_kit::base::ReduceMotionPreference {
    if reduce_motion || matches!(fx_tier, FxTier::Eco) {
        gpui_kit::base::ReduceMotionPreference::Reduce
    } else if follow_system_motion {
        gpui_kit::base::ReduceMotionPreference::System
    } else {
        gpui_kit::base::ReduceMotionPreference::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_motion_preference;
    use corepilot_theme::FxTier;
    use gpui_kit::base::ReduceMotionPreference;

    #[test]
    fn motion_preference_ignores_system_off_unless_opted_in() {
        assert_eq!(
            resolve_motion_preference(false, false, FxTier::Overdrive),
            ReduceMotionPreference::Allow
        );
        assert_eq!(
            resolve_motion_preference(false, false, FxTier::Tactical),
            ReduceMotionPreference::Allow
        );
        assert_eq!(
            resolve_motion_preference(false, true, FxTier::Overdrive),
            ReduceMotionPreference::System
        );
        assert_eq!(
            resolve_motion_preference(true, false, FxTier::Overdrive),
            ReduceMotionPreference::Reduce
        );
        assert_eq!(
            resolve_motion_preference(false, false, FxTier::Eco),
            ReduceMotionPreference::Reduce
        );
    }
}

/// Parse legacy tab name strings (`"cores"`, `"taskmgr"`, `"disk"`, etc.) from `UiCommand::NavigateTab`.
pub fn parse_legacy_tab(tab: &str) -> NavTarget {
    match tab {
        "orbital" => NavTarget::Orbital,
        "cores" => NavTarget::Hardware(HardwareUnit::CpuCores),
        "gpu" => NavTarget::Hardware(HardwareUnit::GpuEngine),
        "fans" => NavTarget::Hardware(HardwareUnit::ThermalFans),
        "amd" => NavTarget::Hardware(HardwareUnit::AmdSmu),
        "taskmgr" => NavTarget::Nexus(NexusSection::Processes),
        "monitor" => NavTarget::Nexus(NexusSection::Reports),
        "disk" => NavTarget::Storage {
            auto_scan_system: true,
        },
        "osd" => NavTarget::Protocol(ProtocolSection::OsdTaskbar),
        "optimize" => NavTarget::Protocol(ProtocolSection::Optimize),
        "settings" => NavTarget::Protocol(ProtocolSection::Settings),
        _ => NavTarget::Orbital,
    }
}
