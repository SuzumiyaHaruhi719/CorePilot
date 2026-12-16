#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod app_model;
pub mod model_assets;
pub mod shell;
pub mod views;

use std::sync::Arc;
use std::time::Duration;

use corepilot_core::{CoreRuntime, StartupError, UiCommand};
use corepilot_theme::EndfieldMode;
use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, AppContext as _, AsyncApp, KeyBinding, QuitMode, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, px, size,
};

use crate::app_model::{
    CorePilotGlobal, HardwareUnit, NavTarget, NexusSection, ProtocolSection, parse_legacy_tab,
    sync_theme_globals_from_store,
};
use crate::model_assets::ModelCacheGlobal;
use crate::shell::root_shell::{RootShell, extract_hwnd};

gpui_kit::actions!(
    corepilot,
    [
        ToggleOrbital,
        FocusNext,
        FocusPrev,
        PrevUnit,
        NextUnit,
        OpenSettings,
        CloseOrBack,
        QuitApp
    ]
);

#[derive(Clone, Debug, Default)]
struct LaunchArgs {
    preview: bool,
    chamber: Option<String>,
    theme: Option<EndfieldMode>,
    unit: Option<HardwareUnit>,
}

impl LaunchArgs {
    fn parse() -> Self {
        let mut out = Self::default();
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--preview" {
                out.preview = true;
            } else if let Some(val) = arg.strip_prefix("--chamber=") {
                out.chamber = Some(val.to_ascii_lowercase());
            } else if arg == "--chamber" {
                if let Some(val) = args.next() {
                    out.chamber = Some(val.to_ascii_lowercase());
                }
            } else if let Some(val) = arg.strip_prefix("--theme=") {
                out.theme = parse_theme_flag(val);
            } else if arg == "--theme" {
                if let Some(val) = args.next() {
                    out.theme = parse_theme_flag(&val);
                }
            } else if let Some(val) = arg.strip_prefix("--unit=") {
                out.unit = parse_unit_flag(val);
            } else if arg == "--unit" {
                if let Some(val) = args.next() {
                    out.unit = parse_unit_flag(&val);
                }
            }
        }
        out
    }

    fn initial_target(&self, rt: &CoreRuntime) -> NavTarget {
        if let Some(chamber) = self.chamber.as_deref() {
            return match chamber {
                "orbital" => NavTarget::Orbital,
                "hardware" | "bay" => {
                    NavTarget::Hardware(self.unit.unwrap_or(HardwareUnit::CpuCores))
                }
                "nexus" => NavTarget::Nexus(NexusSection::Overview),
                "processes" | "procs" => NavTarget::Nexus(NexusSection::Processes),
                "services" | "svc" => NavTarget::Nexus(NexusSection::StartupSvc),
                "storage" => NavTarget::Storage {
                    auto_scan_system: false,
                },
                "protocols" | "osd" => NavTarget::Protocol(ProtocolSection::OsdTaskbar),
                "optimize" => NavTarget::Protocol(ProtocolSection::Optimize),
                "settings" => NavTarget::Protocol(ProtocolSection::Settings),
                other => parse_legacy_tab(other),
            };
        }
        if let Some(unit) = self.unit {
            return NavTarget::Hardware(unit);
        }
        if let Some(report_id) = rt.take_pending_perf_report() {
            return NavTarget::NexusReport(report_id);
        }
        NavTarget::Orbital
    }
}

fn parse_theme_flag(raw: &str) -> Option<EndfieldMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "light" | "alabaster" => Some(EndfieldMode::Alabaster),
        "dark" | "obsidian" => Some(EndfieldMode::Obsidian),
        _ => None,
    }
}

fn parse_unit_flag(raw: &str) -> Option<HardwareUnit> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cpu" | "cores" => Some(HardwareUnit::CpuCores),
        "gpu" => Some(HardwareUnit::GpuEngine),
        "fans" | "thermal" => Some(HardwareUnit::ThermalFans),
        "smu" | "amd" => Some(HardwareUnit::AmdSmu),
        _ => None,
    }
}

