//! `ef::overlay` (see `design-system/API.md`): dialog, confirm bar, toast, tooltip, hazard banner
//! and scrim.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    canvas, div, point, px, relative, size, AnyElement, AnyView, App, AppContext as _, Bounds,
    BoxShadow, ClickEvent, Context, ElementId, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Pixels, Render, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window,
};

use super::button::{EfIconButton, EfPill, IconButtonKind, PillKind};
use super::focus;
use super::motion::{self, dur, WipeFrom};
use super::shape;
use super::tokens::{Ef, EfTone};
use super::typo::{ef_text, EfText};
use crate::icons::{endfield_icon, EndfieldIcon};
use crate::motion::CubicBezier;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type CloseFn = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

const DIALOG_WIDTH: f32 = 520.0;
const BAND_HEIGHT: f32 = 72.0;
const TOOLTIP_ID: &str = "ef-tooltip";

fn sub_id(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

fn epoch_id(id: &ElementId, name: &'static str, epoch: u64) -> ElementId {
    sub_id(&sub_id(id, name), epoch.to_string())
}

fn tone_color(ef: &Ef, tone: EfTone) -> Hsla {
    match tone {
        EfTone::Neutral => ef.ink_secondary,
        EfTone::Ok => ef.ok,
        EfTone::Notice => ef.notice,
        EfTone::Danger => ef.danger,
    }
}

fn fade_in(seconds: f32, total_ms: u64) -> f32 {
    motion::seg(
        seconds,
        0.0,
        total_ms as f32 / 1000.0,
        CubicBezier::STANDARD,
    )
}

fn right_half(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let half = bounds.size.width * 0.5;
    Bounds::new(
        point(bounds.origin.x + half, bounds.origin.y),
        size(half, bounds.size.height),
    )
}

fn panel_width(width: f32) -> f32 {
    if width.is_finite() && width >= 1.0 {
        width
    } else {
        DIALOG_WIDTH
    }
}

fn is_escape(key: &str) -> bool {
    key.eq_ignore_ascii_case("escape")
}

/// Presence amount clamped to 0..=1 (1 = fully there); a non-finite amount counts as gone.
fn amount(t: f32) -> f32 {
    if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// `el` at opacity `t` while `t` is below 1; at 1 it is left as it is (today's look).
fn faded<E: Styled>(el: E, t: f32) -> E {
    if t < 1.0 {
        el.opacity(t)
    } else {
        el
    }
}

/// Confirm-bar height wipe at amount `t`: `(gap, visible)`, the visible strip `visible` px high
/// with `gap` px cut off above and below it, so it closes toward the band's centre line.
fn band_clip(t: f32) -> (f32, f32) {
    let visible = BAND_HEIGHT * t;
    ((BAND_HEIGHT - visible) * 0.5, visible)
}

/// Downward offset in px of a dialog panel at amount `t`: `(1 − t) × 14`.
fn panel_drop(t: f32) -> f32 {
    (1.0 - t) * motion::ENTER_RISE
}

/// Modal dialog panel. The panel holds a focus trap (`focus::trap`): it takes focus when the
/// dialog opens and the shell keeps `Tab` inside the panel.
#[derive(IntoElement)]
pub struct EfDialog {
    id: ElementId,
    title: SharedString,
    code: Option<SharedString>,
    width: f32,
    on_close: Option<CloseFn>,
    dismiss_on_scrim: bool,
    body: Option<AnyElement>,
    footer: Vec<AnyElement>,
    presence: f32,
}

impl EfDialog {
    /// Creates a dialog with a `ModuleTitle` header.
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            code: None,
            width: DIALOG_WIDTH,
            on_close: None,
            dismiss_on_scrim: false,
            body: None,
            footer: Vec::new(),
            presence: 1.0,
        }
    }

    /// Amount `t` of the dialog (1 = fully there, the default), from `motion::presence` with
    /// `dur::LEAVE`: the panel is drawn at opacity `t`, `(1 − t) × 14` px lower, and its scrim
    /// dims at amount `t`. Below 1 the panel takes no pointer input and ignores `Escape`.
    pub fn presence(mut self, t: f32) -> Self {
        self.presence = t;
        self
    }

    /// Code line under the title.
    pub fn code(mut self, text: impl Into<SharedString>) -> Self {
        self.code = Some(text.into());
        self
    }

    /// Panel width in px (default 520).
    pub fn width(mut self, px: f32) -> Self {
        self.width = px;
        self
    }

    /// Handler for the close medallion (drawn only when this is set) and Escape.
    pub fn on_close(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    /// A click on the scrim calls `on_close` (default off).
    pub fn dismiss_on_scrim(mut self, yes: bool) -> Self {
        self.dismiss_on_scrim = yes;
        self
    }

    /// Dialog body content.
    pub fn body(mut self, el: impl IntoElement) -> Self {
        self.body = Some(el.into_any_element());
        self
    }

    /// Footer content, right-aligned with 8 px gaps.
    pub fn footer(mut self, el: impl IntoElement) -> Self {
        self.footer.push(el.into_any_element());
        self
    }
}

impl RenderOnce for EfDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let t = amount(self.presence);

        // Takes focus the first time the dialog renders; tracked on the panel, it keeps `Tab`
        // inside the panel while the dialog is shown.
        let trap = focus::trap(id.clone(), window, cx);

        let hatch = ef.chart_grid;
        let close = self.on_close.clone().map(|on_close| {
            EfIconButton::new(
                sub_id(&id, "close"),
                EndfieldIcon::Close,
                IconButtonKind::Close,
            )
            .on_click(move |event, window, cx| on_close(event, window, cx))
        });
        let scrim_close = self.on_close.clone().filter(|_| self.dismiss_on_scrim);
        let title = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(ef_text(EfText::ModuleTitle, self.title, ef.on_dark, cx))
            .when_some(self.code, |this, code| {
                this.child(ef_text(EfText::Label, code, ef.on_dark_secondary, cx))
            });
        let header = h_flex()
            .relative()
            .h(px(64.))
            .px(px(20.))
            .bg(ef.band)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        shape::paint_hatch(window, right_half(bounds), hatch)
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(title)
            .children(close);

        let mut panel = v_flex()
            .w(px(panel_width(self.width)))
            .bg(ef.surface)
            .shadow(vec![BoxShadow {
                color: ef.shadow,
                offset: point(px(0.), px(6.)),
                blur_radius: px(10.),
                spread_radius: px(-2.),
                inset: false,
            }])
            .when(t < 1.0, |this| this.relative().top(px(panel_drop(t))))
            .track_focus(&trap)
            .child(motion::wipe(
                header,
                sub_id(&id, "header"),
                WipeFrom::Center,
                dur::BAND_IN,
                0,
                cx,
            ));
        if let Some(body) = self.body {
            panel = panel.child(motion::enter(
                div().p(px(20.)).child(body),
                sub_id(&id, "body"),
                (0.0, motion::ENTER_RISE),
                80,
                cx,
            ));
        }
        if !self.footer.is_empty() {
            panel = panel.child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .py(px(16.))
                    .px(px(20.))
                    .border_t_1()
                    .border_color(ef.line_soft)
                    .children(self.footer),
            );
        }
        // A leaving panel takes no pointer input (R4-CAPABILITIES.md part M): a transparent cover
        // over its content, and its `Escape` does nothing.
        let leaving = t < 1.0;
        panel = panel.when(leaving, |this| this.child(div().absolute().inset_0().occlude()));
        if let Some(on_close) = self.on_close {
            panel = panel.on_key_down(move |event: &KeyDownEvent, window, cx| {
                if leaving {
                    return;
                }
                if is_escape(&event.keystroke.key) {
                    cx.stop_propagation();
                    on_close(&ClickEvent::default(), window, cx);
                }
            });
        }

        EfScrim::new(sub_id(&id, "scrim"))
            .presence(t)
            .when_some(scrim_close, |scrim, on_close| {
                scrim.on_click(move |event, window, cx| on_close(event, window, cx))
            })
            .child(faded(panel, t))
    }
}

