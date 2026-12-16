//! `ef::control` (see `design-system/API.md`): toggles, segmented control, slider, checkbox,
//! stepper, swatch and readout.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BorderStyle, Bounds, BoxShadow, ClickEvent, Div, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill, point, px, quad,
    relative, size,
};

use super::focus::{FocusMark, focusable, focusable_with};
use super::motion::{self, dur, mix};
use super::shape;
use super::tokens::Ef;
use super::typo::{EfText, EfTextExt as _, ef_text};
use crate::icons::{EndfieldIcon, endfield_icon};
use crate::motion::CubicBezier;

type ValueHandler<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;
type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const DISABLED_OPACITY: f32 = 0.502;

const TOGGLE_W: f32 = 88.0;
const TOGGLE_W_WIDE: f32 = 104.0;
const TOGGLE_H: f32 = 26.0;
const TOGGLE_RADIUS: f32 = 13.0;
const KNOB_RATIO: f32 = 0.5425;

const SEGMENT_H: f32 = 30.0;
const SEGMENT_RADIUS: f32 = 15.0;
const SEGMENT_PAD_X: f32 = 14.0;

const SLIDER_H: f32 = 30.0;
const TRACK_H: f32 = 4.0;
const TICK_H: f32 = 4.0;
const TICK_GAP: f32 = 6.0;
const THUMB_W: f32 = 10.0;
const THUMB_H: f32 = 18.0;
const THUMB_RADIUS: f32 = 2.0;
const READOUT_GAP: f32 = 12.0;
const READOUT_W: f32 = 64.0;
const BUBBLE_GAP: f32 = 8.0;
const BUBBLE_PAD_X: f32 = 6.0;
const BUBBLE_PAD_Y: f32 = 3.0;
const CARET_W: f32 = 6.0;
const CARET_H: f32 = 4.0;
const KEY_STEP_FRACTION: f32 = 0.01;
const PAGE_STEP_FRACTION: f32 = 0.1;

const ROW_GAP: f32 = 8.0;
const CHECK_BOX: f32 = 16.0;
const CHECK_ICON: f32 = 10.0;

const STEPPER_H: f32 = 30.0;
const STEPPER_BAR_H: f32 = 24.0;
const STEPPER_RING_INSET: f32 = 2.0;
const STEPPER_DISC: f32 = 30.0;
const STEPPER_VALUE_MIN: f32 = 48.0;
const STEPPER_ICON: f32 = 12.0;
const STEPPER_LINE_W: f32 = 1.0;
const STEPPER_LINE_H: f32 = 11.0;
const STEPPER_LINE_GAP: f32 = 5.0;

const SHADOW_Y: f32 = 2.0;
const SHADOW_BLUR: f32 = 4.0;

const SWATCH: f32 = 24.0;
const SWATCH_GROW: f32 = 2.0;
const SWATCH_RING_GAP: f32 = 2.0;
const SWATCH_RING: f32 = 2.0;
const SWATCH_HALO: f32 = 3.0;

const READOUT_BRACKET_GAP: f32 = 4.0;

fn sub(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

fn set_flag(state: &Entity<bool>, value: bool, cx: &mut App) {
    state.update(cx, |current, cx| {
        if *current != value {
            *current = value;
            cx.notify();
        }
    });
}

/// `Enter` / `Space` activation (`focus::focusable`) that runs the click handler `f` with a
/// keyboard click event, as the kit's own keyboard click would.
fn keyboard_click(f: ClickHandler) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| f(&ClickEvent::default(), window, cx)
}

fn hover_amount(
    id: &ElementId,
    enabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<bool>, f32) {
    let (state, hovered) = motion::hover_state(id.clone(), window, cx);
    let t = motion::toward(sub(id, "hover"), enabled && hovered, dur::HOVER_COLOR, window, cx);
    (state, t)
}

fn unpack(bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
    (
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    )
}

fn usable(bounds: Bounds<Pixels>) -> bool {
    let (x, y, w, h) = unpack(bounds);
    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0
}

fn rect_bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn paint_rect(window: &mut Window, x: f32, y: f32, w: f32, h: f32, color: Hsla) {
    if w > 0.0 && h > 0.0 {
        window.paint_quad(fill(rect_bounds(x, y, w, h), color));
    }
}

fn paint_frame(window: &mut Window, outer: Bounds<Pixels>, width: f32, color: Hsla) {
    let (x, y, w, h) = unpack(outer);
    paint_rect(window, x, y, w, width, color);
    paint_rect(window, x, y + h - width, w, width, color);
    paint_rect(window, x, y + width, width, h - 2.0 * width, color);
    paint_rect(window, x + w - width, y + width, width, h - 2.0 * width, color);
}

/// Veil (`R3-CONTROLS.md` 3): an absolutely placed child, inset 0, with the parent's corner
/// radius, filled with `color`.
fn veil(color: Hsla, radius: f32) -> Div {
    div().absolute().inset_0().rounded(px(radius)).bg(color)
}

/// `0 2px 4px shadow` under a white capsule.
fn capsule_shadow(color: Hsla) -> BoxShadow {
    BoxShadow::new(px(0.0), px(SHADOW_Y), color).blur_radius(px(SHADOW_BLUR))
}

fn toggle_width(on_text: &str, off_text: &str) -> f32 {
    let wide = |text: &str| text.chars().count() > 3 || !text.is_ascii();
    if wide(on_text) || wide(off_text) {
        TOGGLE_W_WIDE
    } else {
        TOGGLE_W
    }
}

/// Knob width of a toggle `width` wide: `round(0.5425 × width)` (48 of 88, 56 of 104).
fn knob_width(width: f32) -> f32 {
    (KNOB_RATIO * width).round()
}

/// Knob left edge at knob progress `k`: 0 when on (`k` = 1), `width − knob width` when off.
/// The two resting boxes are also where the on and off words are centred.
fn knob_x(width: f32, k: f32) -> f32 {
    (width - knob_width(width)) * (1.0 - k)
}

/// Cell whose label reads as selected: the one the active capsule's centre is within half a cell
/// of, with the capsule at `at` cells from the left; `None` outside the `count` cells.
fn capsule_cell(at: f32, count: usize) -> Option<usize> {
    let nearest = at.round();
    (nearest.is_finite() && nearest >= 0.0 && nearest < count as f32).then_some(nearest as usize)
}

/// Option the segmented control selects for the key `key` (a gpui key name) with `selected` of
/// `count` options selected: `Left` / `Up` the previous one, `Right` / `Down` the next one, held
/// at either end (no wrap). With no option selected (`selected >= count`), `Right` / `Down`
/// select the first option and `Left` / `Up` the last one. `None` for any other key and without
/// options. The control has no disabled options, so none is skipped.
fn segment_key(selected: usize, count: usize, key: &str) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let current = (selected < count).then_some(selected);
    match key {
        "left" | "up" => Some(current.map_or(last, |i| i.saturating_sub(1))),
        "right" | "down" => Some(current.map_or(0, |i| (i + 1).min(last))),
        _ => None,
    }
}

