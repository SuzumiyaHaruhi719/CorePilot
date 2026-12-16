//! Chamber 2 (Control Nexus): chamber scaffold and sub-mode host (`design-system/pages/20-nexus.md`
//! section N).
//!
//! - `EfStage(Field)` with the `NEXUS` ghost word, the 81 px `EfChamberHeader` (crumbs, `NXS-02`,
//!   section counter, REC chip while a game session is recording).
//! - Section content swapped directionally with `motion::swap`:
//!   `性能示波` · `进程矩阵` · `详细线程` · `游戏简报` · `启动服务`.
//! - `EfSideRail` docked to the right edge selects the section.
//! - Single generation-gated telemetry poller (`0 FPS` idle spin; one push per sampler cycle;
//!   parked while the chamber is inactive; `touch_proc_demand` ONLY when `Processes` or `Details`
//!   is mounted; all `Task` handles dropped automatically on window close).

use std::sync::Arc;
use std::time::Duration;

use corepilot_core::events::{CoreEvent, StoreSection};
use corepilot_core::perf_recorder;
use corepilot_core::sampler;
use corepilot_core::ui_visibility;
use corepilot_theme::ef::motion::{self, SwapDir};
use corepilot_theme::ef::{
    ChipKind, EfChamberHeader, EfChip, EfRailItem, EfSideRail, EfStage, EfTone, RailEdge,
    StageKind,
};
use corepilot_theme::{EndfieldIcon, Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Task, Window,
    div, px,
};

use crate::app_model::{CorePilotGlobal, NexusSection};
use crate::views::nexus_perf::{self, NexusPerfView};
use crate::views::nexus_procs::{NexusProcsView, ProcViewMode};
use crate::views::nexus_reports::NexusReportsView;
use crate::views::nexus_services::NexusServicesView;

/// Base delay of the staggered body entrance (G2).
const BODY_ENTER_DELAY_MS: u64 = 120;
/// Entrance offset of the body regions (G2).
const BODY_ENTER_FROM: (f32, f32) = (0.0, 14.0);

/// Cancels the Tokio `CoreEvent` bridge task immediately when `ControlNexusView` drops
/// (e.g. closing window to tray), dropping `broadcast::Receiver` to 0 receivers at once.
struct AbortOnDrop(Option<Box<dyn FnOnce()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

/// Child view entity that hosts a section (Processes and Details share one).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SectionHost {
    Perf,
    Procs,
    Reports,
    Services,
}

const fn section_host(section: NexusSection) -> SectionHost {
    match section {
        NexusSection::Overview => SectionHost::Perf,
        NexusSection::Processes | NexusSection::Details => SectionHost::Procs,
        NexusSection::Reports => SectionHost::Reports,
        NexusSection::StartupSvc => SectionHost::Services,
    }
}

/// The section a `motion::swap` key renders while `current` is active, or `None` when the key is
/// not a section or names the leaving half of a Processes/Details switch (both share one entity,
/// which must not be mounted twice in one frame; then only the entrance plays).
fn renderable_section(key: u64, current: NexusSection) -> Option<NexusSection> {
    let section = NexusSection::ALL
        .get(usize::try_from(key).ok()?)
        .copied()?;
    (section == current || section_host(section) != section_host(current)).then_some(section)
}

/// Content swap direction: `Forward` when the section index grows, else `Back`.
const fn section_swap_dir(from: NexusSection, to: NexusSection) -> SwapDir {
    if to.index() > from.index() {
        SwapDir::Forward
    } else {
        SwapDir::Back
    }
}

/// Content swap direction of a `Q` / `E` step (R5 A5): `E` (next) enters `Forward` and `Q`
/// (previous) `Back`, also when the section wraps around.
fn cycle_dir(delta: isize) -> SwapDir {
    if delta < 0 { SwapDir::Back } else { SwapDir::Forward }
}

/// Header counter plate text.
const fn section_counter(section: NexusSection) -> &'static str {
    match section {
        NexusSection::Overview => "01/05",
        NexusSection::Processes => "02/05",
        NexusSection::Details => "03/05",
        NexusSection::Reports => "04/05",
        NexusSection::StartupSvc => "05/05",
    }
}

