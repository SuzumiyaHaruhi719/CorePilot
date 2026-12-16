//! Chamber 1 (`// HARDWARE BAY`): hosts Units `01 CPU CORES`, `02 GPU ENGINE`, `03 THERMAL FANS`
//! and `04 AMD SMU` (design-system/pages/10-hardware.md, section H).
//!
//! - `EfStage` studio backdrop with the active unit code as the ghost word.
//! - `EfChamberHeader` naming the active unit; its entrance replays on every chamber activation.
//! - Left unit column (`[Q]`, `EfAvatarSwitcher`, `[E]`), unit content swapped directionally, and a
//!   right `EfSideRail` switching the sub-views of the mounted unit.
//! - Mount on demand: only the active unit polls. A unit switched away from stops polling at once
//!   and stays mounted only while the content swap fades it out (`dur::LEAVE`), then it is dropped.

use std::time::Duration;

use corepilot_core::events::RecvError;
use corepilot_core::{CoreEvent, StoreSection};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    EfAvatar, EfAvatarSwitcher, EfChamberHeader, EfKeycap, EfRailItem, EfSideRail, EfStage,
    RailEdge, StageKind,
};
use corepilot_theme::{EndfieldIcon, Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _,
    Render, SharedString, StyleRefinement, Styled as _, Task, Window, div, px,
};

use crate::app_model::{CorePilotGlobal, HardwareUnit};
use crate::views::hw_cpu::HwCpuView;
use crate::views::hw_fans::HwFansView;
use crate::views::hw_gpu::HwGpuView;
use crate::views::hw_smu::HwSmuView;

/// Width of the left unit column (keycaps and avatar switcher).
const UNIT_COLUMN_W: f32 = 64.0;
/// Base delay of the staggered body entrance (00-global-shell.md G2).
const BODY_ENTER_DELAY_MS: u64 = 120;
/// Entrance offset of the body regions (00-global-shell.md G2).
const BODY_ENTER_FROM: (f32, f32) = (0.0, motion::ENTER_RISE);

#[derive(Clone)]
enum ActiveUnitView {
    Cpu(Entity<HwCpuView>),
    Gpu(Entity<HwGpuView>),
    Fans(Entity<HwFansView>),
    Smu(Entity<HwSmuView>),
}

impl ActiveUnitView {
    fn element(&self) -> AnyElement {
        match self {
            Self::Cpu(v) => AnyView::from(v.clone())
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            Self::Gpu(v) => v.clone().into_any_element(),
            Self::Fans(v) => v.clone().into_any_element(),
            Self::Smu(v) => v.clone().into_any_element(),
        }
    }

    /// Forwards activity to the unit; an inactive unit stops its polling.
    fn set_active(&self, active: bool, cx: &mut App) {
        match self {
            Self::Cpu(v) => v.update(cx, |u, cx| u.set_active(active, cx)),
            Self::Gpu(v) => v.update(cx, |u, cx| u.set_active(active, cx)),
            Self::Fans(v) => v.update(cx, |u, cx| u.set_active(active, cx)),
            Self::Smu(v) => v.update(cx, |u, cx| u.set_active(active, cx)),
        }
    }
}

/// The unit switched away from, kept (inactive) only while the content swap fades it out.
struct LeavingUnit {
    /// Swap key of that unit (its index).
    key: u64,
    view: ActiveUnitView,
    /// Clears this entry once `dur::LEAVE` has elapsed.
    _expire: Task<()>,
}

pub struct HardwareBayView {
    active: bool,
    /// Chamber activation counter: the header and body entrances replay when it changes.
    activation: u64,
    active_unit: HardwareUnit,
    /// Direction of the last unit switch, used by the unit content swap.
    unit_dir: SwapDir,
    active_view: ActiveUnitView,
    leaving: Option<LeavingUnit>,
    amd_unlocked: bool,
    /// Background side of the unlock-flag feed: filters the event bus and reads the store.
    _unlock_feed: Task<()>,
    _event_task: Task<()>,
}