/// Option that `Enter` / `Space` on the focused segmented control re-picks (handed to
/// `on_reselect`), as a click on the active cell does: the selected one, `None` while no option
/// of the `count` is selected (there is no active cell to click).
fn segment_activate(selected: usize, count: usize) -> Option<usize> {
    (selected < count).then_some(selected)
}

/// `toward`-style eased travel to a numeric target with an explicit curve (`motion::toward`
/// only follows a boolean with curve E). A retarget restarts from the position shown, so an
/// interrupted travel never jumps.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Slide {
    target: f32,
    from: f32,
    shown: f32,
    epoch: u64,
}

impl Slide {
    fn rest(value: f32) -> Self {
        Self {
            target: value,
            from: value,
            shown: value,
            epoch: 0,
        }
    }

    /// State after asking for `target`; `jump` lands on it at once without travel.
    fn retarget(self, target: f32, jump: bool) -> Self {
        if jump {
            Self {
                target,
                from: target,
                shown: target,
                epoch: self.epoch,
            }
        } else if target != self.target {
            Self {
                target,
                from: self.shown,
                shown: self.shown,
                epoch: self.epoch + 1,
            }
        } else {
            self
        }
    }

    fn moving(self) -> bool {
        self.from != self.target
    }

    /// State at eased progress `p` (0..=1) of the current travel; a finished travel comes to rest.
    fn advance(self, p: f32) -> Self {
        if p >= 1.0 {
            Self {
                from: self.target,
                shown: self.target,
                ..self
            }
        } else {
            Self {
                shown: self.from + (self.target - self.from) * p.max(0.0),
                ..self
            }
        }
    }
}

/// Shown position travelling to `target` over `total_ms` with `curve`. Frames are requested only
/// while travelling (`motion::clock`); with motion off the clock ends at once, so the end state shows.
fn slide(
    id: &ElementId,
    target: f32,
    jump: bool,
    total_ms: u64,
    curve: CubicBezier,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let target = if target.is_finite() { target } else { 0.0 };
    let state = window.use_keyed_state(id.clone(), cx, |_, _| Slide::rest(target));
    let stored = *state.read(cx);
    let mut next = stored.retarget(target, jump);
    if next.moving() {
        let seconds = motion::clock(sub(id, "clock"), next.epoch, total_ms, window, cx);
        next = next.advance(motion::seg(seconds, 0.0, total_ms as f32 / 1000.0, curve));
    }
    if next != stored {
        state.update(cx, |value, _| *value = next);
    }
    next.shown
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct SliderRange {
    min: f32,
    max: f32,
    step: Option<f32>,
}

impl SliderRange {
    fn new(min: f32, max: f32, step: Option<f32>) -> Self {
        Self {
            min,
            max,
            step: step.filter(|s| s.is_finite() && *s > 0.0),
        }
    }

    fn ordered(self) -> Option<(f32, f32)> {
        (self.min.is_finite() && self.max.is_finite())
            .then(|| (self.min.min(self.max), self.min.max(self.max)))
    }

    fn snap(self, value: f32) -> Option<f32> {
        let (lo, hi) = self.ordered()?;
        if !value.is_finite() {
            return None;
        }
        let snapped = match self.step {
            Some(step) => self.min + ((value - self.min) / step).round() * step,
            None => value,
        };
        snapped.is_finite().then(|| snapped.clamp(lo, hi))
    }

    fn fraction(self, value: f32) -> f32 {
        let span = self.max - self.min;
        let f = (value - self.min) / span;
        if span.abs() < f32::EPSILON || !f.is_finite() {
            0.0
        } else {
            f.clamp(0.0, 1.0)
        }
    }

    fn value_at(self, x: f32, x0: f32, span: f32) -> Option<f32> {
        if !(x.is_finite() && x0.is_finite() && span.is_finite()) || span < 1.0 {
            return None;
        }
        let f = ((x - x0) / span).clamp(0.0, 1.0);
        self.snap(self.min + f * (self.max - self.min))
    }

    fn value_in(self, x: f32, bounds: Bounds<Pixels>) -> Option<f32> {
        let (x0, span) = travel(bounds)?;
        self.value_at(x, x0, span)
    }

    fn nudge(self, value: f32, dir: f32) -> Option<f32> {
        let (lo, hi) = self.ordered()?;
        let step = self.step.unwrap_or((hi - lo) * KEY_STEP_FRACTION);
        if !(step.is_finite() && step > 0.0) {
            return None;
        }
        self.snap(value + dir * step)
    }

    /// One page from `value` in direction `dir`: a tenth of the range, snapped to a whole number
    /// of steps (at least one) when the slider has a step.
    fn page(self, value: f32, dir: f32) -> Option<f32> {
        let (lo, hi) = self.ordered()?;
        let tenth = (hi - lo) * PAGE_STEP_FRACTION;
        let amount = self
            .step
            .map_or(tenth, |step| (tenth / step).round().max(1.0) * step);
        if !(amount.is_finite() && amount > 0.0) {
            return None;
        }
        self.snap(value + dir * amount)
    }

    /// Value after the key `key` (a gpui key name) from `value`: `Left` / `Down` and `Right` /
    /// `Up` one step, `PageDown` / `PageUp` one page, `Home` / `End` the ends of the range.
    /// `None` for any other key or a range that cannot be stepped.
    fn key_value(self, value: f32, key: &str) -> Option<f32> {
        match key {
            "left" | "down" => self.nudge(value, -1.0),
            "right" | "up" => self.nudge(value, 1.0),
            "pagedown" => self.page(value, -1.0),
            "pageup" => self.page(value, 1.0),
            "home" => self.snap(self.min),
            "end" => self.snap(self.max),
            _ => None,
        }
    }
}

fn travel(bounds: Bounds<Pixels>) -> Option<(f32, f32)> {
    let (x, _, w, _) = unpack(bounds);
    let span = w - THUMB_W;
    (x.is_finite() && span.is_finite() && span >= 1.0).then_some((x + THUMB_W / 2.0, span))
}

fn value_text(value: f32, step: Option<f32>) -> SharedString {
    let decimals = step.map_or(0, |s| {
        (0..=3)
            .find(|d| {
                let scaled = s * 10f32.powi(*d);
                (scaled - scaled.round()).abs() < 1e-3
            })
            .unwrap_or(3)
    });
    SharedString::from(format!("{value:.*}", decimals as usize))
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct SliderDrag {
    active: bool,
    moved: bool,
    value: f32,
}

/// Track, fill and ticks; the thumb is a plain plate above them (`EfSlider::render`).
#[derive(Clone, Copy)]
struct SliderPaint {
    frac: f32,
    ticks: usize,
    track: Hsla,
    fill: Hsla,
    tick: Hsla,
}

fn paint_slider(window: &mut Window, bounds: Bounds<Pixels>, p: SliderPaint) {
    if !usable(bounds) {
        return;
    }
    let Some((x0, span)) = travel(bounds) else {
        return;
    };
    let (x, y, w, h) = unpack(bounds);
    let track_y = y + (h - TRACK_H) / 2.0;
    let thumb_x = x0 + span * p.frac;
    paint_rect(window, x, track_y, w, TRACK_H, p.track);
    paint_rect(window, x, track_y, thumb_x - x, TRACK_H, p.fill);
    shape::paint_ticks(
        window,
        rect_bounds(x0 - 0.5, track_y + TRACK_H + TICK_GAP, span + 1.0, TICK_H),
        p.ticks,
        p.tick,
    );
}

fn finish_drag(
    drag: &Entity<SliderDrag>,
    on_commit: Option<&ValueHandler<f32>>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = *drag.read(cx);
    if !state.active {
        return;
    }
    drag.update(cx, |value, cx| {
        *value = SliderDrag::default();
        cx.notify();
    });
    if let Some(f) = on_commit {
        f(state.value, window, cx);
    }
}

fn listen_drag(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    range: SliderRange,
    drag: Entity<SliderDrag>,
    on_change: Option<ValueHandler<f32>>,
    on_commit: Option<ValueHandler<f32>>,
) {
    let up_drag = drag.clone();
    let up_commit = on_commit.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if phase.bubble() {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            finish_drag(&drag, on_commit.as_ref(), window, cx);
            return;
        }
        let Some(value) = range.value_in(f32::from(ev.position.x), bounds) else {
            return;
        };
        let prev = *drag.read(cx);
        if !prev.active {
            return;
        }
        let next = SliderDrag {
            active: true,
            moved: true,
            value,
        };
        if next != prev {
            drag.update(cx, |state, cx| {
                *state = next;
                cx.notify();
            });
        }
        if let Some(f) = on_change.as_ref().filter(|_| value != prev.value) {
            f(value, window, cx);
        }
    });
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if !phase.bubble() && ev.button == MouseButton::Left {
            finish_drag(&up_drag, up_commit.as_ref(), window, cx);
        }
    });
}