/// Confirmation bar with optional countdown. The band holds a focus trap (`focus::trap`): it
/// takes focus when the bar opens and the shell keeps `Tab` inside the band.
#[derive(IntoElement)]
pub struct EfConfirmBar {
    id: ElementId,
    title: SharedString,
    desc: Option<SharedString>,
    countdown: Option<u32>,
    danger: bool,
    on_confirm: Option<ClickHandler>,
    on_cancel: Option<ClickHandler>,
    confirm_label: Option<SharedString>,
    cancel_label: Option<SharedString>,
    presence: f32,
}

impl EfConfirmBar {
    /// Creates a confirm bar with a `Section` title.
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            desc: None,
            countdown: None,
            danger: false,
            on_confirm: None,
            on_cancel: None,
            confirm_label: None,
            cancel_label: None,
            presence: 1.0,
        }
    }

    /// Amount `t` of the bar (1 = fully there, the default), from `motion::presence` with
    /// `dur::BAND_OUT`: the band's visible height is `t ×` its height, closing toward its centre
    /// line, and its content is drawn at opacity `t`. Below 1 the band takes no pointer input.
    pub fn presence(mut self, t: f32) -> Self {
        self.presence = t;
        self
    }

    /// Description line under the title.
    pub fn desc(mut self, text: impl Into<SharedString>) -> Self {
        self.desc = Some(text.into());
        self
    }

    /// Seconds left, shown before the pills.
    pub fn countdown(mut self, secs: u32) -> Self {
        self.countdown = Some(secs);
        self
    }

    /// Destructive variant: hazard strip and `Danger` confirm pill.
    pub fn danger(mut self, b: bool) -> Self {
        self.danger = b;
        self
    }

    /// Handler for the confirm pill.
    pub fn on_confirm(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Box::new(f));
        self
    }

    /// Handler for the cancel pill.
    pub fn on_cancel(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(f));
        self
    }

    /// Label of the confirm pill; the pill is shown only when set.
    pub fn confirm_label(mut self, text: impl Into<SharedString>) -> Self {
        self.confirm_label = Some(text.into());
        self
    }

    /// Label of the cancel pill; the pill is shown only when set.
    pub fn cancel_label(mut self, text: impl Into<SharedString>) -> Self {
        self.cancel_label = Some(text.into());
        self
    }
}