impl HardwareBayView {
    pub fn new(initial_unit: HardwareUnit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let amd_unlocked = rt.ui_prefs().amd_tuning_unlocked;
        let active_view = Self::mount_unit(initial_unit, window, cx);

        // Only `StoreChanged(Ui)` reaches the UI thread, and the store read (which can wait on a
        // store save) happens here in the background. A lagged receiver re-reads to resync.
        let (unlock_tx, unlock_rx) = async_channel::bounded::<bool>(1);
        let mut events = rt.subscribe_events();
        let unlock_feed = cx.background_spawn(async move {
            loop {
                match events.recv().await {
                    Ok(CoreEvent::StoreChanged(StoreSection::Ui)) | Err(RecvError::Lagged(_)) => {
                        let unlocked = rt.ui_prefs().amd_tuning_unlocked;
                        if unlock_tx.send(unlocked).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Closed) => break,
                }
            }
        });
        let event_task = cx.spawn(async move |this, cx| {
            while let Ok(next) = unlock_rx.recv().await {
                let alive = this
                    .update(cx, |view, cx| {
                        if view.amd_unlocked != next {
                            view.amd_unlocked = next;
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });

        Self {
            active: true,
            activation: 0,
            active_unit: initial_unit,
            unit_dir: SwapDir::Forward,
            active_view,
            leaving: None,
            amd_unlocked,
            _unlock_feed: unlock_feed,
            _event_task: event_task,
        }
    }

    pub fn set_unit(&mut self, unit: HardwareUnit, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_unit == unit {
            return;
        }
        let previous = self.active_unit;
        self.unit_dir = unit_swap_dir(previous, unit);
        self.active_unit = unit;
        let outgoing =
            std::mem::replace(&mut self.active_view, Self::mount_unit(unit, window, cx));
        // The outgoing unit stops polling now; it stays mounted only for the swap's leave.
        outgoing.set_active(false, cx);
        self.leaving = motion::motion_on(cx).then(|| LeavingUnit {
            key: previous.index() as u64,
            view: outgoing,
            _expire: cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(dur::LEAVE))
                    .await;
                let _ = this.update(cx, |view, _| view.leaving = None);
            }),
        });
        if !self.active {
            self.active_view.set_active(false, cx);
        }
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.active_view.set_active(active, cx);
        if active {
            self.activation = self.activation.wrapping_add(1);
            cx.notify();
        }
    }

    pub fn cycle_unit(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = HardwareUnit::ALL.len() as isize;
        let cur = self.active_unit.index() as isize;
        let next_ix = (cur + delta).rem_euclid(len) as usize;
        self.set_unit(HardwareUnit::from_index(next_ix), window, cx);
        self.unit_dir = cycle_dir(delta);
    }

    fn mount_unit(
        unit: HardwareUnit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ActiveUnitView {
        match unit {
            HardwareUnit::CpuCores => ActiveUnitView::Cpu(cx.new(|cx| HwCpuView::new(window, cx))),
            HardwareUnit::GpuEngine => ActiveUnitView::Gpu(cx.new(|cx| HwGpuView::new(window, cx))),
            HardwareUnit::ThermalFans => {
                ActiveUnitView::Fans(cx.new(|cx| HwFansView::new(window, cx)))
            }
            HardwareUnit::AmdSmu => ActiveUnitView::Smu(cx.new(|cx| HwSmuView::new(window, cx))),
        }
    }

    fn active_sub_view(&self, cx: &Context<Self>) -> usize {
        match &self.active_view {
            ActiveUnitView::Cpu(v) => v.read(cx).sub_view(),
            ActiveUnitView::Gpu(v) => v.read(cx).sub_view(),
            ActiveUnitView::Fans(v) => v.read(cx).sub_view(),
            ActiveUnitView::Smu(v) => v.read(cx).sub_view(),
        }
    }

    /// Forwards a rail pick to the unit. The unit notifies when its sub-view changes, which
    /// re-renders this bay (its ancestor) and so the rail; a pick of the current item costs no frame.
    fn select_sub_view(&self, ix: usize, cx: &mut Context<Self>) {
        match &self.active_view {
            ActiveUnitView::Cpu(v) => v.update(cx, |view, cx| view.set_sub_view(ix, cx)),
            ActiveUnitView::Gpu(v) => v.update(cx, |view, cx| view.set_sub_view(ix, cx)),
            ActiveUnitView::Fans(v) => v.update(cx, |view, cx| view.set_sub_view(ix, cx)),
            ActiveUnitView::Smu(v) => v.update(cx, |view, cx| view.set_sub_view(ix, cx)),
        }
    }

    /// Left unit column: `[Q]`, the four unit avatars, `[E]`.
    fn render_unit_column(&self, lang: Lang, cx: &mut Context<Self>) -> Div {
        let avatars = HardwareUnit::ALL
            .into_iter()
            .map(|u| {
                let locked = u == HardwareUnit::AmdSmu && !self.amd_unlocked;
                EfAvatar::new(unit_icon(u), avatar_code(u, locked), u.label(lang)).locked(locked)
            })
            .collect();
        let on_unit = cx.listener(|this, ix: &usize, window, cx| {
            this.set_unit(HardwareUnit::from_index(*ix), window, cx);
        });

        v_flex()
            .flex_none()
            .w(px(UNIT_COLUMN_W))
            .h_full()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(EfKeycap::new("Q").id("bay-key-q").on_click(cx.listener(
                |this, _, window, cx| {
                    this.cycle_unit(-1, window, cx);
                },
            )))
            .child(
                EfAvatarSwitcher::new("bay-units", avatars, self.active_unit.index())
                    .on_select(move |ix, window, cx| on_unit(&ix, window, cx)),
            )
            .child(EfKeycap::new("E").id("bay-key-e").on_click(cx.listener(
                |this, _, window, cx| {
                    this.cycle_unit(1, window, cx);
                },
            )))
    }
}

impl Render for HardwareBayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let unit = self.active_unit;
        let epoch = self.activation;

        let header = EfChamberHeader::new("bay-header", unit.label(lang))
            .crumbs(["COREPILOT", "HARDWARE", unit_crumb(unit)])
            .code("BAY-01")
            .subtitle(unit.en_tag())
            .counter(format!("{}/04", unit.code()))
            .epoch(epoch);

        let unit_column = self.render_unit_column(lang, cx);

        let unit_key = unit.index() as u64;
        let current = self.active_view.clone();
        let leaving = self
            .leaving
            .as_ref()
            .map(|leaving| (leaving.key, leaving.view.clone()));
        let content = motion::swap(
            "bay-unit",
            unit_key,
            self.unit_dir,
            move |key, _, _| {
                if key == unit_key {
                    return Some(current.element());
                }
                leaving
                    .as_ref()
                    .filter(|(leaving_key, _)| *leaving_key == key)
                    .map(|(_, view)| view.element())
            },
            window,
            cx,
        );

        let on_sub_view = cx.listener(|this, ix: &usize, _, cx| {
            this.select_sub_view(*ix, cx);
        });
        let rail = EfSideRail::new(
            "bay-rail",
            RailEdge::Right,
            rail_items(unit, lang),
            self.active_sub_view(cx),
        )
        .on_select(move |ix, window, cx| on_sub_view(&ix, window, cx));

        let body = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_stretch()
            .gap(px(12.0))
            .child(motion::enter_staggered(
                unit_column,
                ("bay-units-in", epoch),
                0,
                BODY_ENTER_FROM,
                BODY_ENTER_DELAY_MS,
                cx,
            ))
            .child(motion::enter_staggered(
                div().flex_1().min_w_0().h_full().child(content),
                ("bay-unit-in", epoch),
                1,
                BODY_ENTER_FROM,
                BODY_ENTER_DELAY_MS,
                cx,
            ))
            .child(motion::enter_staggered(
                div().flex_none().h_full().child(rail),
                ("bay-rail-in", epoch),
                2,
                BODY_ENTER_FROM,
                BODY_ENTER_DELAY_MS,
                cx,
            ));

        EfStage::new(StageKind::Studio).ghost(unit.code()).child(
            v_flex()
                .size_full()
                .pt(px(16.0))
                .pb(px(16.0))
                .px(px(24.0))
                .child(header)
                .child(body),
        )
    }
}