fn open_main_window(
    initial_target: NavTarget,
    nav_rx: async_channel::Receiver<NavTarget>,
    preview_mode: bool,
    cx: &mut App,
) {
    let rt = CorePilotGlobal::runtime(cx);
    let mut titlebar = TitleBar::title_bar_options();
    titlebar.title = Some("CorePilot".into());

    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(1360.0), px(860.0)),
            cx,
        )),
        window_min_size: Some(size(px(1060.0), px(680.0))),
        titlebar: Some(titlebar),
        window_background: WindowBackgroundAppearance::Opaque,
        ..TitleBar::window_options()
    };
    // Screenshot tooling (.tmp/tools/cap.ps1) sets COREPILOT_CAPTURE: the preview window is created
    // hidden and unfocused; the tool moves it off-screen and shows it there, so nothing ever
    // appears on the desktop. Off-screen bounds cannot be asked for here: GPUI resets them.
    if preview_mode && std::env::var_os("COREPILOT_CAPTURE").is_some() {
        options.show = false;
        options.focus = false;
    }

    let rt_open = Arc::clone(&rt);
    let rt_close = Arc::clone(&rt);

    match gpui_kit::open_window(options, cx, move |window, cx| {
        let hwnd = extract_hwnd(window);
        rt_open.note_window_opened(hwnd);
        if hwnd != 0 {
            let opacity = rt_open.settings().window_opacity;
            let _ = corepilot_core::win_util::set_window_opacity(hwnd, opacity);
        }

        // Zero-cost Close-to-Tray: returning `true` destroys the GPUI window completely,
        // freeing its DXGI swap chain, element trees, and all view-owned tasks/subscriptions
        // (literal 0.0% UI GPU & 0.0% UI CPU while resident in the Win32 system tray).
        window.on_window_should_close(cx, move |window, cx| {
            let close_to_tray = !preview_mode && rt_close.settings().close_to_tray;
            if close_to_tray {
                rt_close.note_window_closed_to_tray();
                CorePilotGlobal::close_update_modal(cx);
                ModelCacheGlobal::purge_all_with_window(window, cx);
                corepilot_theme::purge_icon_caches();
                true
            } else {
                rt_close.shutdown();
                cx.quit();
                true
            }
        });

        cx.new(|cx| RootShell::new(initial_target, nav_rx, window, cx))
    }) {
        Ok((handle, _view)) => {
            cx.global_mut::<CorePilotGlobal>().main_window = Some(handle);
        }
        Err(err) => {
            tracing::error!("failed to open CorePilot main GPUI window: {err:#}");
        }
    }
}

fn summon_or_open_main(
    nav_target: Option<NavTarget>,
    nav_rx: &async_channel::Receiver<NavTarget>,
    preview_mode: bool,
    cx: &mut App,
) {
    let rt = CorePilotGlobal::runtime(cx);
    if let Some(handle) = cx.global::<CorePilotGlobal>().main_window {
        let rt_focus = Arc::clone(&rt);
        let updated = handle.update(cx, |_, window, cx| {
            window.activate_window();
            let hwnd = extract_hwnd(window);
            if hwnd != 0 {
                corepilot_core::win_util::raise_window_to_front(hwnd);
                rt_focus.note_window_opened(hwnd);
            }
            if let Some(target) = nav_target.clone() {
                CorePilotGlobal::navigate(cx, target);
            }
            window.refresh();
        });
        if updated.is_ok() {
            return;
        }
        cx.global_mut::<CorePilotGlobal>().main_window = None;
    }

    let initial = nav_target
        .or_else(|| rt.take_pending_perf_report().map(NavTarget::NexusReport))
        .unwrap_or(NavTarget::Orbital);
    open_main_window(initial, nav_rx.clone(), preview_mode, cx);
}