impl RenderOnce for EfConfirmBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let t = amount(self.presence);
        // Takes focus the first time the bar renders; tracked on the band, it keeps `Tab` inside
        // the band while the bar is shown.
        let trap = focus::trap(id.clone(), window, cx);
        let stripe_a = ef.notice;
        let stripe_b = ef.on_yellow;

        // The text column's own opacity belongs to its entrance, so the amount fades its lines.
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(faded(
                ef_text(EfText::Section, self.title, ef.on_dark, cx),
                t,
            ))
            .when_some(self.desc, |this, desc| {
                this.child(faded(
                    ef_text(EfText::Caption, desc, ef.on_dark_secondary, cx),
                    t,
                ))
            });

        let mut pills = h_flex().ml(px(16.)).gap(px(8.));
        let mut index = 0;
        if let Some(label) = self.cancel_label {
            let mut pill = EfPill::new(
                sub_id(&id, "cancel"),
                label,
                EndfieldIcon::Close,
                PillKind::Cancel,
            );
            if let Some(f) = self.on_cancel {
                pill = pill.on_click(f);
            }
            pills = pills.child(motion::enter_staggered(
                div().child(pill),
                sub_id(&id, "cancel-in"),
                index,
                (0.0, motion::ENTER_RISE),
                160,
                cx,
            ));
            index += 1;
        }
        if let Some(label) = self.confirm_label {
            let kind = if self.danger {
                PillKind::Danger
            } else {
                PillKind::Confirm
            };
            let mut pill = EfPill::new(sub_id(&id, "confirm"), label, EndfieldIcon::Check, kind);
            if let Some(f) = self.on_confirm {
                pill = pill.on_click(f);
            }
            pills = pills.child(motion::enter_staggered(
                div().child(pill),
                sub_id(&id, "confirm-in"),
                index,
                (0.0, motion::ENTER_RISE),
                160,
                cx,
            ));
        }

        let (gap, visible) = band_clip(t);
        let clipped = t < 1.0;
        let band = h_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .when(clipped, |this| this.bottom(px(-gap)))
            .h(px(BAND_HEIGHT))
            .px(px(24.))
            .bg(ef.band)
            .occlude()
            .track_focus(&trap)
            .when(self.danger, |this| {
                this.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            shape::paint_hazard(window, bounds, stripe_a, stripe_b, 6.0)
                        },
                    )
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(8.)),
                )
            })
            .child(motion::enter(
                text,
                sub_id(&id, "text"),
                (0.0, motion::ENTER_RISE),
                120,
                cx,
            ))
            .when_some(self.countdown, |this, secs| {
                this.child(faded(
                    ef_text(EfText::NumeralUnit, secs.to_string(), ef.yellow, cx),
                    t,
                ))
            })
            .child(faded(pills, t))
            // A leaving band takes no pointer input (R4-CAPABILITIES.md part M).
            .when(clipped, |this| this.child(div().absolute().inset_0().occlude()));

        let wiped = motion::wipe(
            band,
            sub_id(&id, "wipe"),
            WipeFrom::Center,
            dur::BAND_IN,
            0,
            cx,
        );
        if !clipped {
            return wiped;
        }
        // The band keeps its full height and position inside a clip that shrinks toward the
        // band's centre line, so its content and hazard strip stand still while it closes.
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(gap))
            .h(px(visible))
            .overflow_hidden()
            .child(wiped)
            .into_any_element()
    }
}

