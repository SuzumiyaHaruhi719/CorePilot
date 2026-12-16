//! Endfield motion vocabulary (`design-system/MASTER.md` section 6, contract in `design-system/API.md`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::Spring;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ContentMask, Element, ElementId, Entity,
    GlobalElementId, Hsla, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
    MouseMoveEvent, ParentElement as _, Pixels, RenderOnce, Rgba, SharedString, Styled, Window,
    canvas, div, point, px, size,
};

use crate::motion::{CubicBezier, FxTier, ef_spring, ef_transition, telemetry_spring};

/// Motion durations in milliseconds (MASTER.md 6.1).
pub mod dur {
    /// Hub deploy (`watch_in01`).
    pub const SUMMON: u64 = 750;
    /// Hub retract and window close (`watch_out`).
    pub const DISMISS: u64 = 333;
    /// Full hover choreography.
    pub const HOVER: u64 = 267;
    /// Hover fill, line color and icon scale.
    pub const HOVER_COLOR: u64 = 167;
    /// Press feedback (two frames).
    pub const PRESS: u64 = 33;
    /// One flicker step (1/60 s).
    pub const BLINK: u64 = 17;
    /// Element entrance.
    pub const ENTER: u64 = 380;
    /// Element exit.
    pub const LEAVE: u64 = 130;
    /// First item delay of a list cascade.
    pub const STAGGER_BASE: u64 = 60;
    /// Per-item delay step of a list cascade.
    pub const STAGGER_STEP: u64 = 36;
    /// Sub-page and chamber swap, expand and collapse.
    pub const PAGE: u64 = 300;
    /// Chamber header title wipe.
    pub const TITLE_WIPE: u64 = 450;
    /// Chamber header rule wipe.
    pub const RULE_WIPE: u64 = 420;
    /// Delay before the chamber header rule wipe.
    pub const RULE_DELAY: u64 = 50;
    /// Menu and dropdown wipe.
    pub const MENU_WIPE: u64 = 180;
    /// Tab fill.
    pub const TAB_ON: u64 = 200;
    /// Toggle knob travel.
    pub const KNOB: u64 = 180;
    /// Toggle label cross-fade.
    pub const TOGGLE_LABEL: u64 = 140;
    /// Dropdown caret rotation.
    pub const CARET: u64 = 160;
    /// Slider thumb.
    pub const THUMB: u64 = 120;
    /// Slider value bubble fade.
    pub const BUBBLE: u64 = 140;
    /// Reorder and reflow slide.
    pub const LIST_SLIDE: u64 = 180;
    /// Confirm bar open.
    pub const BAND_IN: u64 = 300;
    /// Confirm bar close.
    pub const BAND_OUT: u64 = 180;
    /// Scrim fade.
    pub const DIM: u64 = 220;
    /// Toast hold time.
    pub const TOAST_HOLD: u64 = 1500;
    /// Toast exit.
    pub const TOAST_OUT: u64 = 250;
    /// Telemetry numeral glide.
    pub const VALUE: u64 = 150;
    /// Chart first-draw wipe.
    pub const CHART_WIPE: u64 = 600;
    /// Selection corner brackets travel.
    pub const SELECT: u64 = 200;
    /// Selection bar growth.
    pub const SELECT_BAR: u64 = 140;
    /// Overdrive parallax pointer follow.
    pub const PARALLAX_FOLLOW: u64 = 120;
}

/// Index after which list cascades stop adding delay.
pub const STAGGER_CAP: usize = 14;
/// Directional swap distance in px.
pub const TRAVEL: f32 = 44.0;
/// Default entrance offset in px.
pub const ENTER_RISE: f32 = 14.0;
/// Icon scale at the end of the hover choreography.
pub const HOVER_ICON_SCALE: f32 = 1.107;
/// Icon alpha during the hover double-blink.
pub const BLINK_DIM: f32 = 0.392;

/// CSS `ease` curve; E, SNAP, LIST, SHUTTER are `crate::motion::CubicBezier::{STANDARD, SNAP, LIST_SLIDE, SHUTTER}`.
pub const EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.0);

const E: CubicBezier = CubicBezier::STANDARD;

const PARALLAX_SPRING: Spring = Spring::new(Duration::from_millis(dur::PARALLAX_FOLLOW))
    .with_damping(1.0)
    .with_epsilon(0.002);

/// True when the active FxTier is not Eco and reduce-motion is off.
pub fn motion_on(cx: &App) -> bool {
    FxTier::current(cx).allows_motion()
}

/// True when the active FxTier is Overdrive (which implies motion is on).
pub fn overdrive(cx: &App) -> bool {
    FxTier::current(cx) == FxTier::Overdrive
}

/// Linear interpolation between two tokens in sRGB, alpha included, with `t` clamped to 0..=1.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    if t.is_nan() || t <= 0.0 {
        return from;
    }
    if t >= 1.0 {
        return to;
    }
    let a = Rgba::from(from);
    let b = Rgba::from(to);
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Hsla::from(Rgba {
        r: lerp(a.r, b.r),
        g: lerp(a.g, b.g),
        b: lerp(a.b, b.b),
        a: lerp(a.a, b.a),
    })
}

/// Start delay of cascade item `index`: `60 + 36 * min(index, 14)` ms.
pub const fn stagger_delay(index: usize) -> u64 {
    let capped = if index < STAGGER_CAP { index } else { STAGGER_CAP };
    dur::STAGGER_BASE + dur::STAGGER_STEP * capped as u64
}

fn named(id: ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id), SharedString::new_static(name))
}