/// `ON | OFF` capsule switch: a white knob over the on (left) or the off (right) word.
#[derive(IntoElement)]
pub struct EfToggle {
    id: ElementId,
    on: bool,
    on_text: SharedString,
    off_text: SharedString,
    on_change: Option<ValueHandler<bool>>,
    disabled: bool,
}

impl EfToggle {
    /// Creates a toggle showing the state `on`.
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self {
            id: id.into(),
            on,
            on_text: SharedString::new_static("ON"),
            off_text: SharedString::new_static("OFF"),
            on_change: None,
            disabled: false,
        }
    }

    /// Replaces the default `ON` / `OFF` words; the on word is drawn on the left.
    pub fn labels(
        mut self,
        on_text: impl Into<SharedString>,
        off_text: impl Into<SharedString>,
    ) -> Self {
        self.on_text = on_text.into();
        self.off_text = off_text.into();
        self
    }

    /// Handler receiving the new state when the toggle is clicked.
    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Dims the toggle and ignores input when true.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }
}

impl RenderOnce for EfToggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let interactive = !self.disabled;
        let on = self.on;
        let width = toggle_width(&self.on_text, &self.off_text);
        let knob_w = knob_width(width);
        let (hover, ht) = hover_amount(&self.id, interactive, window, cx);
        let (press, pressed) = motion::press_state(self.id.clone(), window, cx);
        let k = slide(
            &sub(&self.id, "knob"),
            if on { 1.0 } else { 0.0 },
            false,
            dur::KNOB,
            CubicBezier::SNAP,
            window,
            cx,
        );
        let lt = motion::toward(sub(&self.id, "label"), on, dur::TOGGLE_LABEL, window, cx);
        let knob = div()
            .absolute()
            .top_0()
            .left(px(knob_x(width, k)))
            .w(px(knob_w))
            .h(px(TOGGLE_H))
            .rounded(px(TOGGLE_RADIUS))
            .bg(mix(ef.capsule, ef.capsule_hover, ht))
            .border_1()
            .border_color(ef.capsule_rim)
            .when(interactive && pressed, |knob| {
                knob.child(veil(ef.press_veil, TOGGLE_RADIUS))
            });
        // Each word is centred on one resting box of the knob (k = 1 on, k = 0 off).
        let word = |text: SharedString, rest: f32, color: Hsla, cx: &App| {
            div()
                .absolute()
                .top_0()
                .left(px(knob_x(width, rest)))
                .w(px(knob_w))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .child(ef_text(EfText::ButtonSm, text, color, cx))
        };
        let on_word = word(self.on_text, 1.0, mix(ef.capsule_ink_off, ef.capsule_ink, lt), cx);
        let off_word = word(self.off_text, 0.0, mix(ef.capsule_ink, ef.capsule_ink_off, lt), cx);
        let mut toggle = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(TOGGLE_H))
            .rounded(px(TOGGLE_RADIUS))
            .bg(ef.track)
            .child(knob)
            .child(on_word)
            .child(off_word);
        if !interactive {
            return toggle.opacity(DISABLED_OPACITY);
        }
        let press_up = press.clone();
        let press_out = press.clone();
        toggle = toggle
            .cursor_pointer()
            .on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| set_flag(&press, true, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| set_flag(&press_up, false, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                set_flag(&press_out, false, cx)
            });
        let on_change = self.on_change;
        if let Some(f) = on_change.clone() {
            toggle = toggle.on_click(move |_, window, cx| f(!on, window, cx));
        }
        focusable(
            toggle,
            self.id,
            true,
            move |window, cx| {
                if let Some(f) = &on_change {
                    f(!on, window, cx);
                }
            },
            window,
            cx,
        )
    }
}

/// Segmented single-choice control.
#[derive(IntoElement)]
pub struct EfSegmented {
    id: ElementId,
    options: Vec<SharedString>,
    selected: usize,
    yellow: bool,
    width: Option<f32>,
    on_change: Option<ValueHandler<usize>>,
    on_reselect: Option<ValueHandler<usize>>,
    disabled: bool,
}

impl EfSegmented {
    /// Creates a segmented control over `options` with `selected` highlighted.
    pub fn new(id: impl Into<ElementId>, options: Vec<SharedString>, selected: usize) -> Self {
        Self {
            id: id.into(),
            options,
            selected,
            yellow: false,
            width: None,
            on_change: None,
            on_reselect: None,
            disabled: false,
        }
    }

    /// The active capsule is a `yellow_bar` fill without a rim, its label `on_yellow`.
    pub fn yellow(mut self) -> Self {
        self.yellow = true;
        self
    }

    /// Fixes the total width; columns share it equally.
    pub fn width(mut self, px: f32) -> Self {
        self.width = Some(px);
        self
    }