/// Transient toast; `.epoch(u64)` replays it.
#[derive(IntoElement)]
pub struct EfToast {
    id: ElementId,
    text: SharedString,
    tone: EfTone,
    epoch: u64,
}

impl EfToast {
    /// Creates a toast with a `Body` text.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            tone: EfTone::Neutral,
            epoch: 0,
        }
    }

    /// Tone of the left bar.
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }

    /// Replay key: a new value plays the entrance again.
    pub fn epoch(mut self, epoch: u64) -> Self {
        self.epoch = epoch;
        self
    }
}

impl RenderOnce for EfToast {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;

        let strip = h_flex()
            .relative()
            .h(px(40.))
            .px(px(14.))
            .bg(ef.toast)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(4.))
                    .bg(tone_color(ef, self.tone)),
            )
            .child(ef_text(EfText::Body, self.text, ef.on_dark, cx));
        let entered = motion::enter(strip, epoch_id(&id, "in", self.epoch), (24.0, 0.0), 0, cx);

        motion::flicker(
            div()
                .absolute()
                .top(px(16.))
                .right(px(16.))
                .occlude()
                .child(entered),
            epoch_id(&id, "flicker", self.epoch),
            2,
            0,
            cx,
        )
    }
}

/// Tooltip body.
#[derive(IntoElement)]
pub struct EfTooltip {
    text: SharedString,
    detail: Option<SharedString>,
    hint: Option<SharedString>,
}

impl EfTooltip {
    /// Creates a tooltip with a `Caption` line.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            detail: None,
            hint: None,
        }
    }

    /// Second line in `Counter` style.
    pub fn detail(mut self, text: impl Into<SharedString>) -> Self {
        self.detail = Some(text.into());
        self
    }

    /// Last line in `Label` style.
    pub fn hint(mut self, text: impl Into<SharedString>) -> Self {
        self.hint = Some(text.into());
        self
    }
}