/// Seconds elapsed (0 ..= total) of a one-shot clock keyed by `id`, restarted whenever `epoch` changes.
pub fn clock(
    id: impl Into<ElementId>,
    epoch: u64,
    total_ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let total = Duration::from_millis(total_ms);
    let state = window.use_keyed_state(named(id.into(), "ef-clock"), cx, |_, _| {
        (epoch, Option::<Instant>::None)
    });
    if !motion_on(cx) {
        return total.as_secs_f32();
    }
    let now = cx.background_executor().now();
    let (stored_epoch, started) = *state.read(cx);
    let started = match started {
        Some(started) if stored_epoch == epoch => started,
        _ => {
            state.update(cx, |value, _| *value = (epoch, Some(now)));
            now
        }
    };
    let elapsed = now.saturating_duration_since(started);
    if elapsed < total {
        window.request_animation_frame();
        elapsed.as_secs_f32()
    } else {
        total.as_secs_f32()
    }
}

/// 0..=1 progress of `seconds` inside the window [start, end], eased by `curve`.
pub fn seg(seconds: f32, start: f32, end: f32, curve: CubicBezier) -> f32 {
    if !(seconds.is_finite() && start.is_finite() && end.is_finite()) {
        return 0.0;
    }
    if end <= start {
        return if seconds >= start { 1.0 } else { 0.0 };
    }
    curve.sample(((seconds - start) / (end - start)).clamp(0.0, 1.0))
}

/// Stepped power-on opacity: 0 before `start`, then 0/1 steps every 1/60 s for `blinks` blinks, then 1.
pub fn flick(seconds: f32, start: f32, blinks: u8) -> f32 {
    if !(seconds.is_finite() && start.is_finite()) || seconds < start {
        return 0.0;
    }
    if blinks == 0 {
        return 1.0;
    }
    let k = ((seconds - start) * 60.0 + 1e-4).floor() as i64;
    let last = 2 * i64::from(blinks) - 1;
    if k >= last || k % 2 == 1 { 1.0 } else { 0.0 }
}

fn delayed_ease(delay_frac: f32) -> impl Fn(f32) -> f32 + 'static {
    move |t| {
        if t >= 1.0 {
            1.0
        } else if t <= delay_frac {
            0.0
        } else {
            let local = ((t - delay_frac) / (1.0 - delay_frac).max(1e-4)).clamp(0.0, 1.0);
            E.sample(local)
        }
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// One-shot entrance on mount: fades in while sliding from `from` px to rest over `dur::ENTER` after `delay_ms`.
pub fn enter<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    from: (f32, f32),
    delay_ms: u64,
    cx: &App,
) -> AnyElement {
    if !motion_on(cx) {
        return el.into_any_element();
    }
    let dx = finite_or_zero(from.0);
    let dy = finite_or_zero(from.1);
    let total_ms = delay_ms.saturating_add(dur::ENTER);
    let delay_frac = delay_ms as f32 / total_ms as f32;
    let animation =
        Animation::new(Duration::from_millis(total_ms)).with_easing(delayed_ease(delay_frac));
    el.with_animation(id, animation, move |mut this, e| {
        let remain = (1.0 - e).clamp(0.0, 1.0);
        if this.style().position.is_none() {
            this = this.relative();
        }
        if dx.abs() > 0.01 {
            this = this.left(px(dx * remain));
        }
        if dy.abs() > 0.01 {
            this = this.top(px(dy * remain));
        }
        this.opacity((e / 0.6).clamp(0.0, 1.0))
    })
    .into_any_element()
}

/// `enter` delayed by `base_delay_ms + stagger_delay(index)`.
pub fn enter_staggered<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    index: usize,
    from: (f32, f32),
    base_delay_ms: u64,
    cx: &App,
) -> AnyElement {
    enter(el, id, from, base_delay_ms.saturating_add(stagger_delay(index)), cx)
}

/// One-shot stepped flicker on mount: hidden until `delay_ms`, then `flick` with `blinks`.
pub fn flicker<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    blinks: u8,
    delay_ms: u64,
    cx: &App,
) -> AnyElement {
    if !motion_on(cx) {
        return el.into_any_element();
    }
    let total_ms = delay_ms.saturating_add(2 * u64::from(blinks) * dur::BLINK);
    if total_ms == 0 {
        return el.into_any_element();
    }
    let total_s = total_ms as f32 / 1000.0;
    let delay_s = delay_ms as f32 / 1000.0;
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(total_ms)),
        move |this, e| this.opacity(flick(e * total_s, delay_s, blinks)),
    )
    .into_any_element()
}

/// Edge or axis a `wipe` reveal grows from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WipeFrom {
    /// Grows rightward from the left edge.
    Left,
    /// Grows downward from the top edge.
    Top,
    /// Grows outward from the horizontal center.
    Center,
}

struct Reveal {
    child: AnyElement,
    progress: f32,
    from: WipeFrom,
}

impl Reveal {
    fn new(child: AnyElement, from: WipeFrom) -> Self {
        Self {
            child,
            progress: 0.0,
            from,
        }
    }

    fn progress(mut self, p: f32) -> Self {
        self.progress = p;
        self
    }
}

fn wipe_mask(bounds: Bounds<Pixels>, p: f32, from: WipeFrom) -> Option<Bounds<Pixels>> {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
        return None;
    }
    let (mx, my, mw, mh) = match from {
        WipeFrom::Left => (x, y, w * p, h),
        WipeFrom::Top => (x, y, w, h * p),
        WipeFrom::Center => (x + (w - w * p) * 0.5, y, w * p, h),
    };
    if mw < 1.0 || mh < 1.0 {
        return None;
    }
    Some(Bounds::new(point(px(mx), px(my)), size(px(mw), px(mh))))
}

impl Element for Reveal {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let p = if self.progress.is_finite() {
            self.progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if p >= 0.999 {
            self.child.paint(window, cx);
            return;
        }
        if let Some(mask) = wipe_mask(bounds, p, self.from) {
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                self.child.paint(window, cx)
            });
        }
    }
}