    /// Handler receiving the index of a newly picked segment.
    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Handler receiving the index of the selected segment when the user picks it again (a click
    /// on the active cell); `on_change` fires only on a change. Without it such a pick does
    /// nothing.
    pub fn on_reselect(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_reselect = Some(Rc::new(f));
        self
    }

    /// Dims the control and ignores input when true.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }
}

impl RenderOnce for EfSegmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let interactive = !self.disabled;
        let count = self.options.len();
        let selected = self.selected;
        let (capsule_fill, capsule_rim, selected_ink) = if self.yellow {
            (ef.yellow_bar, None, ef.on_yellow)
        } else {
            (ef.capsule, Some(ef.capsule_rim), ef.capsule_ink)
        };
        // Active capsule position in cells; it travels to a newly selected cell.
        let at = (selected < count).then(|| {
            motion::slide(sub(&self.id, "capsule"), selected as f32, dur::KNOB, window, cx)
        });
        let shown = at.and_then(|at| capsule_cell(at, count));
        let mut active_pressed = false;
        let mut cells = Vec::with_capacity(count);
        for (i, label) in self.options.into_iter().enumerate() {
            let item_id = sub(&self.id, format!("opt-{i}"));
            let active = i == selected;
            let (hover, ht) = hover_amount(&item_id, interactive && !active, window, cx);
            let ink = if shown == Some(i) {
                selected_ink
            } else {
                mix(ef.capsule_ink_off, ef.capsule, ht)
            };
            let mut item = div()
                .id(item_id.clone())
                .h(px(SEGMENT_H))
                .px(px(SEGMENT_PAD_X))
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .child(ef_text(EfText::Tab, label, ink, cx));
            if interactive {
                item = item.on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx));
                if active {
                    let (press, pressed) = motion::press_state(item_id, window, cx);
                    active_pressed = pressed;
                    let press_up = press.clone();
                    let press_out = press.clone();
                    item = item
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            set_flag(&press, true, cx)
                        })
                        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                            set_flag(&press_up, false, cx)
                        })
                        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                            set_flag(&press_out, false, cx)
                        });
                    if let Some(f) = self.on_reselect.clone() {
                        item = item
                            .cursor_pointer()
                            .on_click(move |_, window, cx| f(i, window, cx));
                    }
                } else {
                    item = item.cursor_pointer();
                    if let Some(f) = self.on_change.clone() {
                        item = item.on_click(move |_, window, cx| f(i, window, cx));
                    }
                }
            }
            cells.push(item);
        }
        let capsule = at.map(|at| {
            let cells = count as f32;
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(at / cells))
                .w(relative(1.0 / cells))
                .rounded(px(SEGMENT_RADIUS))
                .bg(capsule_fill)
                .when_some(capsule_rim, |capsule, rim| capsule.border_1().border_color(rim))
                .when(active_pressed, |capsule| {
                    capsule.child(veil(ef.press_veil, SEGMENT_RADIUS))
                })
        });
        let cols = u16::try_from(count).unwrap_or(u16::MAX);
        let row = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .grid()
            .grid_cols(cols)
            .h(px(SEGMENT_H))
            .rounded(px(SEGMENT_RADIUS))
            .bg(ef.track)
            .when_some(self.width, |row, w| row.w(px(w)))
            .when_some(capsule, |row, capsule| row.child(capsule))
            .children(cells);
        if !interactive {
            return row.opacity(DISABLED_OPACITY);
        }
        // One tab stop for the whole track; the arrow keys move the selection. `Enter` / `Space`
        // re-pick the selected option through `on_reselect`, as a click on the active cell does
        // (R4-CAPABILITIES 4.1 E); without it, or with no option selected, they do nothing.
        let on_change = self.on_change;
        let on_reselect = self.on_reselect;
        let activate = move |window: &mut Window, cx: &mut App| {
            if let (Some(f), Some(i)) = (&on_reselect, segment_activate(selected, count)) {
                f(i, window, cx);
            }
        };
        focusable(row, self.id, true, activate, window, cx).on_key_down(
            move |ev: &KeyDownEvent, window, cx| {
                let Some(next) = segment_key(selected, count, ev.keystroke.key.as_str()) else {
                    return;
                };
                cx.stop_propagation();
                if let Some(f) = on_change.as_ref().filter(|_| next != selected) {
                    f(next, window, cx);
                }
            },
        )
    }
}

/// Horizontal value slider.
#[derive(IntoElement)]
pub struct EfSlider {
    id: ElementId,
    value: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    ticks: usize,
    readout: Option<SharedString>,
    width: Option<f32>,
    on_change: Option<ValueHandler<f32>>,
    on_commit: Option<ValueHandler<f32>>,
    disabled: bool,
    on_plate: bool,
}

impl EfSlider {
    /// Creates a slider showing `value` within `min..=max`.
    pub fn new(id: impl Into<ElementId>, value: f32, min: f32, max: f32) -> Self {
        Self {
            id: id.into(),
            value,
            min,
            max,
            step: None,
            ticks: 0,
            readout: None,
            width: None,
            on_change: None,
            on_commit: None,
            disabled: false,
            on_plate: false,
        }
    }

    /// Snaps values to multiples of `step` from `min`; also the keyboard increment.
    pub fn step(mut self, step: f32) -> Self {
        self.step = Some(step);
        self
    }

    /// Draws `n` evenly spread tick marks under the track.
    pub fn ticks(mut self, n: usize) -> Self {
        self.ticks = n;
        self
    }

    /// Shows `[ text ]` to the right of the track and in the drag bubble.
    pub fn readout(mut self, text: impl Into<SharedString>) -> Self {
        self.readout = Some(text.into());
        self
    }

    /// Fixes the total width instead of filling the parent.
    pub fn width(mut self, px: f32) -> Self {
        self.width = Some(px);
        self
    }

