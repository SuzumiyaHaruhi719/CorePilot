//! CHAMBER 4 (`// PROTOCOLS`): game OSD and taskbar, optimizer, and system settings.
//!
//! `EfStage` field backdrop with the `PROTOCOL` ghost word, the chamber header, a wedge tab strip
//! with the clickable Q / E keycaps, and the section body behind a directional `motion::swap`.
//! Only the active section entity (`ProtoOsdView`, `ProtoOptimizeView` or `ProtoSettingsView`)
//! stays mounted; the previous one is kept only while the swap plays its exit.

use std::cell::Cell;

use corepilot_theme::ef::motion::{self, SwapDir};
use corepilot_theme::ef::{EfChamberHeader, EfStage, EfTab, EfTabs, StageKind, TabsKind};
use corepilot_theme::{EndfieldIcon, Lang};
use gpui_kit::base::v_flex;
use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, px,
};

use crate::app_model::ProtocolSection;
use crate::views::proto_optimize::ProtoOptimizeView;
use crate::views::proto_osd::ProtoOsdView;
use crate::views::proto_settings::ProtoSettingsView;

/// Base delay of the staggered body entrance (G2).
const BODY_ENTER_DELAY_MS: u64 = 120;
/// Offset the body regions rise from (G2).
const BODY_ENTER_FROM: (f32, f32) = (0.0, motion::ENTER_RISE);

enum ActiveProtocolChild {
    Osd(Entity<ProtoOsdView>),
    Optimize(Entity<ProtoOptimizeView>),
    Settings(Entity<ProtoSettingsView>),
}

impl ActiveProtocolChild {
    fn view(&self) -> AnyView {
        match self {
            Self::Osd(entity) => entity.clone().into(),
            Self::Optimize(entity) => entity.clone().into(),
            Self::Settings(entity) => entity.clone().into(),
        }
    }

    fn set_active(&self, active: bool, cx: &mut App) {
        match self {
            Self::Osd(v) => v.update(cx, |osd, cx| osd.set_active(active, cx)),
            Self::Optimize(v) => v.update(cx, |opt, cx| opt.set_active(active, cx)),
            Self::Settings(_) => {}
        }
    }
}

/// CHAMBER 4 shell view.
pub struct ProtocolsOverlayView {
    active: bool,
    section: ProtocolSection,
    child: ActiveProtocolChild,
    /// Swap key and entity of the previous section while `motion::swap` plays its exit.
    leaving: Option<(u64, AnyView)>,
    /// Chamber activation counter: replays the header and body entrance on every chamber entry.
    activation: u64,
    /// Direction the section body enters from on the next swap.
    swap_dir: SwapDir,
}

impl ProtocolsOverlayView {
    pub fn new(
        initial_section: ProtocolSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let child = Self::build_child(initial_section, window, cx);
        Self {
            active: true,
            section: initial_section,
            child,
            leaving: None,
            activation: 0,
            swap_dir: SwapDir::None,
        }
    }

    pub fn set_section(
        &mut self,
        section: ProtocolSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.section == section {
            return;
        }
        self.swap_dir = swap_dir(self.section, section);
        let previous_key = swap_key(self.section);
        self.section = section;
        let previous = std::mem::replace(&mut self.child, Self::build_child(section, window, cx));
        // The previous section stops its telemetry now and stays mounted only while it leaves; an
        // inactive chamber shows no exit, so there it is dropped at once (0 idle cost).
        previous.set_active(false, cx);
        self.leaving = self.active.then(|| (previous_key, previous.view()));
        if !self.active {
            self.child.set_active(false, cx);
        }
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.child.set_active(active, cx);
        if active {
            self.activation = self.activation.wrapping_add(1);
            cx.notify();
        } else {
            // The chamber stops rendering, so a section exit in flight would never be finished.
            self.leaving = None;
        }
    }

    pub fn cycle_section(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = ProtocolSection::ALL.len() as isize;
        let cur = self.section.index() as isize;
        let next = ((cur + delta).rem_euclid(count)) as usize;
        self.set_section(ProtocolSection::from_index(next), window, cx);
        self.swap_dir = cycle_dir(delta);
    }

    fn build_child(
        section: ProtocolSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ActiveProtocolChild {
        match section {
            ProtocolSection::OsdTaskbar => {
                ActiveProtocolChild::Osd(cx.new(|cx| ProtoOsdView::new(window, cx)))
            }
            ProtocolSection::Optimize => {
                ActiveProtocolChild::Optimize(cx.new(|cx| ProtoOptimizeView::new(window, cx)))
            }
            ProtocolSection::Settings => {
                ActiveProtocolChild::Settings(cx.new(|cx| ProtoSettingsView::new(window, cx)))
            }
        }
    }
}

fn section_icon(section: ProtocolSection) -> EndfieldIcon {
    match section {
        ProtocolSection::OsdTaskbar => EndfieldIcon::Osd,
        ProtocolSection::Optimize => EndfieldIcon::Optimize,
        ProtocolSection::Settings => EndfieldIcon::Settings,
    }
}

fn section_code(section: ProtocolSection) -> &'static str {
    match section {
        ProtocolSection::OsdTaskbar => "01",
        ProtocolSection::Optimize => "02",
        ProtocolSection::Settings => "03",
    }
}

fn section_en_header(section: ProtocolSection) -> &'static str {
    match section {
        ProtocolSection::OsdTaskbar => "TACTICAL OSD & TASKBAR MONITOR",
        ProtocolSection::Optimize => "QUICK OPTIMIZE & DEEP SYSTEM TWEAKS",
        ProtocolSection::Settings => "SYSTEM PREFERENCES, NETWORK & UPDATES",
    }
}