/// One-shot reveal on mount by a paint-time rectangular clip growing from `from` over `duration_ms` after `delay_ms`.
pub fn wipe(
    child: impl IntoElement,
    id: impl Into<ElementId>,
    from: WipeFrom,
    duration_ms: u64,
    delay_ms: u64,
    cx: &App,
) -> AnyElement {
    if !motion_on(cx) {
        return child.into_any_element();
    }
    let total_ms = delay_ms.saturating_add(duration_ms);
    if total_ms == 0 {
        return child.into_any_element();
    }
    let delay_frac = delay_ms as f32 / total_ms as f32;
    Reveal::new(child.into_any_element(), from)
        .progress(0.0)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(total_ms)).with_easing(delayed_ease(delay_frac)),
            |reveal, e| reveal.progress(e),
        )
        .into_any_element()
}

/// Direction new content arrives from in a `swap`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SwapDir {
    /// From the right, `(+TRAVEL, 0)`.
    Forward,
    /// From the left, `(-TRAVEL, 0)`.
    Back,
    /// From above, `(0, -TRAVEL)`.
    Up,
    /// From below, `(0, +TRAVEL)`.
    Down,
    /// Along the normalized vector, scaled to `TRAVEL`.
    Vector(f32, f32),
    /// Default rise, `(0, ENTER_RISE)`.
    None,
}

fn swap_offset(dir: SwapDir) -> (f32, f32) {
    match dir {
        SwapDir::Forward => (TRAVEL, 0.0),
        SwapDir::Back => (-TRAVEL, 0.0),
        SwapDir::Up => (0.0, -TRAVEL),
        SwapDir::Down => (0.0, TRAVEL),
        SwapDir::Vector(x, y) => {
            let length = x.hypot(y);
            if length.is_finite() && length > f32::EPSILON {
                (x / length * TRAVEL, y / length * TRAVEL)
            } else {
                (0.0, ENTER_RISE)
            }
        }
        SwapDir::None => (0.0, ENTER_RISE),
    }
}

/// One generation of a `swap`: the key it shows and its swap number (0 on first mount).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SwapGen {
    key: u64,
    n: u64,
}