    /// Handler receiving every changed value while dragging or stepping.
    pub fn on_change(mut self, f: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Handler receiving the final value on release or after a key step.
    pub fn on_commit(mut self, f: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }

    /// Dims the slider and ignores input when true.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }

    /// On a row band when true: the track is the `track` capsule grey, the readout a band readout
    /// (`EfReadout::on_plate`: value `row_ink`, brackets `row_ink_secondary`).
    pub fn on_plate(mut self, b: bool) -> Self {
        self.on_plate = b;
        self
    }
}

impl RenderOnce for EfSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            value,
            min,
            max,
            step,
            ticks,
            readout,
            width,
            on_change,
            on_commit,
            disabled,
            on_plate,
        } = self;
        let ef = Ef::of(cx);
        let interactive = !disabled;
        let range = SliderRange::new(min, max, step);
        let drag = window.use_keyed_state(sub(&id, "drag"), cx, |_, _| SliderDrag::default());
        let mut state = *drag.read(cx);
        if state.active && !interactive {
            state = SliderDrag::default();
            drag.update(cx, |value, _| *value = state);
        }
        let shown_value = if state.active { state.value } else { value };
        // Thumb: `toward`-style glide (curve E) over dur::THUMB; immediate while a drag moves.
        let frac = slide(
            &sub(&id, "thumb"),
            range.fraction(shown_value),
            state.active && state.moved,
            dur::THUMB,
            CubicBezier::STANDARD,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let bubble_t = motion::toward(sub(&id, "bubble"), state.active, dur::BUBBLE, window, cx);

        let paint = SliderPaint {
            frac,
            ticks,
            track: if on_plate { ef.track } else { ef.surface_muted },
            fill: ef.yellow_bar,
            tick: ef.tick,
        };
        // Thumb plate: its left edge travels 0 ..= w − THUMB_W, so its centre sits on the value.
        let thumb = div()
            .absolute()
            .left_0()
            .right(px(THUMB_W))
            .top_0()
            .bottom_0()
            .child(
                div()
                    .absolute()
                    .left(relative(frac))
                    .top(px((SLIDER_H - THUMB_H) / 2.0))
                    .w(px(THUMB_W))
                    .h(px(THUMB_H))
                    .rounded(px(THUMB_RADIUS))
                    .bg(ef.capsule)
                    .border_1()
                    .border_color(ef.capsule_rim),
            );
        let bounds_cell: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
        let prepaint_cell = bounds_cell.clone();
        let listeners = (interactive && state.active)
            .then(|| (drag.clone(), on_change.clone(), on_commit.clone()));
        let painter = canvas(
            move |bounds, _, _| prepaint_cell.set(Some(bounds)),
            move |bounds, _, window, _| {
                paint_slider(window, bounds, paint);
                if let Some((drag, on_change, on_commit)) = listeners {
                    listen_drag(window, bounds, range, drag, on_change, on_commit);
                }
            },
        )
        .absolute()
        .inset_0();

        let bubble = (bubble_t > 0.0).then(|| {
            let text = readout
                .clone()
                .unwrap_or_else(|| value_text(shown_value, range.step));
            let thumb_top = (SLIDER_H - THUMB_H) / 2.0;
            let yellow = ef.yellow;
            div()
                .absolute()
                .left(px(THUMB_W / 2.0))
                .right(px(THUMB_W / 2.0))
                .top_0()
                .bottom_0()
                .child(
                    div()
                        .absolute()
                        .left(relative(frac))
                        .bottom(px(SLIDER_H - (thumb_top - BUBBLE_GAP + CARET_H)))
                        .w(px(0.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .opacity(bubble_t)
                        .child(
                            div()
                                .flex_none()
                                .bg(yellow)
                                .px(px(BUBBLE_PAD_X))
                                .py(px(BUBBLE_PAD_Y))
                                .whitespace_nowrap()
                                .child(ef_text(EfText::Readout, text, ef.on_yellow, cx)),
                        )
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, _| {
                                    if let Some(path) = shape::caret_path(bounds) {
                                        window.paint_path(path, yellow);
                                    }
                                },
                            )
                            .flex_none()
                            .w(px(CARET_W))
                            .h(px(CARET_H)),
                        ),
                )
        });

        let mut track_area = div()
            .id(sub(&id, "track"))
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h(px(SLIDER_H))
            .child(painter)
            .child(thumb)
            .when_some(bubble, |area, bubble| area.child(bubble));
        if interactive {
            let down_drag = drag.clone();
            let down_change = on_change.clone();
            let up_drag = drag;
            let up_commit = on_commit.clone();
            track_area = track_area
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                    let Some(bounds) = bounds_cell.get() else {
                        return;
                    };
                    let Some(next) = range.value_in(f32::from(ev.position.x), bounds) else {
                        return;
                    };
                    cx.stop_propagation();
                    down_drag.update(cx, |state, cx| {
                        *state = SliderDrag {
                            active: true,
                            moved: false,
                            value: next,
                        };
                        cx.notify();
                    });
                    if let Some(f) = down_change.as_ref().filter(|_| next != value) {
                        f(next, window, cx);
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_: &MouseUpEvent, window, cx| {
                    finish_drag(&up_drag, up_commit.as_ref(), window, cx);
                });
        }

        let mut root = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(READOUT_GAP))
            .h(px(SLIDER_H))
            .child(track_area)
            .when_some(readout, |root, text| {
                root.child(
                    div()
                        .flex_none()
                        .w(px(READOUT_W))
                        .flex()
                        .justify_end()
                        .when(!on_plate, |slot| slot.text_color(ef.ink))
                        .child(EfReadout::new(text).on_plate(on_plate)),
                )
            });
        root = match width {
            Some(w) => root.flex_none().w(px(w)),
            None => root.w_full(),
        };
        if !interactive {
            return root.opacity(DISABLED_OPACITY);
        }
        // The tab stop is a layer over the whole slider, painted after the track: its focus
        // transfer on mouse down runs before the track's handler stops the event, so a click on
        // the track still focuses the slider. `Enter` / `Space` have no action on a slider.
        let keys = focusable(
            div().id(sub(&id, "keys")).absolute().inset_0(),
            id,
            true,
            |_, _| {},
            window,
            cx,
        )
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            let Some(next) = range.key_value(value, ev.keystroke.key.as_str()) else {
                return;
            };
            cx.stop_propagation();
            if next != value {
                if let Some(f) = &on_change {
                    f(next, window, cx);
                }
                if let Some(f) = &on_commit {
                    f(next, window, cx);
                }
            }
        });
        root.child(keys)
    }
}

/// Checkbox with an optional label.
#[derive(IntoElement)]
pub struct EfCheckbox {
    id: ElementId,
    checked: bool,
    label: Option<SharedString>,
    on_change: Option<ValueHandler<bool>>,
    disabled: bool,
}

impl EfCheckbox {
    /// Creates a checkbox showing `checked`.
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            label: None,
            on_change: None,
            disabled: false,
        }
    }

    /// Body text shown 8 px to the right of the box.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = Some(text.into());
        self
    }

    /// Handler receiving the new state when the checkbox is clicked.
    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Dims the checkbox and ignores input when true.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }
}

impl RenderOnce for EfCheckbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let interactive = !self.disabled;
        let checked = self.checked;
        let (hover, ht) = hover_amount(&self.id, interactive, window, cx);
        let ct = motion::toward(sub(&self.id, "check"), checked, dur::HOVER_COLOR, window, cx);
        let (box_fill, box_border) = if checked {
            (ef.yellow, ef.yellow)
        } else {
            (ef.well, mix(ef.line_strong, ef.ink, ht))
        };
        let check_box = div()
            .flex_none()
            .size(px(CHECK_BOX))
            .flex()
            .items_center()
            .justify_center()
            .bg(box_fill)
            .border_1()
            .border_color(box_border)
            .when(ct > 0.0, |check_box| {
                check_box.child(div().opacity(ct).child(endfield_icon(
                    EndfieldIcon::Check,
                    CHECK_ICON,
                    ef.on_yellow,
                )))
            });
        let mut row = div()
            .id(self.id.clone())
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .child(check_box)
            .when_some(self.label, |row, label| {
                row.child(ef_text(EfText::Body, label, ef.ink, cx))
            });
        if !interactive {
            return row.opacity(DISABLED_OPACITY);
        }
        row = row
            .cursor_pointer()
            .on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx));
        let on_change = self.on_change;
        if let Some(f) = on_change.clone() {
            row = row.on_click(move |_, window, cx| f(!checked, window, cx));
        }
        focusable(
            row,
            self.id,
            true,
            move |window, cx| {
                if let Some(f) = &on_change {
                    f(!checked, window, cx);
                }
            },
            window,
            cx,
        )
    }
}