impl RenderOnce for EfTooltip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let seconds = motion::clock(TOOLTIP_ID, 0, dur::BUBBLE, window, cx);

        v_flex()
            .relative()
            .gap(px(2.))
            .max_w(px(320.))
            .py(px(6.))
            .px(px(8.))
            .bg(ef.band)
            .opacity(fade_in(seconds, dur::BUBBLE))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h(px(2.))
                    .w(relative(0.5))
                    .bg(ef.yellow),
            )
            .child(ef_text(EfText::Caption, self.text, ef.on_dark, cx))
            .when_some(self.detail, |this, detail| {
                this.child(ef_text(EfText::Counter, detail, ef.on_dark_secondary, cx))
            })
            .when_some(self.hint, |this, hint| {
                this.child(ef_text(EfText::Label, hint, ef.on_dark_secondary, cx))
            })
    }
}

/// View behind `tooltip`: renders `EfTooltip::new(text)`.
struct TooltipView {
    text: SharedString,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        EfTooltip::new(self.text.clone())
    }
}

/// Tooltip builder for GPUI's `.tooltip(...)`: a view that renders `EfTooltip::new(text)`.
pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        let view = TooltipView { text: text.clone() };
        cx.new(|_| view).into()
    }
}

/// Hazard banner; `.action(el)` is repeatable; default tone `Neutral`.
#[derive(IntoElement)]
pub struct EfHazardBanner {
    id: ElementId,
    title: SharedString,
    desc: Option<SharedString>,
    tone: EfTone,
    actions: Vec<AnyElement>,
    on_dismiss: Option<ClickHandler>,
    presence: f32,
    collapse: bool,
}

impl EfHazardBanner {
    /// Creates a banner with a `Section` title.
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            desc: None,
            tone: EfTone::Neutral,
            actions: Vec::new(),
            on_dismiss: None,
            presence: 1.0,
            collapse: false,
        }
    }

    /// Amount `t` of the banner (1 = fully there, the default), from `motion::presence`: the
    /// banner is drawn at opacity `t`; with `.collapse(true)` its height is also `t ×` its own.
    pub fn presence(mut self, t: f32) -> Self {
        self.presence = t;
        self
    }

    /// Wraps the banner in `motion::collapse` (default off): its height follows the amount of
    /// `.presence(t)`, measured from its content, so the content below it closes up as it leaves.
    pub fn collapse(mut self, on: bool) -> Self {
        self.collapse = on;
        self
    }

    /// Description line under the title.
    pub fn desc(mut self, text: impl Into<SharedString>) -> Self {
        self.desc = Some(text.into());
        self
    }

    /// Tone of the hazard strip and icon.
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }

    /// Appends a right-side action.
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }

    /// Adds a close button that calls `f`.
    pub fn on_dismiss(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Box::new(f));
        self
    }
}

impl RenderOnce for EfHazardBanner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let t = amount(self.presence);
        let tone = tone_color(ef, self.tone);
        let stripe_b = ef.on_yellow;

        let icon = motion::flicker(
            div().child(endfield_icon(EndfieldIcon::Warn, 16.0, tone)),
            sub_id(&id, "icon"),
            3,
            0,
            cx,
        );
        let text = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .child(ef_text(EfText::Section, self.title, ef.ink, cx))
            .when_some(self.desc, |this, desc| {
                this.child(ef_text(EfText::Caption, desc, ef.ink_secondary, cx))
            });

        let row = h_flex()
            .relative()
            .min_h(px(44.))
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(8.))
            .bg(ef.surface)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        shape::paint_hazard(window, bounds, tone, stripe_b, 6.0)
                    },
                )
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(8.)),
            )
            .child(icon)
            .child(text)
            .children(self.actions)
            .when_some(self.on_dismiss, |this, f| {
                this.child(
                    EfIconButton::new(
                        sub_id(&id, "dismiss"),
                        EndfieldIcon::Close,
                        IconButtonKind::Dark,
                    )
                    .on_click(f),
                )
            });

        let wiped = motion::wipe(
            faded(row, t),
            sub_id(&id, "wipe"),
            WipeFrom::Left,
            dur::BAND_IN,
            0,
            cx,
        );
        if self.collapse {
            motion::collapse(sub_id(&id, "collapse"), t, wiped, window, cx)
        } else {
            wiped
        }
    }
}