/// Last chamber-header crumb for the active section.
fn section_crumb(section: ProtocolSection) -> &'static str {
    match section {
        ProtocolSection::OsdTaskbar => "OSD",
        ProtocolSection::Optimize => "OPTIMIZE",
        ProtocolSection::Settings => "SETTINGS",
    }
}

/// `motion::swap` key of a section body.
fn swap_key(section: ProtocolSection) -> u64 {
    section.index() as u64
}

/// Section body entrance: from the right when the section index grows, else from the left.
fn swap_dir(from: ProtocolSection, to: ProtocolSection) -> SwapDir {
    if to.index() > from.index() {
        SwapDir::Forward
    } else {
        SwapDir::Back
    }
}

/// Section body entrance of a `Q` / `E` step (R5 A5): `E` (next) enters `Forward` and `Q`
/// (previous) `Back`, also when the section wraps around.
fn cycle_dir(delta: isize) -> SwapDir {
    if delta < 0 { SwapDir::Back } else { SwapDir::Forward }
}

/// Section step of a tab-strip keycap: Q (`Back`) goes to the previous section, E to the next.
fn keycap_delta(dir: SwapDir) -> isize {
    if dir == SwapDir::Back { -1 } else { 1 }
}

impl Render for ProtocolsOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let section = self.section;
        let activation = self.activation;

        let header = EfChamberHeader::new("proto-header", section.label(lang))
            .crumbs(["COREPILOT", "PROTOCOLS", section_crumb(section)])
            .code("PRT-04")
            .subtitle(section_en_header(section))
            .counter(format!("{}/03", section_code(section)))
            .epoch(activation);

        let items = ProtocolSection::ALL
            .into_iter()
            .map(|sec| EfTab::new(sec.label(lang)).icon(section_icon(sec)))
            .collect();
        let select = cx.listener(|this, ix: &usize, window, cx| {
            this.set_section(ProtocolSection::from_index(*ix), window, cx);
        });
        let cycle = cx.listener(|this, dir: &SwapDir, window, cx| {
            this.cycle_section(keycap_delta(*dir), window, cx);
        });
        let tabs = EfTabs::new("proto-tabs", TabsKind::Wedge, items, section.index())
            .keycaps("Q", "E")
            .on_select(move |ix, window, cx| select(&ix, window, cx))
            .on_keycap(move |dir, window, cx| cycle(&dir, window, cx));

        let key = swap_key(section);
        let child = self.child.view();
        let leaving = self.leaving.take();
        let leaving_shown = Cell::new(false);
        let body = motion::swap(
            "proto-section",
            key,
            self.swap_dir,
            |k, _, _| {
                if k == key {
                    return Some(child.clone().into_any_element());
                }
                match &leaving {
                    Some((leaving_key, view)) if *leaving_key == k => {
                        leaving_shown.set(true);
                        Some(view.clone().into_any_element())
                    }
                    _ => None,
                }
            },
            window,
            cx,
        );
        // The previous section stays mounted only while the swap still draws its exit.
        if leaving_shown.get() {
            self.leaving = leaving;
        }

        EfStage::new(StageKind::Field).ghost("PROTOCOL").child(
            v_flex()
                .size_full()
                .pt(px(16.))
                .px(px(24.))
                .pb(px(16.))
                .child(header)
                .child(motion::enter_staggered(
                    div().w_full().child(tabs),
                    ("proto-tabs-in", activation),
                    0,
                    BODY_ENTER_FROM,
                    BODY_ENTER_DELAY_MS,
                    cx,
                ))
                .child(motion::enter_staggered(
                    div().flex_1().min_h_0().w_full().mt(px(12.)).child(body),
                    ("proto-body-in", activation),
                    1,
                    BODY_ENTER_FROM,
                    BODY_ENTER_DELAY_MS,
                    cx,
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crumb_names_each_section() {
        assert_eq!(section_crumb(ProtocolSection::OsdTaskbar), "OSD");
        assert_eq!(section_crumb(ProtocolSection::Optimize), "OPTIMIZE");
        assert_eq!(section_crumb(ProtocolSection::Settings), "SETTINGS");
    }

    #[test]
    fn swap_enters_forward_only_when_the_index_grows() {
        use ProtocolSection::{Optimize, OsdTaskbar, Settings};
        assert_eq!(swap_dir(OsdTaskbar, Optimize), SwapDir::Forward);
        assert_eq!(swap_dir(Optimize, Settings), SwapDir::Forward);
        assert_eq!(swap_dir(OsdTaskbar, Settings), SwapDir::Forward);
        assert_eq!(swap_dir(Settings, Optimize), SwapDir::Back);
        assert_eq!(swap_dir(Settings, OsdTaskbar), SwapDir::Back);
        assert_eq!(swap_dir(Optimize, OsdTaskbar), SwapDir::Back);
    }

    #[test]
    fn q_enters_back_and_e_enters_forward() {
        assert_eq!(cycle_dir(1), SwapDir::Forward);
        assert_eq!(cycle_dir(-1), SwapDir::Back);
    }

    #[test]
    fn swap_keys_are_the_section_indices() {
        for (ix, section) in ProtocolSection::ALL.into_iter().enumerate() {
            assert_eq!(swap_key(section), ix as u64);
        }
    }

    #[test]
    fn q_keycap_steps_back_and_e_keycap_steps_forward() {
        assert_eq!(keycap_delta(SwapDir::Back), -1);
        assert_eq!(keycap_delta(SwapDir::Forward), 1);
    }
}