/// White 30 px disc at one end of the stepper bar.
fn stepper_disc(
    id: ElementId,
    icon: EndfieldIcon,
    handler: Option<ClickHandler>,
    interactive: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let ef = Ef::of(cx);
    let live = interactive && handler.is_some();
    let radius = STEPPER_DISC / 2.0;
    let (hover, ht) = hover_amount(&id, live, window, cx);
    let (press, pressed) = motion::press_state(id.clone(), window, cx);
    let mut disc = div()
        .id(id.clone())
        .relative()
        .flex_none()
        .size(px(STEPPER_DISC))
        .rounded(px(radius))
        .flex()
        .items_center()
        .justify_center()
        .bg(mix(ef.capsule, ef.capsule_hover, ht))
        .border_1()
        .border_color(ef.capsule_rim)
        .shadow(vec![capsule_shadow(ef.shadow)])
        .when(live && pressed, |disc| disc.child(veil(ef.press_veil, radius)))
        .child(endfield_icon(icon, STEPPER_ICON, ef.capsule_ink));
    if let Some(f) = handler.filter(|_| interactive) {
        let press_up = press.clone();
        let press_out = press.clone();
        let click = f.clone();
        disc = disc
            .cursor_pointer()
            .on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| set_flag(&press, true, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| set_flag(&press_up, false, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                set_flag(&press_out, false, cx)
            })
            .on_click(move |ev, window, cx| click(ev, window, cx));
        disc = focusable(disc, id, true, keyboard_click(f), window, cx);
    }
    disc
}

/// `−  value  +` stepper: the wallet bar, a dark capsule with a white disc at each end.
#[derive(IntoElement)]
pub struct EfStepper {
    id: ElementId,
    value_text: SharedString,
    on_dec: Option<ClickHandler>,
    on_inc: Option<ClickHandler>,
    disabled: bool,
}

impl EfStepper {
    /// Creates a stepper showing `value_text` between the minus and plus discs.
    pub fn new(id: impl Into<ElementId>, value_text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            value_text: value_text.into(),
            on_dec: None,
            on_inc: None,
            disabled: false,
        }
    }

    /// Click handler of the minus disc.
    pub fn on_dec(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_dec = Some(Rc::new(f));
        self
    }

    /// Click handler of the plus disc.
    pub fn on_inc(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_inc = Some(Rc::new(f));
        self
    }

    /// Dims the stepper and ignores input when true.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }
}

impl RenderOnce for EfStepper {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let interactive = !self.disabled;
        let frame = ef.keycap_frame;
        let line = || {
            div()
                .flex_none()
                .w(px(STEPPER_LINE_W))
                .h(px(STEPPER_LINE_H))
                .bg(frame)
        };
        let dec = stepper_disc(
            sub(&self.id, "dec"),
            EndfieldIcon::Minus,
            self.on_dec,
            interactive,
            window,
            cx,
        );
        let inc = stepper_disc(
            sub(&self.id, "inc"),
            EndfieldIcon::Plus,
            self.on_inc,
            interactive,
            window,
            cx,
        );
        let bar_radius = STEPPER_BAR_H / 2.0;
        let bar = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px((STEPPER_H - STEPPER_BAR_H) / 2.0))
            .h(px(STEPPER_BAR_H))
            .rounded(px(bar_radius))
            .bg(ef.pill)
            .child(
                div()
                    .absolute()
                    .inset(px(STEPPER_RING_INSET))
                    .rounded(px(bar_radius - STEPPER_RING_INSET))
                    .border_1()
                    .border_color(ef.pill_ring),
            );
        let value = div()
            .flex_none()
            .min_w(px(STEPPER_VALUE_MIN))
            .flex()
            .justify_center()
            .whitespace_nowrap()
            .child(ef_text(EfText::Readout, self.value_text, ef.on_dark, cx));
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(STEPPER_H))
            .child(bar)
            .child(dec)
            .child(line().ml(px(STEPPER_LINE_GAP)))
            .child(value)
            .child(line().mr(px(STEPPER_LINE_GAP)))
            .child(inc)
            .when(!interactive, |row| row.opacity(DISABLED_OPACITY))
    }
}

/// Color swatch.
#[derive(IntoElement)]
pub struct EfSwatch {
    id: ElementId,
    color: Hsla,
    selected: bool,
    on_click: Option<ClickHandler>,
}

impl EfSwatch {
    /// Creates a 24 px swatch filled with `color`.
    pub fn new(id: impl Into<ElementId>, color: Hsla) -> Self {
        Self {
            id: id.into(),
            color,
            selected: false,
            on_click: None,
        }
    }

    /// Draws the selection rings when true.
    pub fn selected(mut self, b: bool) -> Self {
        self.selected = b;
        self
    }

    /// Click handler; makes the swatch hoverable, clickable and a tab stop (`Enter` / `Space` act
    /// as a click). Swatches sit 6 to 8 px apart, so a mark outside the selection halo would be
    /// painted over by the next one: the focus mark lies on the swatch's own edge
    /// ([`FocusMark::Inside`]).
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for EfSwatch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let live = self.on_click.is_some();
        let (hover, ht) = hover_amount(&self.id, live, window, cx);
        let grow = SWATCH_GROW * ht;
        let color = self.color;
        let selected = self.selected;
        let band = ef.band;
        let yellow = ef.yellow;
        let mut swatch = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .size(px(SWATCH))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if !usable(bounds) {
                            return;
                        }
                        let face = bounds.dilate(px(grow));
                        window.paint_quad(quad(face, 0., color, 1., band, BorderStyle::Solid));
                        if selected {
                            let ring = face.dilate(px(SWATCH_RING_GAP + SWATCH_RING));
                            paint_frame(window, ring, SWATCH_RING, band);
                            paint_frame(window, ring.dilate(px(SWATCH_HALO)), SWATCH_HALO, yellow);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        if let Some(f) = self.on_click {
            let click = f.clone();
            swatch = swatch
                .cursor_pointer()
                .on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx))
                .on_click(move |ev, window, cx| click(ev, window, cx));
            swatch = focusable_with(
                swatch,
                self.id,
                true,
                FocusMark::Inside,
                keyboard_click(f),
                window,
                cx,
            );
        }
        swatch
    }
}

/// Bracketed readout `[ text ]`.
#[derive(IntoElement)]
pub struct EfReadout {
    text: SharedString,
    on_plate: bool,
}

impl EfReadout {
    /// Creates a readout wrapping `text` in `ink_muted` brackets.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            on_plate: false,
        }
    }

    /// On a row band when true: value in `row_ink`, brackets in `row_ink_secondary`.
    /// Default: the value keeps the parent's text colour (`ink` on canvas), brackets `ink_muted`.
    pub fn on_plate(mut self, on_plate: bool) -> Self {
        self.on_plate = on_plate;
        self
    }
}