/// Dimming scrim behind modal content.
#[derive(IntoElement)]
pub struct EfScrim {
    id: ElementId,
    on_click: Option<ClickHandler>,
    free: bool,
    children: Vec<AnyElement>,
    presence: f32,
}

impl EfScrim {
    /// Creates a full-cover scrim.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            on_click: None,
            free: false,
            children: Vec::new(),
            presence: 1.0,
        }
    }

    /// Amount `t` of the scrim (1 = fully there, the default), from `motion::presence`: the dim
    /// is drawn at opacity `t` (on top of its own fade-in). Children are not faded; they take
    /// their own amount.
    pub fn presence(mut self, t: f32) -> Self {
        self.presence = t;
        self
    }

    /// Handler for clicks on the scrim outside its children.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Free layout: children are added as given (not centred, not wrapped); they position
    /// themselves inside the full-cover scrim and must `.occlude()` themselves.
    pub fn free(mut self) -> Self {
        self.free = true;
        self
    }

    /// Appends content, centered unless `free`.
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }
}

impl RenderOnce for EfScrim {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let seconds = motion::clock(sub_id(&self.id, "dim"), 0, dur::DIM, window, cx);
        let t = amount(self.presence);
        let free = self.free;
        let children = self.children;

        div()
            .id(self.id)
            .absolute()
            .inset_0()
            .when(!free, |this| this.flex().flex_col().items_center().justify_center())
            .occlude()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(ef.scrim)
                    .opacity(fade_in(seconds, dur::DIM) * t),
            )
            .map(|this| {
                if free {
                    this.children(children)
                } else {
                    this.children(
                        children
                            .into_iter()
                            .map(|child| div().occlude().child(child)),
                    )
                }
            })
            .when_some(self.on_click, |this, f| this.cursor_pointer().on_click(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_tone_maps_to_signal_tokens() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(tone_color(ef, EfTone::Neutral), ef.ink_secondary);
            assert_eq!(tone_color(ef, EfTone::Ok), ef.ok);
            assert_eq!(tone_color(ef, EfTone::Notice), ef.notice);
            assert_eq!(tone_color(ef, EfTone::Danger), ef.danger);
        }
    }

    #[test]
    fn fade_runs_from_zero_to_one_over_its_duration() {
        assert_eq!(fade_in(0.0, dur::DIM), 0.0);
        assert_eq!(fade_in(-1.0, dur::BUBBLE), 0.0);
        assert_eq!(fade_in(dur::DIM as f32 / 1000.0, dur::DIM), 1.0);
        assert_eq!(fade_in(5.0, dur::BUBBLE), 1.0);
        let mid = fade_in(0.07, dur::BUBBLE);
        assert!(mid > 0.0 && mid < 1.0);
    }

    #[test]
    fn hatch_covers_the_right_half_of_the_header() {
        let header = Bounds::new(point(px(10.), px(20.)), size(px(520.), px(64.)));
        let half = right_half(header);
        assert_eq!(half.origin, point(px(270.), px(20.)));
        assert_eq!(half.size, size(px(260.), px(64.)));
    }

    #[test]
    fn dialog_width_falls_back_to_default() {
        assert_eq!(panel_width(640.0), 640.0);
        assert_eq!(panel_width(f32::NAN), DIALOG_WIDTH);
        assert_eq!(panel_width(-4.0), DIALOG_WIDTH);
        assert_eq!(panel_width(f32::INFINITY), DIALOG_WIDTH);
    }

    #[test]
    fn escape_is_recognized_case_insensitively() {
        assert!(is_escape("escape"));
        assert!(is_escape("Escape"));
        assert!(!is_escape("enter"));
        assert!(!is_escape("esc"));
    }

    #[test]
    fn scrim_centres_its_children_unless_free() {
        assert!(!EfScrim::new("scrim").free);
        assert!(EfScrim::new("scrim").free().free);
    }

    #[test]
    fn dialog_scrim_dismissal_is_opt_in() {
        assert!(!EfDialog::new("dialog", "title").dismiss_on_scrim);
        assert!(
            EfDialog::new("dialog", "title")
                .dismiss_on_scrim(true)
                .dismiss_on_scrim
        );
        assert!(
            !EfDialog::new("dialog", "title")
                .dismiss_on_scrim(true)
                .dismiss_on_scrim(false)
                .dismiss_on_scrim
        );
    }

    #[test]
    fn epoch_changes_the_animation_id() {
        let id = ElementId::Name("toast".into());
        assert_ne!(epoch_id(&id, "in", 1), epoch_id(&id, "in", 2));
        assert_eq!(epoch_id(&id, "in", 3), epoch_id(&id, "in", 3));
    }

    #[test]
    fn amount_clamps_and_treats_non_finite_as_gone() {
        assert_eq!(amount(1.0), 1.0);
        assert_eq!(amount(0.25), 0.25);
        assert_eq!(amount(0.0), 0.0);
        assert_eq!(amount(-0.5), 0.0);
        assert_eq!(amount(3.0), 1.0);
        assert_eq!(amount(f32::NAN), 0.0);
        assert_eq!(amount(f32::INFINITY), 0.0);
        assert_eq!(amount(f32::NEG_INFINITY), 0.0);
    }

    #[test]
    fn faded_sets_an_opacity_only_below_one() {
        assert_eq!(faded(div(), 1.0).style().opacity, None);
        assert_eq!(faded(div(), 0.5).style().opacity, Some(0.5));
        assert_eq!(faded(div(), 0.0).style().opacity, Some(0.0));
    }

    #[test]
    fn band_clip_closes_toward_the_centre_line() {
        assert_eq!(band_clip(1.0), (0.0, BAND_HEIGHT));
        assert_eq!(band_clip(0.5), (18.0, 36.0));
        assert_eq!(band_clip(0.0), (36.0, 0.0));
        for t in [0.0, 0.1, 0.33, 0.5, 0.9, 1.0] {
            let (gap, visible) = band_clip(t);
            assert_eq!(gap * 2.0 + visible, BAND_HEIGHT);
            // The strip's centre stays on the band's centre line.
            assert_eq!(gap + visible * 0.5, BAND_HEIGHT * 0.5);
        }
    }

    #[test]
    fn panel_drops_fourteen_px_as_it_leaves() {
        assert_eq!(panel_drop(1.0), 0.0);
        assert_eq!(panel_drop(0.5), 7.0);
        assert_eq!(panel_drop(0.0), 14.0);
        assert_eq!(panel_drop(0.0), motion::ENTER_RISE);
    }

    #[test]
    fn presence_defaults_to_fully_there() {
        assert_eq!(EfDialog::new("dialog", "title").presence, 1.0);
        assert_eq!(EfConfirmBar::new("bar", "title").presence, 1.0);
        assert_eq!(EfScrim::new("scrim").presence, 1.0);
        assert_eq!(EfHazardBanner::new("banner", "title").presence, 1.0);
        assert_eq!(EfDialog::new("dialog", "title").presence(0.4).presence, 0.4);
        assert_eq!(EfConfirmBar::new("bar", "title").presence(0.4).presence, 0.4);
        assert_eq!(EfScrim::new("scrim").presence(0.4).presence, 0.4);
        assert_eq!(EfHazardBanner::new("banner", "title").presence(0.4).presence, 0.4);
    }

    #[test]
    fn banner_collapse_is_opt_in() {
        assert!(!EfHazardBanner::new("banner", "title").collapse);
        assert!(EfHazardBanner::new("banner", "title").collapse(true).collapse);
        assert!(
            !EfHazardBanner::new("banner", "title")
                .collapse(true)
                .collapse(false)
                .collapse
        );
    }
}