/// Unit content swap direction: `Forward` when the new unit index is higher, else `Back`.
fn unit_swap_dir(from: HardwareUnit, to: HardwareUnit) -> SwapDir {
    if to.index() > from.index() {
        SwapDir::Forward
    } else {
        SwapDir::Back
    }
}

/// Unit content swap direction of a `Q` / `E` step (R5 A5): `E` (next) enters `Forward` and `Q`
/// (previous) `Back`, also when the unit wraps around.
fn cycle_dir(delta: isize) -> SwapDir {
    if delta < 0 { SwapDir::Back } else { SwapDir::Forward }
}

/// Avatar icon of a unit.
fn unit_icon(unit: HardwareUnit) -> EndfieldIcon {
    match unit {
        HardwareUnit::CpuCores => EndfieldIcon::Cpu,
        HardwareUnit::GpuEngine => EndfieldIcon::Gpu,
        HardwareUnit::ThermalFans => EndfieldIcon::Fan,
        HardwareUnit::AmdSmu => EndfieldIcon::Smu,
    }
}

/// Last chamber-header crumb of a unit.
fn unit_crumb(unit: HardwareUnit) -> &'static str {
    match unit {
        HardwareUnit::CpuCores => "CORES",
        HardwareUnit::GpuEngine => "GPU",
        HardwareUnit::ThermalFans => "THERMAL",
        HardwareUnit::AmdSmu => "SMU",
    }
}