/// Readout value and bracket colours; a `None` value colour inherits the parent's text colour.
fn readout_colors(ef: &Ef, on_plate: bool) -> (Option<Hsla>, Hsla) {
    if on_plate {
        (Some(ef.row_ink), ef.row_ink_secondary)
    } else {
        (None, ef.ink_muted)
    }
}

impl RenderOnce for EfReadout {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (value, bracket) = readout_colors(Ef::of(cx), self.on_plate);
        div()
            .flex()
            .items_center()
            .gap(px(READOUT_BRACKET_GAP))
            .whitespace_nowrap()
            .child(ef_text(EfText::Readout, "[", bracket, cx))
            .child(
                div()
                    .ef_text(EfText::Readout, cx)
                    .when_some(value, |value_text, color| value_text.text_color(color))
                    .child(self.text),
            )
            .child(ef_text(EfText::Readout, "]", bracket, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_width_widens_for_long_or_cjk_labels() {
        assert_eq!(toggle_width("ON", "OFF"), 88.0);
        assert_eq!(toggle_width("YES", "NO"), 88.0);
        assert_eq!(toggle_width("AUTO", "OFF"), 104.0);
        assert_eq!(toggle_width("ON", "MANUAL"), 104.0);
        assert_eq!(toggle_width("开", "关"), 104.0);
        assert_eq!(toggle_width("ON", "关"), 104.0);
    }

    #[test]
    fn slider_maps_x_to_value_with_clamping() {
        let range = SliderRange::new(0.0, 100.0, None);
        assert_eq!(range.value_at(10.0, 10.0, 200.0), Some(0.0));
        assert_eq!(range.value_at(110.0, 10.0, 200.0), Some(50.0));
        assert_eq!(range.value_at(210.0, 10.0, 200.0), Some(100.0));
        assert_eq!(range.value_at(-500.0, 10.0, 200.0), Some(0.0));
        assert_eq!(range.value_at(9000.0, 10.0, 200.0), Some(100.0));
        let offset = SliderRange::new(-20.0, 20.0, None);
        assert_eq!(offset.value_at(150.0, 100.0, 100.0), Some(0.0));
    }

    #[test]
    fn slider_snaps_to_step_from_min() {
        let range = SliderRange::new(0.0, 100.0, Some(5.0));
        assert_eq!(range.value_at(10.0 + 0.43 * 200.0, 10.0, 200.0), Some(45.0));
        assert_eq!(range.value_at(10.0 + 0.41 * 200.0, 10.0, 200.0), Some(40.0));
        let shifted = SliderRange::new(3.0, 30.0, Some(10.0));
        assert_eq!(shifted.snap(9.0), Some(13.0));
        assert_eq!(shifted.snap(29.0), Some(30.0));
        assert_eq!(shifted.snap(-50.0), Some(3.0));
        let invalid_step = SliderRange::new(0.0, 10.0, Some(-1.0));
        assert_eq!(invalid_step.step, None);
        assert_eq!(invalid_step.snap(4.4), Some(4.4));
    }

    #[test]
    fn slider_rejects_degenerate_input() {
        let range = SliderRange::new(0.0, 100.0, None);
        assert_eq!(range.value_at(50.0, 0.0, 0.5), None);
        assert_eq!(range.value_at(f32::NAN, 0.0, 100.0), None);
        assert_eq!(range.value_at(50.0, 0.0, f32::INFINITY), None);
        assert_eq!(SliderRange::new(f32::NAN, 1.0, None).snap(0.5), None);
        assert_eq!(range.snap(f32::NAN), None);
    }

    #[test]
    fn slider_fraction_is_clamped_and_nan_safe() {
        let range = SliderRange::new(0.0, 200.0, None);
        assert_eq!(range.fraction(50.0), 0.25);
        assert_eq!(range.fraction(-10.0), 0.0);
        assert_eq!(range.fraction(500.0), 1.0);
        assert_eq!(range.fraction(f32::NAN), 0.0);
        assert_eq!(SliderRange::new(5.0, 5.0, None).fraction(5.0), 0.0);
    }

    #[test]
    fn keyboard_step_uses_step_or_one_percent() {
        let stepped = SliderRange::new(0.0, 100.0, Some(5.0));
        assert_eq!(stepped.nudge(40.0, 1.0), Some(45.0));
        assert_eq!(stepped.nudge(0.0, -1.0), Some(0.0));
        let free = SliderRange::new(0.0, 200.0, None);
        assert_eq!(free.nudge(100.0, 1.0), Some(102.0));
        assert_eq!(free.nudge(100.0, -1.0), Some(98.0));
        assert_eq!(SliderRange::new(5.0, 5.0, None).nudge(5.0, 1.0), None);
    }

    #[test]
    fn bubble_text_uses_step_decimals() {
        assert_eq!(value_text(42.4, None).as_ref(), "42");
        assert_eq!(value_text(42.0, Some(1.0)).as_ref(), "42");
        assert_eq!(value_text(0.5, Some(0.5)).as_ref(), "0.5");
        assert_eq!(value_text(1.25, Some(0.25)).as_ref(), "1.25");
    }

    #[test]
    fn slide_restarts_from_the_shown_position() {
        let rest = Slide::rest(0.0);
        assert_eq!(rest.retarget(0.0, false), rest);
        assert!(!rest.moving());
        let going = rest.retarget(1.0, false);
        assert_eq!((going.from, going.target, going.epoch), (0.0, 1.0, 1));
        let half = going.advance(0.5);
        assert_eq!(half.shown, 0.5);
        assert!(half.moving());
        let back = half.retarget(0.0, false);
        assert_eq!((back.from, back.target, back.epoch), (0.5, 0.0, 2));
        assert_eq!(back.advance(0.0).shown, 0.5);
        let done = back.advance(1.0);
        assert_eq!((done.from, done.shown, done.target), (0.0, 0.0, 0.0));
        assert!(!done.moving());
    }

    #[test]
    fn slide_jump_lands_at_once_and_keeps_the_epoch() {
        let moving = Slide::rest(0.25).retarget(0.75, false).advance(0.5);
        assert_eq!(moving.shown, 0.5);
        let jumped = moving.retarget(0.625, true);
        assert_eq!((jumped.from, jumped.shown, jumped.target), (0.625, 0.625, 0.625));
        assert_eq!(jumped.epoch, moving.epoch);
        assert!(!jumped.moving());
        let glide = jumped.retarget(0.125, false);
        assert_eq!((glide.from, glide.target, glide.epoch), (0.625, 0.125, moving.epoch + 1));
    }

    #[test]
    fn readout_colors_follow_the_plate_flag() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(readout_colors(ef, false), (None, ef.ink_muted));
            assert_eq!(
                readout_colors(ef, true),
                (Some(ef.row_ink), ef.row_ink_secondary)
            );
        }
        assert_eq!(
            readout_colors(Ef::dark(), true),
            readout_colors(Ef::light(), true),
            "the band readout is pinned in both palettes"
        );
    }