/// Header subtitle of each section.
const fn section_subtitle(section: NexusSection, lang: Lang) -> &'static str {
    match section {
        NexusSection::Overview => tf(lang, "系统空间矩阵", "SPATIAL TELEMETRY"),
        NexusSection::Processes => tf(lang, "实时进程监测", "ACTIVE PROCESSES"),
        NexusSection::Details => tf(lang, "线程与句柄明细", "PROCESS DETAILS"),
        NexusSection::Reports => tf(lang, "游戏性能简报", "SESSION REPORTS"),
        NexusSection::StartupSvc => tf(lang, "启动项与系统服务", "STARTUP & SERVICES"),
    }
}

const fn section_icon(section: NexusSection) -> EndfieldIcon {
    match section {
        NexusSection::Overview => EndfieldIcon::Oscilloscope,
        NexusSection::Processes => EndfieldIcon::Processes,
        NexusSection::Details => EndfieldIcon::Threads,
        NexusSection::Reports => EndfieldIcon::Reports,
        NexusSection::StartupSvc => EndfieldIcon::Services,
    }
}

pub struct ControlNexusView {
    active_section: NexusSection,
    /// Direction of the last section change, fed to the content `motion::swap`.
    section_dir: SwapDir,
    /// Chamber activation counter: bumped each time the chamber becomes active again; it is the
    /// header `.epoch` and keys the body entrance, so both replay on every chamber entry.
    activation: u64,
    active_recordings: usize,

    perf_view: Entity<NexusPerfView>,
    procs_view: Entity<NexusProcsView>,
    reports_view: Entity<NexusReportsView>,
    services_view: Entity<NexusServicesView>,

    last_sensors_gen: u64,
    last_proc_gen: u64,
    /// Explicitly driven by `RootShell` via `set_active(bool)`. When false (user is on
    /// another chamber), `_poll_task` is parked: 0 timer wakes, 0 PDH/proc touches, 0 redraws.
    is_active: bool,
    /// Wakes the parked `_poll_task` when the chamber becomes active again.
    poll_wake: async_channel::Sender<()>,

    /// Held on entity — automatically cancelled when window closes to tray (0% UI CPU/GPU).
    _poll_task: Task<()>,
    _event_task: Task<()>,
    _event_bridge_guard: AbortOnDrop,
    gpu_detail_task: Option<Task<()>>,
}

impl ControlNexusView {
    pub fn new(initial_section: NexusSection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let state = rt.app_state();

        let initial_proc_mode = if initial_section == NexusSection::Details {
            ProcViewMode::Details
        } else {
            ProcViewMode::Grouped
        };

        let perf_view = cx.new(|cx| NexusPerfView::new(window, cx));
        let procs_view = cx.new(|cx| NexusProcsView::new(initial_proc_mode, window, cx));
        let reports_view = cx.new(|cx| NexusReportsView::new(window, cx));
        let services_view = cx.new(|cx| NexusServicesView::new(window, cx));

        if matches!(initial_section, NexusSection::Processes | NexusSection::Details) {
            sampler::touch_proc_demand(&state);
        } else if initial_section == NexusSection::StartupSvc {
            services_view.update(cx, |v, cx| v.ensure_loaded(cx));
        }

        let active_recordings = perf_recorder::active_session_count();
        let last_sensors_gen = sampler::sensors_generation();
        let last_proc_gen = sampler::proc_generation();

        // Generation-gated telemetry watcher (500ms check, zero notify when generations unchanged).
        let (poll_wake, wake_rx) = async_channel::bounded::<()>(1);
        let rt_poll = Arc::clone(&rt);
        let _poll_task = cx.spawn(async move |this, cx| {
            let mut tick_count: u64 = 0;
            let _ = this.update(cx, |this, cx| {
                if this.active_section == NexusSection::Overview {
                    this.spawn_gpu_detail_refresh(cx);
                }
            });

            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                tick_count = tick_count.wrapping_add(1);

                // `Ok(true)`: the chamber is inactive, park until `activate()` wakes the loop.
                let parked = this.update(cx, |this, cx| {
                    if !this.is_active {
                        return true;
                    }
                    // Zero work while the window is hidden/occluded.
                    if ui_visibility::main_hidden() || ui_visibility::ui_occluded() {
                        return false;
                    }

                    // CRITICAL: touch_proc_demand ONLY while Processes or Details is active!
                    let wants_procs = matches!(
                        this.active_section,
                        NexusSection::Processes | NexusSection::Details
                    );
                    if wants_procs && tick_count.is_multiple_of(2) {
                        sampler::touch_proc_demand(&rt_poll.app_state());
                    }

                    // The sampler bumps the sensors generation after the metrics one in the same
                    // cycle, so gating on it alone gives exactly one push per cycle.
                    let s_gen = sampler::sensors_generation();
                    let mut dirty = false;

                    if s_gen != this.last_sensors_gen {
                        this.last_sensors_gen = s_gen;

                        let metrics = sampler::metrics_snapshot();
                        let sensors = sampler::sensors_snapshot();
                        let overview_visible = this.active_section == NexusSection::Overview;
                        this.perf_view.update(cx, |pv, cx| {
                            pv.push_telemetry(metrics, sensors, overview_visible, cx);
                        });

                        if overview_visible {
                            this.spawn_gpu_detail_refresh(cx);
                        }
                    }

                    let recs = perf_recorder::active_session_count();
                    if recs != this.active_recordings {
                        this.active_recordings = recs;
                        dirty = true;
                    }

                    if wants_procs {
                        let p_gen = sampler::proc_generation();
                        if p_gen != this.last_proc_gen {
                            this.last_proc_gen = p_gen;
                            let snap = sampler::proc_snapshot_cached();
                            this.procs_view.update(cx, |pv, cx| {
                                pv.update_snapshot(snap, p_gen, cx);
                            });
                        }
                    }

                    if this.active_section == NexusSection::Reports {
                        this.reports_view.update(cx, |rv, cx| {
                            rv.tick_live_hud(cx);
                        });
                    }

                    if dirty {
                        cx.notify();
                    }
                    false
                });

                match parked {
                    Ok(true) => {
                        if wake_rx.recv().await.is_err() {
                            break;
                        }
                    }
                    Ok(false) => {}
                    Err(_) => break,
                }
            }
        });