impl SwapGen {
    /// Element-id namespace of the generation for its whole life: entering, at rest and leaving.
    fn id(self) -> ElementId {
        ElementId::from(("ef-swap", self.n))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct SwapState {
    current: SwapGen,
    previous: Option<SwapGen>,
    changed_at: Instant,
}

impl SwapState {
    /// First mount: generation 0 shows `key` and nothing leaves.
    fn mount(key: u64, now: Instant) -> Self {
        Self {
            current: SwapGen { key, n: 0 },
            previous: None,
            changed_at: now,
        }
    }

    /// State for a frame showing `key` at `now`: a new key opens the next generation and sends the
    /// current one leaving, which is dropped once `leave` has elapsed (at once when `leave` is zero).
    fn advance(self, key: u64, now: Instant, leave: Duration) -> Self {
        let mut next = self;
        if key != self.current.key {
            next = Self {
                current: SwapGen {
                    key,
                    n: self.current.n + 1,
                },
                previous: Some(self.current),
                changed_at: now,
            };
        }
        if now.saturating_duration_since(next.changed_at) >= leave {
            next.previous = None;
        }
        next
    }
}

/// Directional content swap keyed by `id`: the previous key leaves over `dur::LEAVE` while the new one enters.
/// Swap number n is rendered under the element id `("ef-swap", n)` for its whole life; the first mount is at rest.
/// The leaving layer is inert: it lies under a transparent blocker that swallows the pointer over
/// the full stage and wherever the leaving layer has moved past it, and the entering content lies
/// above both.
pub fn swap(
    id: impl Into<ElementId>,
    key: u64,
    dir: SwapDir,
    render: impl Fn(u64, &mut Window, &mut App) -> Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = id.into();
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(named(id.clone(), "ef-swap"), cx, move |_, _| {
        SwapState::mount(key, now)
    });
    let motion = motion_on(cx);
    let leave = if motion {
        Duration::from_millis(dur::LEAVE)
    } else {
        Duration::ZERO
    };
    let stored = *state.read(cx);
    let next = stored.advance(key, now, leave);
    if next != stored {
        state.update(cx, |value, _| *value = next);
    }

    let offset = swap_offset(dir);
    let current = next.current;
    let mut stage = div().id(id).relative().size_full();
    let entering = render(current.key, window, cx).map(|content| {
        if motion && current.n > 0 {
            enter(div().size_full().child(content), current.id(), offset, 0, cx)
        } else {
            div().id(current.id()).size_full().child(content).into_any_element()
        }
    });

    if let Some(previous) = next.previous {
        if let Some(old) = render(previous.key, window, cx) {
            window.request_animation_frame();
            let elapsed = now.saturating_duration_since(next.changed_at);
            let p = EASE.sample(elapsed.as_secs_f32() / leave.as_secs_f32());
            let (dx, dy) = (-0.6 * offset.0 * p, -0.6 * offset.1 * p);
            // Opposite insets keep the leaving layer's size: it moves instead of stretching.
            stage = stage
                .child(
                    div()
                        .id(previous.id())
                        .absolute()
                        .left(px(dx))
                        .top(px(dy))
                        .right(px(-dx))
                        .bottom(px(-dy))
                        .opacity(1.0 - p)
                        .child(old),
                )
                // A click during the change never lands on a control on its way out: the blocker
                // covers the stage and the part of the leaving layer that has moved past its edge.
                .child(
                    div()
                        .absolute()
                        .left(px(dx.min(0.0)))
                        .top(px(dy.min(0.0)))
                        .right(px((-dx).min(0.0)))
                        .bottom(px((-dy).min(0.0)))
                        .occlude(),
                );
        }
    }
    stage.children(entering).into_any_element()
}

/// Keyed hover flag stored for `id`: returns (state handle, current value).
pub fn hover_state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (Entity<bool>, bool) {
    let state = window.use_keyed_state(named(id.into(), "ef-hover"), cx, |_, _| false);
    let value = *state.read(cx);
    (state, value)
}

/// Keyed pressed flag stored for `id`: returns (state handle, current value).
pub fn press_state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (Entity<bool>, bool) {
    let state = window.use_keyed_state(named(id.into(), "ef-press"), cx, |_, _| false);
    let value = *state.read(cx);
    (state, value)
}

/// Interruptible curve-E transition of a number keyed by `id` and `channel`; snaps in Eco and
/// requests frames only while it is moving.
fn ease_to(
    id: ElementId,
    channel: &'static str,
    target: f32,
    duration_ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let tier = FxTier::current(cx);
    ef_transition(
        (id, channel),
        target,
        Duration::from_millis(duration_ms),
        E,
        tier,
        window,
        cx,
    )
}

/// 0..=1 eased amount following `on` over `duration_ms` with curve E (interruptible).
pub fn toward(
    id: impl Into<ElementId>,
    on: bool,
    duration_ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let target = if on { 1.0_f32 } else { 0.0 };
    ease_to(id.into(), "ef-toward", target, duration_ms, window, cx).clamp(0.0, 1.0)
}

/// Number gliding to `target` over `duration_ms` with curve E (interruptible); with motion off it
/// is `target`. The first value is adopted at rest; frames are requested only while it moves.
pub fn slide(
    id: impl Into<ElementId>,
    target: f32,
    duration_ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    if !target.is_finite() {
        return target;
    }
    ease_to(id.into(), "ef-slide", target, duration_ms, window, cx)
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct HoverEdge {
    started: Option<Instant>,
    was_hovered: bool,
}

fn hover_edge(state: &Entity<HoverEdge>, hovered: bool, now: Instant, cx: &mut App) -> Option<Instant> {
    let stored = *state.read(cx);
    let next = if hovered && !stored.was_hovered {
        HoverEdge {
            started: Some(now),
            was_hovered: true,
        }
    } else if !hovered && stored.was_hovered {
        HoverEdge {
            started: None,
            was_hovered: false,
        }
    } else {
        stored
    };
    if next != stored {
        state.update(cx, |value, _| *value = next);
    }
    next.started
}

/// Game hover timeline for an icon: returns (scale, alpha) with the scale rise and the double-blink.
pub fn hover_icon(
    id: impl Into<ElementId>,
    hovered: bool,
    window: &mut Window,
    cx: &mut App,
) -> (f32, f32) {
    let id = id.into();
    let state = window.use_keyed_state(named(id.clone(), "ef-hover-icon"), cx, |_, _| {
        HoverEdge::default()
    });
    if !motion_on(cx) {
        return (if hovered { HOVER_ICON_SCALE } else { 1.0 }, 1.0);
    }
    let now = cx.background_executor().now();
    let started = hover_edge(&state, hovered, now, cx);
    let amount = toward(
        named(id, "ef-hover-icon-t"),
        hovered,
        dur::HOVER_COLOR,
        window,
        cx,
    );
    let scale = 1.0 + (HOVER_ICON_SCALE - 1.0) * amount;
    let alpha = match started {
        Some(start) if hovered => {
            let e = now.saturating_duration_since(start).as_secs_f32();
            if e < 0.267 {
                window.request_animation_frame();
            }
            if (0.133..0.167).contains(&e) || (0.200..0.233).contains(&e) {
                BLINK_DIM
            } else {
                1.0
            }
        }
        _ => 1.0,
    };
    (scale, alpha)
}

/// Value glide for telemetry numerals that settles within `dur::VALUE`.
pub fn glide(id: impl Into<ElementId>, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    if !target.is_finite() {
        return target;
    }
    // A window that is not in front shows a new reading at once. Glides are the one motion that
    // starts by itself, on every telemetry tick: gliding them behind a game meant some 25 frames
    // presented into the compositor after each tick, on the GPU the game is using.
    let tier = if window.is_window_active() { FxTier::current(cx) } else { FxTier::Eco };
    ef_spring((id.into(), "ef-glide"), target, telemetry_spring(), tier, window, cx)
}

/// Animated height for expand/collapse: `full` when open, 0 when closed, over `dur::PAGE` with curve E.
pub fn expand(id: impl Into<ElementId>, open: bool, full: f32, window: &mut Window, cx: &mut App) -> f32 {
    full.max(0.0) * toward(named(id.into(), "ef-expand"), open, dur::PAGE, window, cx)
}

/// Keyed state of `presence` and `leaving`: the side `show` is on and the amount when it last
/// changed.
#[derive(Clone, Copy, PartialEq, Debug)]
struct PresenceState {
    show: bool,
    from: f32,
    changed_at: Instant,
}

impl PresenceState {
    /// First mount: at rest on the side of `show` (1 shown, 0 gone), no entrance.
    fn mount(show: bool, now: Instant) -> Self {
        Self {
            show,
            from: if show { 1.0 } else { 0.0 },
            changed_at: now,
        }
    }

    /// Eased amount at `now` and whether it still moves: curve E from the amount at the last
    /// change toward 1 over `enter` while shown, toward 0 over `leave` while not.
    fn sample(self, now: Instant, enter: Duration, leave: Duration) -> (f32, bool) {
        let (target, total) = if self.show { (1.0, enter) } else { (0.0, leave) };
        let elapsed = now.saturating_duration_since(self.changed_at);
        if self.from == target || elapsed >= total {
            return (target, false);
        }
        let p = E.sample(elapsed.as_secs_f32() / total.as_secs_f32());
        (self.from + (target - self.from) * p, true)
    }

    /// State for a frame with `show` at `now`: a change of side starts a new run from the amount
    /// reached so far.
    fn advance(self, show: bool, now: Instant, enter: Duration, leave: Duration) -> Self {
        if show == self.show {
            return self;
        }
        Self {
            show,
            from: self.sample(now, enter, leave).0,
            changed_at: now,
        }
    }

    /// State of `leaving` for a frame with `show` at `now`: as `advance`, except that showing
    /// what is gone (its leave has ended) is 1 at once, at rest: only the way out moves.
    fn advance_leaving(self, show: bool, now: Instant, enter: Duration, leave: Duration) -> Self {
        let gone = !self.show && !self.sample(now, enter, leave).1;
        if show && gone {
            return Self::mount(true, now);
        }
        self.advance(show, now, enter, leave)
    }
}

/// Amount (curve E) of something that enters and leaves, keyed by `id`: `Some(t)` while it is
/// shown or still leaving, `None` once it is gone. `t` rises 0 → 1 over `dur::ENTER` when `show`
/// turns true (a first mount with `show` is 1 at once) and falls 1 → 0 over `leave_ms` when it
/// turns false; a change mid-way starts from the amount reached. With motion off it is
/// `Some(1.0)` or `None`. Frames are requested only while it moves.
pub fn presence(
    id: impl Into<ElementId>,
    show: bool,
    leave_ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> Option<f32> {
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(named(id.into(), "ef-presence"), cx, move |_, _| {
        PresenceState::mount(show, now)
    });
    let (enter, leave) = if motion_on(cx) {
        (Duration::from_millis(dur::ENTER), Duration::from_millis(leave_ms))
    } else {
        (Duration::ZERO, Duration::ZERO)
    };
    let stored = *state.read(cx);
    let next = stored.advance(show, now, enter, leave);
    if next != stored {
        state.update(cx, |value, _| *value = next);
    }
    let (t, moving) = next.sample(now, enter, leave);
    if moving {
        window.request_animation_frame();
    }
    (show || moving).then_some(t)
}

/// Amount (curve E) of something with an entrance of its own that only moves on the way out,
/// keyed by `id`: `Some(t)` while it is shown or still leaving, `None` once it is gone. Shown
/// when it was gone (never mounted, or its leave had ended), it is 1 at once and requests no
/// frame; `t` falls 1 → 0 over `leave_ms` when `show` turns false, and when `show` turns true
/// again while it still leaves, `t` turns back from the amount reached to 1 over `dur::ENTER`.
/// With motion off it is `Some(1.0)` or `None`. Frames are requested only while it moves. Its
/// state is kept apart from `presence`'s, so one `id` can be used with either function.
pub fn leaving(
    id: impl Into<ElementId>,
    show: bool,
    leave_ms: u64,
    window: &mut Window,
    cx: &mut App,
) -> Option<f32> {
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(named(id.into(), "ef-leaving"), cx, move |_, _| {
        PresenceState::mount(show, now)
    });
    let (enter, leave) = if motion_on(cx) {
        (Duration::from_millis(dur::ENTER), Duration::from_millis(leave_ms))
    } else {
        (Duration::ZERO, Duration::ZERO)
    };
    let stored = *state.read(cx);
    let next = stored.advance_leaving(show, now, enter, leave);
    if next != stored {
        state.update(cx, |value, _| *value = next);
    }
    let (t, moving) = next.sample(now, enter, leave);
    if moving {
        window.request_animation_frame();
    }
    (show || moving).then_some(t)
}

/// View-side holder for the data of something that is closing: it keeps the last value while
/// the thing leaves, so the view can still draw it until `presence` returns `None`.
#[derive(Clone, Debug)]
pub struct Lingering<T> {
    value: Option<T>,
    shown: bool,
}

impl<T> Default for Lingering<T> {
    fn default() -> Self {
        Self {
            value: None,
            shown: false,
        }
    }
}

impl<T> Lingering<T> {
    /// Holds nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// `Some` replaces the value and shows it; `None` keeps the last value and marks it leaving.
    pub fn set(&mut self, value: Option<T>) {
        match value {
            Some(value) => {
                self.value = Some(value);
                self.shown = true;
            }
            None => self.shown = false,
        }
    }

    /// True while the value is live (the `show` to pass to `presence`).
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The live value or the one that is leaving.
    pub fn get(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// Forgets the value; call once `presence` returned `None`.
    pub fn clear(&mut self) {
        self.value = None;
        self.shown = false;
    }
}

/// Height of a `collapse` box at amount `t` for a child measured `measured` px high: `None` (no
/// height set, no clip) at `t = 1` or before the first measurement, else `t ×` the measurement.
fn collapse_height(t: f32, measured: Option<f32>) -> Option<f32> {
    match measured {
        Some(full) if t < 1.0 => Some(full.max(0.0) * t),
        _ => None,
    }
}

/// Wraps `child` in a box keyed by `id` whose height is `t ×` the child's own height, clipped,
/// for rows and banners whose height depends on their content. The child's height is measured
/// in prepaint and kept in keyed state; the first frame shows the full height. With `t = 1` the
/// box adds nothing but the measurement.
pub fn collapse(
    id: impl Into<ElementId>,
    t: f32,
    child: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = finite_or_zero(t).clamp(0.0, 1.0);
    let measured = window
        .use_keyed_state(named(id.into(), "ef-collapse"), cx, |_, _| {
            Rc::new(Cell::new(Option::<f32>::None))
        })
        .read(cx)
        .clone();
    let mut frame = div();
    if let Some(height) = collapse_height(t, measured.get()) {
        frame = frame.h(px(height)).overflow_hidden();
    }
    frame
        .on_children_prepainted(move |bounds, window, _| {
            let Some(height) = bounds.first().map(|b| f32::from(b.size.height)) else {
                return;
            };
            if !height.is_finite() || measured.get() == Some(height) {
                return;
            }
            measured.set(Some(height));
            // Below 1 the box's height follows the measurement: one more frame applies it.
            if t < 1.0 {
                window.request_animation_frame();
            }
        })
        .child(child)
        .into_any_element()
}

/// Full-size transparent layer that feeds pointer moves to `parallax` (Overdrive only).
#[derive(IntoElement)]
pub struct ParallaxTracker {
    id: ElementId,
}

impl ParallaxTracker {
    /// Creates the tracker that writes the parallax target keyed by `id`.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into() }
    }
}

impl RenderOnce for ParallaxTracker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !overdrive(cx) {
            return div();
        }
        let target = window.use_keyed_state(named(self.id, "ef-parallax"), cx, |_, _| (0.0_f32, 0.0_f32));
        div().absolute().inset_0().child(canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let viewport = window.viewport_size();
                    let w = f32::from(viewport.width);
                    let h = f32::from(viewport.height);
                    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
                        return;
                    }
                    let x = (f32::from(event.position.x) / w * 2.0 - 1.0).clamp(-1.0, 1.0);
                    let y = (f32::from(event.position.y) / h * 2.0 - 1.0).clamp(-1.0, 1.0);
                    if !(x.is_finite() && y.is_finite()) {
                        return;
                    }
                    let (tx, ty) = *target.read(cx);
                    if (x - tx).abs() > 0.002 || (y - ty).abs() > 0.002 {
                        target.update(cx, |value, cx| {
                            *value = (x, y);
                            cx.notify();
                        });
                    }
                });
            },
        ))
    }
}