/// Code under a unit avatar: the unit code, with ` · LOCK` appended while locked.
fn avatar_code(unit: HardwareUnit, locked: bool) -> SharedString {
    if locked {
        SharedString::from(format!("{} · LOCK", unit.code()))
    } else {
        SharedString::new_static(unit.code())
    }
}

/// The two side-rail entries (sub-views) of a unit.
fn rail_items(unit: HardwareUnit, lang: Lang) -> Vec<EfRailItem> {
    let defs = match unit {
        HardwareUnit::CpuCores => [
            (EndfieldIcon::Cpu, tf(lang, "总览", "MATRIX")),
            (EndfieldIcon::Processes, tf(lang, "进程", "PROCS")),
        ],
        HardwareUnit::GpuEngine => [
            (EndfieldIcon::Gpu, tf(lang, "超频", "TUNE")),
            (EndfieldIcon::Layers, tf(lang, "方案", "PROFILES")),
        ],
        HardwareUnit::ThermalFans => [
            (EndfieldIcon::Fan, tf(lang, "曲线", "CURVE")),
            (EndfieldIcon::Sliders, tf(lang, "调优", "TUNE")),
        ],
        HardwareUnit::AmdSmu => [
            (EndfieldIcon::Smu, tf(lang, "调校", "CO+PBO")),
            (EndfieldIcon::Activity, tf(lang, "遥测", "SENSORS")),
        ],
    };
    defs.into_iter()
        .map(|(icon, label)| EfRailItem::new(icon, label))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_goes_forward_only_to_a_higher_unit_index() {
        use HardwareUnit::*;
        assert_eq!(unit_swap_dir(CpuCores, GpuEngine), SwapDir::Forward);
        assert_eq!(unit_swap_dir(GpuEngine, AmdSmu), SwapDir::Forward);
        assert_eq!(unit_swap_dir(AmdSmu, ThermalFans), SwapDir::Back);
        assert_eq!(unit_swap_dir(AmdSmu, CpuCores), SwapDir::Back);
        assert_eq!(unit_swap_dir(CpuCores, AmdSmu), SwapDir::Forward);
    }

    #[test]
    fn q_enters_back_and_e_enters_forward() {
        assert_eq!(cycle_dir(1), SwapDir::Forward);
        assert_eq!(cycle_dir(-1), SwapDir::Back);
    }

    #[test]
    fn unit_icons_and_crumbs_follow_unit_order() {
        let icons = HardwareUnit::ALL.map(unit_icon);
        assert_eq!(
            icons,
            [EndfieldIcon::Cpu, EndfieldIcon::Gpu, EndfieldIcon::Fan, EndfieldIcon::Smu]
        );
        let crumbs = HardwareUnit::ALL.map(unit_crumb);
        assert_eq!(crumbs, ["CORES", "GPU", "THERMAL", "SMU"]);
    }

    #[test]
    fn avatar_code_marks_the_locked_unit() {
        assert_eq!(avatar_code(HardwareUnit::CpuCores, false).as_ref(), "01");
        assert_eq!(avatar_code(HardwareUnit::AmdSmu, false).as_ref(), "04");
        assert_eq!(avatar_code(HardwareUnit::AmdSmu, true).as_ref(), "04 · LOCK");
    }

    #[test]
    fn rail_items_match_each_unit_sub_views() {
        assert_eq!(
            rail_items(HardwareUnit::CpuCores, Lang::Zh),
            vec![
                EfRailItem::new(EndfieldIcon::Cpu, "总览"),
                EfRailItem::new(EndfieldIcon::Processes, "进程"),
            ]
        );
        assert_eq!(
            rail_items(HardwareUnit::GpuEngine, Lang::En),
            vec![
                EfRailItem::new(EndfieldIcon::Gpu, "TUNE"),
                EfRailItem::new(EndfieldIcon::Layers, "PROFILES"),
            ]
        );
        assert_eq!(
            rail_items(HardwareUnit::ThermalFans, Lang::Zh),
            vec![
                EfRailItem::new(EndfieldIcon::Fan, "曲线"),
                EfRailItem::new(EndfieldIcon::Sliders, "调优"),
            ]
        );
        assert_eq!(
            rail_items(HardwareUnit::AmdSmu, Lang::En),
            vec![
                EfRailItem::new(EndfieldIcon::Smu, "CO+PBO"),
                EfRailItem::new(EndfieldIcon::Activity, "SENSORS"),
            ]
        );
    }
}