        // Bridge `CoreRuntime` Tokio broadcast events into GPUI via `async_channel`.
        let (ev_tx, ev_rx) = async_channel::bounded::<CoreEvent>(32);
        let mut bcast = rt.subscribe_events();
        let bridge_handle = rt.spawn_bg(async move {
            loop {
                if ev_tx.is_closed() {
                    break;
                }
                match bcast.recv().await {
                    Ok(
                        ev @ (CoreEvent::PerfSessionSaved(_)
                        | CoreEvent::StoreChanged(
                            StoreSection::PerfHistory
                                | StoreSection::RecordTargets
                                | StoreSection::Settings
                                | StoreSection::Groups
                                | StoreSection::Osd
                                | StoreSection::OsdTargets,
                        )),
                    ) => {
                        if ev_tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(err) => {
                        if !err.to_string().contains("lagged") {
                            break;
                        }
                    }
                }
            }
        });
        let _event_bridge_guard = AbortOnDrop(Some(Box::new(move || {
            bridge_handle.abort();
        })));

        let _event_task = cx.spawn(async move |this, cx| {
            while let Ok(ev) = ev_rx.recv().await {
                let ok = this
                    .update(cx, |this, cx| match ev {
                        CoreEvent::PerfSessionSaved(_)
                        | CoreEvent::StoreChanged(
                            StoreSection::PerfHistory | StoreSection::RecordTargets,
                        ) => {
                            this.reports_view.update(cx, |rv, cx| {
                                rv.refresh_from_store(cx);
                            });
                        }
                        CoreEvent::StoreChanged(StoreSection::Settings) => {
                            this.perf_view.update(cx, |pv, cx| {
                                pv.reload_settings(cx);
                            });
                        }
                        CoreEvent::StoreChanged(StoreSection::Groups) => {
                            this.procs_view.update(cx, |pv, cx| {
                                pv.reload_affinity_rules(cx);
                            });
                        }
                        CoreEvent::StoreChanged(StoreSection::OsdTargets) => {
                            this.procs_view.update(cx, |pv, cx| {
                                pv.reload_osd_targets(cx);
                            });
                        }
                        CoreEvent::StoreChanged(StoreSection::Osd) => {
                            this.reports_view.update(cx, |rv, cx| {
                                rv.reload_osd_config(cx);
                            });
                        }
                        _ => {}
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        });

        Self {
            active_section: initial_section,
            section_dir: SwapDir::Forward,
            activation: 0,
            active_recordings,
            perf_view,
            procs_view,
            reports_view,
            services_view,
            last_sensors_gen,
            last_proc_gen,
            is_active: true,
            poll_wake,
            _poll_task,
            _event_task,
            _event_bridge_guard,
            gpu_detail_task: None,
        }
    }

    /// Called by `RootShell` when switching chambers so inactive `ControlNexusView` does
    /// zero polling, zero PDH/process touches, and zero redraws.
    pub fn set_active(&mut self, active: bool) {
        if active {
            self.activate();
        } else {
            self.is_active = false;
            self.gpu_detail_task = None;
        }
    }

    /// Marks the chamber active; an inactive → active transition counts as a new chamber entry
    /// and wakes the parked poller.
    fn activate(&mut self) {
        if !self.is_active {
            self.is_active = true;
            self.activation = self.activation.wrapping_add(1);
            // A full channel already holds a pending wake.
            let _ = self.poll_wake.try_send(());
        }
    }

    pub fn set_section(
        &mut self,
        section: NexusSection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Re-selecting the section already shown changes nothing: no store reload, no GPU query.
        if self.is_active && section == self.active_section {
            return;
        }
        if self.active_section != section {
            self.section_dir = section_swap_dir(self.active_section, section);
        }
        self.active_section = section;
        self.activate();
        let rt = CorePilotGlobal::runtime(cx);

        match section {
            NexusSection::Overview => {
                self.spawn_gpu_detail_refresh(cx);
            }
            NexusSection::Processes => {
                sampler::touch_proc_demand(&rt.app_state());
                let p_gen = sampler::proc_generation();
                let snap = sampler::proc_snapshot_cached();
                self.last_proc_gen = p_gen;
                self.procs_view.update(cx, |pv, cx| {
                    pv.set_mode(ProcViewMode::Grouped, cx);
                    pv.update_snapshot(snap, p_gen, cx);
                });
            }
            NexusSection::Details => {
                sampler::touch_proc_demand(&rt.app_state());
                let p_gen = sampler::proc_generation();
                let snap = sampler::proc_snapshot_cached();
                self.last_proc_gen = p_gen;
                self.procs_view.update(cx, |pv, cx| {
                    pv.set_mode(ProcViewMode::Details, cx);
                    pv.update_snapshot(snap, p_gen, cx);
                });
            }
            NexusSection::Reports => {
                self.reports_view.update(cx, |rv, cx| {
                    rv.refresh_from_store(cx);
                });
            }
            NexusSection::StartupSvc => {
                self.services_view.update(cx, |sv, cx| {
                    sv.ensure_loaded(cx);
                });
            }
        }
        cx.notify();
    }

    pub fn cycle_section(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = NexusSection::ALL.len() as isize;
        let cur = self.active_section.index() as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        self.set_section(NexusSection::from_index(next), window, cx);
        self.section_dir = cycle_dir(delta);
    }

    pub fn select_report(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_section(NexusSection::Reports, window, cx);
        self.reports_view.update(cx, |rv, cx| {
            rv.select_report(session_id, cx);
        });
    }

    pub fn active_section(&self) -> NexusSection {
        self.active_section
    }

    fn spawn_gpu_detail_refresh(&mut self, cx: &mut Context<Self>) {
        self.gpu_detail_task = Some(cx.spawn(async move |this, cx| {
            let (gpu_info, engines) = cx
                .background_spawn(async move {
                    let info = corepilot_core::gpu::gpu_oc_info_snapshot();
                    let eng = corepilot_core::process::gpu_engine_loads();
                    (info, eng)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.active_section == NexusSection::Overview {
                    this.perf_view.update(cx, |pv, cx| {
                        pv.update_gpu_detail(gpu_info, engines, cx);
                    });
                }
            });
        }));
    }
}

impl Render for ControlNexusView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let active = self.active_section();
        let rec_count = self.active_recordings;
        let activation = self.activation;

        let header = EfChamberHeader::new("nexus-header", active.label(lang))
            .crumbs(["COREPILOT", "NEXUS", active.label(Lang::En)])
            .code("NXS-02")
            .subtitle(section_subtitle(active, lang))
            .counter(section_counter(active))
            .epoch(activation)
            .when(rec_count > 0, |header| {
                header.action(
                    EfChip::new(
                        "nexus-rec",
                        format!("{} ({rec_count})", tf(lang, "游戏录制中", "REC LIVE")),
                        ChipKind::Status,
                    )
                    .tone(EfTone::Danger),
                )
            });

        let perf_view = self.perf_view.clone();
        let procs_view = self.procs_view.clone();
        let reports_view = self.reports_view.clone();
        let services_view = self.services_view.clone();
        let content = motion::swap(
            "nexus-section",
            active.index() as u64,
            self.section_dir,
            move |key, _, cx| {
                let section = renderable_section(key, active)?;
                Some(match section_host(section) {
                    SectionHost::Perf => nexus_perf::stage(&perf_view, cx),
                    SectionHost::Procs => procs_view.clone().into_any_element(),
                    SectionHost::Reports => reports_view.clone().into_any_element(),
                    SectionHost::Services => services_view.clone().into_any_element(),
                })
            },
            window,
            cx,
        );

        let on_rail = cx.listener(|this, ix: &usize, window, cx| {
            this.set_section(NexusSection::from_index(*ix), window, cx);
        });
        let rail = EfSideRail::new(
            "nexus-rail",
            RailEdge::Right,
            NexusSection::ALL
                .into_iter()
                .map(|sec| EfRailItem::new(section_icon(sec), sec.label(lang)))
                .collect(),
            active.index(),
        )
        .on_select(move |ix, window, cx| on_rail(&ix, window, cx));

        let body = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap(px(12.))
            .child(motion::enter_staggered(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(content),
                ("nexus-body-content", activation),
                0,
                BODY_ENTER_FROM,
                BODY_ENTER_DELAY_MS,
                cx,
            ))
            .child(motion::enter_staggered(
                div().flex_none().h_full().child(rail),
                ("nexus-body-rail", activation),
                1,
                BODY_ENTER_FROM,
                BODY_ENTER_DELAY_MS,
                cx,
            ));

        EfStage::new(StageKind::Field).ghost("NEXUS").child(
            v_flex()
                .size_full()
                .pt(px(16.))
                .pr(px(24.))
                .pb(px(16.))
                .pl(px(24.))
                .child(header)
                .child(body),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_reads_one_based_section_of_five() {
        for section in NexusSection::ALL {
            let expected = format!("{}/{:02}", section.code(), NexusSection::ALL.len());
            assert_eq!(section_counter(section), expected);
        }
    }

    #[test]
    fn swap_goes_forward_only_when_the_index_grows() {
        use NexusSection::*;
        assert_eq!(section_swap_dir(Overview, Processes), SwapDir::Forward);
        assert_eq!(section_swap_dir(Details, StartupSvc), SwapDir::Forward);
        assert_eq!(section_swap_dir(Reports, Processes), SwapDir::Back);
        assert_eq!(section_swap_dir(StartupSvc, Overview), SwapDir::Back);
    }

    #[test]
    fn q_enters_back_and_e_enters_forward() {
        assert_eq!(cycle_dir(1), SwapDir::Forward);
        assert_eq!(cycle_dir(-1), SwapDir::Back);
    }

    #[test]
    fn shared_procs_entity_is_never_rendered_twice() {
        use NexusSection::*;
        assert_eq!(renderable_section(1, Processes), Some(Processes));
        assert_eq!(renderable_section(2, Processes), None);
        assert_eq!(renderable_section(1, Details), None);
        assert_eq!(renderable_section(0, Details), Some(Overview));
        assert_eq!(renderable_section(3, Overview), Some(Reports));
        assert_eq!(renderable_section(4, StartupSvc), Some(StartupSvc));
        assert_eq!(renderable_section(5, Overview), None);
        assert_eq!(renderable_section(u64::MAX, Overview), None);
    }

    #[test]
    fn every_section_has_its_own_host_except_processes_and_details() {
        use NexusSection::*;
        assert_eq!(section_host(Processes), section_host(Details));
        assert_ne!(section_host(Overview), section_host(Reports));
        assert_ne!(section_host(Reports), section_host(StartupSvc));
        assert_ne!(section_host(Overview), section_host(Processes));
    }

    #[test]
    fn subtitles_follow_the_language() {
        assert_eq!(section_subtitle(NexusSection::Overview, Lang::Zh), "系统空间矩阵");
        assert_eq!(section_subtitle(NexusSection::Reports, Lang::En), "SESSION REPORTS");
        assert_eq!(
            section_subtitle(NexusSection::StartupSvc, Lang::En),
            "STARTUP & SERVICES"
        );
    }
}