/// Overdrive-only smoothed pointer position (x, y) in -1..=1 around the window center; (0, 0) otherwise.
pub fn parallax(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> (f32, f32) {
    if !overdrive(cx) {
        return (0.0, 0.0);
    }
    let id = id.into();
    let state = window.use_keyed_state(named(id.clone(), "ef-parallax"), cx, |_, _| (0.0_f32, 0.0_f32));
    let (tx, ty) = *state.read(cx);
    let tier = FxTier::current(cx);
    let x = ef_spring((id.clone(), "ef-parallax-x"), tx, PARALLAX_SPRING, tier, window, cx);
    let y = ef_spring((id, "ef-parallax-y"), ty, PARALLAX_SPRING, tier, window, cx);
    (x, y)
}

#[cfg(test)]
mod tests {
    use gpui_kit::rgb;

    use super::*;

    #[test]
    fn stagger_delay_caps_at_index_fourteen() {
        assert_eq!(stagger_delay(0), 60);
        assert_eq!(stagger_delay(3), 168);
        assert_eq!(stagger_delay(14), 564);
        assert_eq!(stagger_delay(99), 564);
        assert_eq!(stagger_delay(14), stagger_delay(99));
    }

    #[test]
    fn flick_two_blinks_steps_then_holds() {
        let start = 0.5_f32;
        assert_eq!(flick(start, start, 2), 0.0);
        assert_eq!(flick(start + 1.0 / 60.0, start, 2), 1.0);
        assert_eq!(flick(start + 2.0 / 60.0, start, 2), 0.0);
        assert_eq!(flick(start + 3.0 / 60.0, start, 2), 1.0);
        assert_eq!(flick(start + 1.0, start, 2), 1.0);
        assert_eq!(flick(start - 0.01, start, 2), 0.0);
    }

    #[test]
    fn flick_three_blinks_alternates() {
        let start = 0.5_f32;
        let expected = [0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
        for (k, value) in expected.iter().enumerate() {
            assert_eq!(flick(start + k as f32 / 60.0, start, 3), *value, "step {k}");
        }
    }

    #[test]
    fn seg_clamps_and_steps() {
        assert_eq!(seg(-1.0, 0.0, 1.0, E), 0.0);
        assert_eq!(seg(0.0, 0.0, 1.0, E), 0.0);
        assert_eq!(seg(1.0, 0.0, 1.0, E), 1.0);
        assert_eq!(seg(5.0, 0.0, 1.0, E), 1.0);
        assert_eq!(seg(0.4, 0.5, 0.5, E), 0.0);
        assert_eq!(seg(0.5, 0.5, 0.5, E), 1.0);
        assert_eq!(seg(0.7, 0.5, 0.2, E), 1.0);
        assert_eq!(seg(f32::NAN, 0.0, 1.0, E), 0.0);
    }

    #[test]
    fn delayed_ease_holds_then_ends_at_one() {
        let ease = delayed_ease(0.5);
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(0.5), 0.0);
        assert_eq!(ease(1.0), 1.0);
        let delay_only = delayed_ease(1.0);
        assert_eq!(delay_only(0.99), 0.0);
        assert_eq!(delay_only(1.0), 1.0);
    }

    #[test]
    fn swap_generations_count_key_changes() {
        let t0 = Instant::now();
        let leave = Duration::from_millis(dur::LEAVE);
        let mounted = SwapState::mount(7, t0);
        assert_eq!(mounted.current, SwapGen { key: 7, n: 0 });
        assert_eq!(mounted.previous, None);
        assert_eq!(mounted.advance(7, t0 + Duration::from_secs(5), leave), mounted);

        let t1 = t0 + Duration::from_secs(1);
        let swapped = mounted.advance(9, t1, leave);
        assert_eq!(swapped.current, SwapGen { key: 9, n: 1 });
        assert_eq!(swapped.previous, Some(SwapGen { key: 7, n: 0 }));
        assert_eq!(swapped.changed_at, t1);

        // Returning to an earlier key opens a new generation; the leaving one is the last shown.
        let back = swapped.advance(7, t1 + Duration::from_millis(40), leave);
        assert_eq!(back.current, SwapGen { key: 7, n: 2 });
        assert_eq!(back.previous, Some(SwapGen { key: 9, n: 1 }));
    }

    #[test]
    fn swap_leaving_generation_drops_after_leave() {
        let t0 = Instant::now();
        let leave = Duration::from_millis(dur::LEAVE);
        let swapped = SwapState::mount(1, t0).advance(2, t0, leave);
        assert_eq!(swapped.previous, Some(SwapGen { key: 1, n: 0 }));
        let almost = swapped.advance(2, t0 + leave - Duration::from_millis(1), leave);
        assert_eq!(almost, swapped);
        let done = swapped.advance(2, t0 + leave, leave);
        assert_eq!(done.previous, None);
        assert_eq!(done.current, swapped.current);
        assert_eq!(done.changed_at, t0);
    }

    #[test]
    fn swap_without_motion_keeps_no_leaving_generation() {
        let t0 = Instant::now();
        let swapped = SwapState::mount(1, t0).advance(2, t0, Duration::ZERO);
        assert_eq!(swapped.current, SwapGen { key: 2, n: 1 });
        assert_eq!(swapped.previous, None);
    }

    #[test]
    fn swap_generation_id_depends_only_on_its_number() {
        let generation = SwapGen { key: 42, n: 3 };
        assert_eq!(generation.id(), ElementId::from(("ef-swap", 3_u64)));
        assert_eq!(generation.id(), SwapGen { key: 5, n: 3 }.id());
        assert_ne!(generation.id(), SwapGen { key: 42, n: 4 }.id());
    }

    #[test]
    fn presence_first_mount_is_at_rest() {
        let t0 = Instant::now();
        let enter = Duration::from_millis(dur::ENTER);
        let leave = Duration::from_millis(dur::LEAVE);
        assert_eq!(PresenceState::mount(true, t0).sample(t0, enter, leave), (1.0, false));
        assert_eq!(PresenceState::mount(false, t0).sample(t0, enter, leave), (0.0, false));
    }

    #[test]
    fn presence_rises_over_enter_and_falls_over_leave() {
        let t0 = Instant::now();
        let enter = Duration::from_millis(dur::ENTER);
        let leave = Duration::from_millis(dur::BAND_OUT);
        let shown = PresenceState::mount(false, t0).advance(true, t0, enter, leave);
        assert_eq!(shown.sample(t0, enter, leave), (0.0, true));
        let (mid, moving) = shown.sample(t0 + enter / 2, enter, leave);
        assert!(moving && mid > 0.0 && mid < 1.0);
        assert_eq!(mid, E.sample(0.5));
        assert_eq!(shown.sample(t0 + enter, enter, leave), (1.0, false));

        let t1 = t0 + Duration::from_secs(1);
        let leaving = shown.advance(false, t1, enter, leave);
        assert_eq!(leaving.from, 1.0);
        assert_eq!(leaving.sample(t1, enter, leave), (1.0, true));
        let (late, moving) = leaving.sample(t1 + leave - Duration::from_millis(1), enter, leave);
        assert!(moving && late > 0.0 && late < 1.0);
        assert_eq!(leaving.sample(t1 + leave, enter, leave), (0.0, false));
        // Unchanged `show` keeps the state.
        assert_eq!(leaving.advance(false, t1 + leave, enter, leave), leaving);
    }

    #[test]
    fn presence_turning_back_starts_from_the_amount_reached() {
        let t0 = Instant::now();
        let enter = Duration::from_millis(dur::ENTER);
        let leave = Duration::from_millis(dur::LEAVE);
        let leaving = PresenceState::mount(true, t0).advance(false, t0, enter, leave);
        let t1 = t0 + leave / 2;
        let reached = leaving.sample(t1, enter, leave).0;
        let back = leaving.advance(true, t1, enter, leave);
        assert_eq!(back.from, reached);
        assert_eq!(back.changed_at, t1);
        assert_eq!(back.sample(t1, enter, leave), (reached, true));
        assert_eq!(back.sample(t1 + enter, enter, leave), (1.0, false));
    }

    #[test]
    fn presence_without_motion_snaps() {
        let t0 = Instant::now();
        let shown = PresenceState::mount(false, t0).advance(true, t0, Duration::ZERO, Duration::ZERO);
        assert_eq!(shown.sample(t0, Duration::ZERO, Duration::ZERO), (1.0, false));
        let gone = shown.advance(false, t0, Duration::ZERO, Duration::ZERO);
        assert_eq!(gone.sample(t0, Duration::ZERO, Duration::ZERO), (0.0, false));
    }

    #[test]
    fn leaving_opens_at_rest() {
        let t0 = Instant::now();
        let enter = Duration::from_millis(dur::ENTER);
        let leave = Duration::from_millis(dur::LEAVE);
        // Never mounted: shown at once.
        assert_eq!(PresenceState::mount(true, t0).sample(t0, enter, leave), (1.0, false));
        // Mounted hidden, then shown: no entrance.
        let opened = PresenceState::mount(false, t0).advance_leaving(true, t0, enter, leave);
        assert_eq!(opened.sample(t0, enter, leave), (1.0, false));
        // Shown again after its leave ended: no entrance either.
        let t1 = t0 + Duration::from_secs(1);
        let left = opened.advance_leaving(false, t1, enter, leave);
        let t2 = t1 + leave;
        assert_eq!(left.sample(t2, enter, leave), (0.0, false));
        let reopened = left.advance_leaving(true, t2, enter, leave);
        assert_eq!(reopened.sample(t2, enter, leave), (1.0, false));
        assert_eq!(reopened, PresenceState::mount(true, t2));
        // Unchanged `show` keeps the state.
        assert_eq!(reopened.advance_leaving(true, t2 + leave, enter, leave), reopened);
    }

    #[test]
    fn leaving_falls_over_leave() {
        let t0 = Instant::now();
        let enter = Duration::from_millis(dur::ENTER);
        let leave = Duration::from_millis(dur::BAND_OUT);
        let t1 = t0 + Duration::from_secs(1);
        let falling = PresenceState::mount(true, t0).advance_leaving(false, t1, enter, leave);
        assert_eq!(falling.from, 1.0);
        assert_eq!(falling.sample(t1, enter, leave), (1.0, true));
        let (mid, moving) = falling.sample(t1 + leave / 2, enter, leave);
        assert!(moving);
        assert_eq!(mid, 1.0 - E.sample(0.5));
        let (late, moving) = falling.sample(t1 + leave - Duration::from_millis(1), enter, leave);
        assert!(moving && late > 0.0 && late < 1.0);
        assert_eq!(falling.sample(t1 + leave, enter, leave), (0.0, false));
        assert_eq!(falling.advance_leaving(false, t1 + leave, enter, leave), falling);
    }

    #[test]
    fn leaving_reopened_mid_way_turns_back() {
        let t0 = Instant::now();
        let enter = Duration::from_millis(dur::ENTER);
        let leave = Duration::from_millis(dur::LEAVE);
        let falling = PresenceState::mount(true, t0).advance_leaving(false, t0, enter, leave);
        let t1 = t0 + leave / 2;
        let reached = falling.sample(t1, enter, leave).0;
        assert!(reached > 0.0 && reached < 1.0);
        let back = falling.advance_leaving(true, t1, enter, leave);
        assert_eq!(back.from, reached);
        assert_eq!(back.changed_at, t1);
        assert_eq!(back.sample(t1, enter, leave), (reached, true));
        let (mid, moving) = back.sample(t1 + enter / 2, enter, leave);
        assert!(moving);
        assert_eq!(mid, reached + (1.0 - reached) * E.sample(0.5));
        assert_eq!(back.sample(t1 + enter, enter, leave), (1.0, false));
    }

    #[test]
    fn leaving_without_motion_snaps() {
        let t0 = Instant::now();
        let zero = Duration::ZERO;
        let shown = PresenceState::mount(false, t0).advance_leaving(true, t0, zero, zero);
        assert_eq!(shown.sample(t0, zero, zero), (1.0, false));
        let gone = shown.advance_leaving(false, t0, zero, zero);
        assert_eq!(gone.sample(t0, zero, zero), (0.0, false));
        let again = gone.advance_leaving(true, t0, zero, zero);
        assert_eq!(again.sample(t0, zero, zero), (1.0, false));
    }

    #[test]
    fn lingering_keeps_the_leaving_value_until_cleared() {
        let mut held = Lingering::new();
        assert!(!held.shown());
        assert_eq!(held.get(), None);
        held.set(Some(3));
        assert!(held.shown());
        assert_eq!(held.get(), Some(&3));
        held.set(Some(4));
        assert_eq!(held.get(), Some(&4));
        held.set(None);
        assert!(!held.shown());
        assert_eq!(held.get(), Some(&4));
        held.set(Some(5));
        assert!(held.shown());
        assert_eq!(held.get(), Some(&5));
        held.set(None);
        held.clear();
        assert!(!held.shown());
        assert_eq!(held.get(), None);
    }

    #[test]
    fn collapse_height_scales_the_measurement_below_one() {
        assert_eq!(collapse_height(1.0, Some(40.0)), None);
        assert_eq!(collapse_height(0.5, None), None);
        assert_eq!(collapse_height(0.5, Some(40.0)), Some(20.0));
        assert_eq!(collapse_height(0.0, Some(40.0)), Some(0.0));
        assert_eq!(collapse_height(0.25, Some(-8.0)), Some(0.0));
    }

    #[test]
    fn mix_endpoints_are_exact() {
        let a: Hsla = rgb(0x191919).into();
        let b: Hsla = rgb(0xFFF100).into();
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, -2.0), a);
        assert_eq!(mix(a, b, 3.0), b);
    }

    #[test]
    fn durations_match_contract() {
        assert_eq!(dur::SUMMON, 750);
        assert_eq!(dur::DISMISS, 333);
        assert_eq!(dur::HOVER, 267);
        assert_eq!(dur::HOVER_COLOR, 167);
        assert_eq!(dur::PRESS, 33);
        assert_eq!(dur::BLINK, 17);
        assert_eq!(dur::ENTER, 380);
        assert_eq!(dur::LEAVE, 130);
        assert_eq!(dur::STAGGER_BASE, 60);
        assert_eq!(dur::STAGGER_STEP, 36);
        assert_eq!(dur::PAGE, 300);
        assert_eq!(dur::TITLE_WIPE, 450);
        assert_eq!(dur::RULE_WIPE, 420);
        assert_eq!(dur::RULE_DELAY, 50);
        assert_eq!(dur::MENU_WIPE, 180);
        assert_eq!(dur::TAB_ON, 200);
        assert_eq!(dur::KNOB, 180);
        assert_eq!(dur::TOGGLE_LABEL, 140);
        assert_eq!(dur::CARET, 160);
        assert_eq!(dur::THUMB, 120);
        assert_eq!(dur::BUBBLE, 140);
        assert_eq!(dur::LIST_SLIDE, 180);
        assert_eq!(dur::BAND_IN, 300);
        assert_eq!(dur::BAND_OUT, 180);
        assert_eq!(dur::DIM, 220);
        assert_eq!(dur::TOAST_HOLD, 1500);
        assert_eq!(dur::TOAST_OUT, 250);
        assert_eq!(dur::VALUE, 150);
        assert_eq!(dur::CHART_WIPE, 600);
        assert_eq!(dur::SELECT, 200);
        assert_eq!(dur::SELECT_BAR, 140);
        assert_eq!(dur::PARALLAX_FOLLOW, 120);
    }
}