    #[test]
    fn slider_travel_insets_by_half_thumb() {
        assert_eq!(travel(rect_bounds(10.0, 0.0, 210.0, 30.0)), Some((15.0, 200.0)));
        assert_eq!(travel(rect_bounds(0.0, 0.0, 10.5, 30.0)), None);
        assert_eq!(travel(rect_bounds(f32::NAN, 0.0, 100.0, 30.0)), None);
    }

    #[test]
    fn toggle_knob_measures_by_width() {
        for (width, knob, off_x) in [(88.0, 48.0, 40.0), (104.0, 56.0, 48.0)] {
            assert_eq!(knob_width(width), knob, "knob of {width}");
            assert_eq!(knob_x(width, 1.0), 0.0, "on: knob flush left in {width}");
            assert_eq!(knob_x(width, 0.0), off_x, "off: knob flush right in {width}");
            assert_eq!(knob_x(width, 0.0) + knob_width(width), width);
        }
        assert_eq!(knob_x(88.0, 0.5), 20.0);
    }

    #[test]
    fn segmented_label_follows_the_capsule_centre() {
        assert_eq!(capsule_cell(0.0, 3), Some(0));
        assert_eq!(capsule_cell(0.49, 3), Some(0));
        assert_eq!(capsule_cell(0.5, 3), Some(1));
        assert_eq!(capsule_cell(1.6, 3), Some(2));
        assert_eq!(capsule_cell(2.0, 3), Some(2));
        assert_eq!(capsule_cell(2.6, 3), None);
        assert_eq!(capsule_cell(-0.6, 3), None);
        assert_eq!(capsule_cell(0.0, 0), None);
        assert_eq!(capsule_cell(f32::NAN, 3), None);
    }

    #[test]
    fn segmented_arrows_move_one_option_and_hold_at_the_ends() {
        assert_eq!(segment_key(1, 3, "left"), Some(0));
        assert_eq!(segment_key(1, 3, "up"), Some(0));
        assert_eq!(segment_key(1, 3, "right"), Some(2));
        assert_eq!(segment_key(1, 3, "down"), Some(2));
        assert_eq!(segment_key(0, 3, "left"), Some(0));
        assert_eq!(segment_key(0, 3, "up"), Some(0));
        assert_eq!(segment_key(2, 3, "right"), Some(2));
        assert_eq!(segment_key(2, 3, "down"), Some(2));
        assert_eq!(segment_key(0, 1, "right"), Some(0));
        assert_eq!(segment_key(1, 3, "enter"), None);
        assert_eq!(segment_key(1, 3, "tab"), None);
        assert_eq!(segment_key(1, 3, "pageup"), None);
    }

    #[test]
    fn segmented_arrows_without_a_selection_pick_an_end() {
        assert_eq!(segment_key(3, 3, "right"), Some(0));
        assert_eq!(segment_key(3, 3, "down"), Some(0));
        assert_eq!(segment_key(3, 3, "left"), Some(2));
        assert_eq!(segment_key(3, 3, "up"), Some(2));
        assert_eq!(segment_key(usize::MAX, 3, "down"), Some(0));
        assert_eq!(segment_key(usize::MAX, 3, "left"), Some(2));
        assert_eq!(segment_key(7, 1, "left"), Some(0));
        assert_eq!(segment_key(3, 3, "enter"), None);
        assert_eq!(segment_key(3, 3, "home"), None);
        // Without options there is nothing to select.
        assert_eq!(segment_key(0, 0, "right"), None);
        assert_eq!(segment_key(0, 0, "left"), None);
        assert_eq!(segment_key(usize::MAX, 0, "down"), None);
    }

    #[test]
    fn segmented_activation_repicks_the_selected_option() {
        assert_eq!(segment_activate(0, 3), Some(0));
        assert_eq!(segment_activate(2, 3), Some(2));
        // No option selected: there is no active cell, so nothing is re-picked.
        assert_eq!(segment_activate(3, 3), None);
        assert_eq!(segment_activate(usize::MAX, 3), None);
        assert_eq!(segment_activate(0, 0), None);
    }

    #[test]
    fn page_step_is_a_tenth_snapped_to_whole_steps() {
        let stepped = SliderRange::new(0.0, 100.0, Some(5.0));
        assert_eq!(stepped.page(40.0, 1.0), Some(50.0));
        assert_eq!(stepped.page(40.0, -1.0), Some(30.0));
        assert_eq!(stepped.page(95.0, 1.0), Some(100.0));
        assert_eq!(stepped.page(5.0, -1.0), Some(0.0));
        let thirds = SliderRange::new(0.0, 100.0, Some(3.0));
        assert_eq!(thirds.page(30.0, 1.0), Some(39.0));
        assert_eq!(thirds.page(30.0, -1.0), Some(21.0));
        let coarse = SliderRange::new(0.0, 10.0, Some(4.0));
        assert_eq!(coarse.page(4.0, 1.0), Some(8.0), "at least one step");
        assert_eq!(coarse.page(4.0, -1.0), Some(0.0));
        let free = SliderRange::new(0.0, 200.0, None);
        assert_eq!(free.page(100.0, 1.0), Some(120.0));
        assert_eq!(free.page(100.0, -1.0), Some(80.0));
        assert_eq!(free.page(190.0, 1.0), Some(200.0));
        assert_eq!(SliderRange::new(5.0, 5.0, None).page(5.0, 1.0), None);
        assert_eq!(SliderRange::new(f32::NAN, 5.0, None).page(5.0, 1.0), None);
    }

    #[test]
    fn slider_keys_map_to_values() {
        let range = SliderRange::new(0.0, 100.0, Some(5.0));
        assert_eq!(range.key_value(40.0, "left"), Some(35.0));
        assert_eq!(range.key_value(40.0, "down"), Some(35.0));
        assert_eq!(range.key_value(40.0, "right"), Some(45.0));
        assert_eq!(range.key_value(40.0, "up"), Some(45.0));
        assert_eq!(range.key_value(40.0, "pagedown"), Some(30.0));
        assert_eq!(range.key_value(40.0, "pageup"), Some(50.0));
        assert_eq!(range.key_value(40.0, "home"), Some(0.0));
        assert_eq!(range.key_value(40.0, "end"), Some(100.0));
        assert_eq!(range.key_value(40.0, "enter"), None);
        assert_eq!(range.key_value(40.0, "space"), None);
        assert_eq!(range.key_value(40.0, "tab"), None);
        // The ends are the drag ends: `End` lands on the last step a drag to the right reaches.
        let off_grid = SliderRange::new(0.0, 10.0, Some(3.0));
        assert_eq!(off_grid.key_value(4.0, "end"), Some(9.0));
        assert_eq!(off_grid.key_value(4.0, "end"), off_grid.value_at(110.0, 10.0, 100.0));
        assert_eq!(off_grid.key_value(4.0, "home"), Some(0.0));
        let degenerate = SliderRange::new(5.0, 5.0, None);
        assert_eq!(degenerate.key_value(5.0, "right"), None);
        assert_eq!(degenerate.key_value(5.0, "pageup"), None);
        assert_eq!(degenerate.key_value(5.0, "home"), Some(5.0));
    }
}