fn main() {
    corepilot_core::debug_log::init_logging();
    // The autostart task starts the app below normal priority; frames are late until this runs.
    corepilot_core::win_util::restore_normal_priority();
    let cli = LaunchArgs::parse();

    if !cli.preview {
        if let Some(pid) = corepilot_core::updater::predecessor_arg(std::env::args()) {
            tracing::info!("waiting for predecessor pid {pid} to exit before starting");
            corepilot_core::updater::await_predecessor(pid, Duration::from_secs(10));
        }
    }

    let rt = match if cli.preview {
        CoreRuntime::start_preview()
    } else {
        CoreRuntime::start()
    } {
        Ok(rt) => rt,
        Err(StartupError::AlreadyRunning) => {
            tracing::info!("existing CorePilot instance signaled; exiting cleanly");
            return;
        }
        Err(StartupError::Init(err)) => {
            tracing::error!("CoreRuntime startup failed: {err}");
            return;
        }
    };

    let preview_mode = cli.preview;
    let theme_override = cli.theme;
    let initial_target = cli.initial_target(&rt);
    let ui_rx = rt.ui_commands();

    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            // Exact initialization order required by GPUI Kit + Endfield design system.
            gpui_kit::init(cx);
            corepilot_theme::init_theme(cx);
            // The in-game HUD's two faces, for the OSD page's preview. Here, before any text is
            // laid out: registering a face rebuilds the font collection and drops every cached
            // layout, which on the page's first visit was a hitch in front of the user.
            if let Err(err) = cx.text_system().add_fonts(vec![
                std::borrow::Cow::Borrowed(corepilot_osd_ipc::hud::FONT_SEMIBOLD),
                std::borrow::Cow::Borrowed(corepilot_osd_ipc::hud::FONT_BOLD),
            ]) {
                tracing::warn!("HUD preview fonts not registered: {err}");
            }
            sync_theme_globals_from_store(&rt.store_snapshot(), cx);
            if let Some(mode) = theme_override {
                corepilot_theme::apply_mode(mode, cx);
            }
            // Frame timings into the warn log whenever an animation runs unevenly.
            shell::frame_probe::start(cx);

            // Global spatial navigation & lifecycle keybindings scoped to CorePilotRoot. `Tab` /
            // `Shift+Tab` move focus between tab stops (R4.1 H); `ToggleOrbital` has no key.
            cx.bind_keys([
                KeyBinding::new("escape", CloseOrBack, Some("CorePilotRoot")),
                KeyBinding::new("tab", FocusNext, Some("CorePilotRoot")),
                KeyBinding::new("shift-tab", FocusPrev, Some("CorePilotRoot")),
                KeyBinding::new("q", PrevUnit, Some("CorePilotRoot")),
                KeyBinding::new("e", NextUnit, Some("CorePilotRoot")),
                KeyBinding::new("ctrl-,", OpenSettings, Some("CorePilotRoot")),
                KeyBinding::new("alt-f4", QuitApp, Some("CorePilotRoot")),
            ]);

            let (nav_tx, nav_rx) = async_channel::unbounded::<NavTarget>();
            cx.set_global(CorePilotGlobal {
                runtime: Arc::clone(&rt),
                main_window: None,
                nav_tx,
                update_modal_open: false,
                launch_vector: None,
            });
            ModelCacheGlobal::init(cx);

            // Clear `main_window` and purge 100% of decoded 3D model textures once GPUI
            // finishes destroying the closed window (0.0 MB UI texture RAM/VRAM in tray).
            cx.on_window_closed(|cx, closed_id| {
                let is_main = cx
                    .global::<CorePilotGlobal>()
                    .main_window
                    .is_some_and(|handle| handle.window_id() == closed_id);
                if is_main {
                    cx.global_mut::<CorePilotGlobal>().main_window = None;
                    ModelCacheGlobal::purge_all(cx);
                    corepilot_theme::purge_icon_caches();
                    CorePilotGlobal::runtime(cx).note_window_closed_to_tray();
                }
            })
            .detach();

            // Open the initial main spatial window.
            open_main_window(initial_target, nav_rx.clone(), preview_mode, cx);

            // Single parked foreground task awaiting headless daemon `UiCommand`s
            // (0 Hz idle CPU; wakes only on tray click, global hotkey, perf auto-report,
            // update prompt, single-instance signal, or quit).
            let rt_cmd = Arc::clone(&rt);
            cx.spawn(async move |cx: &mut AsyncApp| {
                while let Ok(cmd) = ui_rx.recv().await {
                    // warn, not info: only warnings reach the log on disk, and every one of
                    // these but Quit puts the window in front of whatever the user is doing.
                    tracing::warn!("ui command: {cmd:?}");
                    let should_break = cx.update(|cx| match cmd {
                        UiCommand::SummonMain { orbital, .. } => {
                            let target = orbital.then_some(NavTarget::Orbital);
                            summon_or_open_main(target, &nav_rx, preview_mode, cx);
                            false
                        }
                        UiCommand::NavigateTab(tab) => {
                            let target = parse_legacy_tab(&tab);
                            summon_or_open_main(Some(target), &nav_rx, preview_mode, cx);
                            false
                        }
                        UiCommand::ShowPerfReport(id) => {
                            summon_or_open_main(
                                Some(NavTarget::NexusReport(id)),
                                &nav_rx,
                                preview_mode,
                                cx,
                            );
                            false
                        }
                        UiCommand::ShowUpdatePrompt => {
                            CorePilotGlobal::open_update_modal(cx);
                            summon_or_open_main(None, &nav_rx, preview_mode, cx);
                            false
                        }
                        UiCommand::Quit => {
                            rt_cmd.shutdown();
                            cx.quit();
                            true
                        }
                    });
                    if should_break {
                        break;
                    }
                }
            })
            .detach();
        });
}
