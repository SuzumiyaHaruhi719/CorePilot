//! Keep pointer and tween invalidations local. The CPU page remains the
//! single owner of the sampler, topology, group edits and process actions.
use super::{motion, HwCpuView, SwapDir};
use gpui_kit::{div, Context, Entity, IntoElement, Render, Subscription, WeakEntity, Window};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Stage(Option<u8>),
    Details,
}

pub(super) struct Panel {
    owner: WeakEntity<HwCpuView>,
    kind: Kind,
    _updates: Subscription,
}

impl Panel {
    pub(super) fn new(owner: &Entity<HwCpuView>, kind: Kind, cx: &mut Context<Self>) -> Self {
        Self {
            owner: owner.downgrade(),
            kind,
            _updates: cx.observe(owner, |_, _, cx| cx.notify()),
        }
    }

    pub(super) fn hover(&mut self, next: Option<u8>, cx: &mut Context<Self>) {
        if let Kind::Stage(previous) = &mut self.kind {
            if *previous != next {
                *previous = next;
                cx.notify();
            }
        }
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        owner.update(cx, |cpu, cx| match self.kind {
            Kind::Stage(hovered) => cpu.render_stage(hovered, window, cx).into_any_element(),
            Kind::Details => {
                let sub_view = cpu.sub_view;
                motion::swap(
                    "cpu-wing",
                    sub_view as u64,
                    if sub_view == 1 {
                        SwapDir::Forward
                    } else {
                        SwapDir::Back
                    },
                    |key, window, cx| {
                        Some(if key == 0 {
                            cpu.render_groups_wing(&self.owner, &owner, window, cx)
                        } else {
                            cpu.render_processes_wing(&self.owner, &owner, window, cx)
                        })
                    },
                    window,
                    cx,
                )
            }
        })
    }
}
