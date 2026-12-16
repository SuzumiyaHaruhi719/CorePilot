use std::time::{Duration, Instant};

use gpui_kit::base::{
    Easing, Interpolate, Spring, Transition, TransitionId, spring, transition,
};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, ElementId, Entity, Global, IntoElement,
    SharedString, SpringTarget, Styled, Window, px,
};
use serde::{Deserialize, Serialize};

/// Motion & visual-effects performance tier.
///
/// - [`FxTier::Eco`]: zero animation frames — every transition & spring snaps immediately.
/// - [`FxTier::Tactical`] (default): finite mechanical transitions that settle cleanly to 0 FPS.
/// - [`FxTier::Overdrive`]: full tactical transitions + optional micro-decode flourishes, still strictly finite (0 FPS idle).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FxTier {
    Eco,
    #[default]
    Tactical,
    Overdrive,
}

impl Global for FxTier {}

impl FxTier {
    #[inline]
    pub const fn is_eco(self) -> bool {
        matches!(self, Self::Eco)
    }

    #[inline]
    pub const fn allows_motion(self) -> bool {
        !matches!(self, Self::Eco)
    }

    #[inline]
    pub fn current(cx: &App) -> Self {
        if cx.reduce_motion() {
            return Self::Eco;
        }
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

/// Exact CSS cubic Bézier timing curve solver (`x(u), y(u)` for `u ∈ [0, 1]`).
///
/// Uses safeguarded Newton-Raphson with exact bisection fallback for `< 1e-6`
/// accuracy and guaranteed monotonicity on valid curves (`0 <= x1, x2 <= 1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

impl CubicBezier {
    /// Endfield HUD standard ease (`0.20, 0.80, 0.20, 1.00`).
    pub const STANDARD: Self = Self::new(0.20, 0.80, 0.20, 1.00);
    /// Endfield luxurious decelerate (`0.16, 1.00, 0.30, 1.00`) — snappy launch, velvety settle.
    pub const DECELERATE: Self = Self::new(0.16, 1.00, 0.30, 1.00);
    /// Endfield tactile snap (`0.20, 0.90, 0.10, 1.00`).
    pub const SNAP: Self = Self::new(0.20, 0.90, 0.10, 1.00);
    /// Endfield list/rail slide (`0.20, 0.75, 0.30, 1.00`).
    pub const LIST_SLIDE: Self = Self::new(0.20, 0.75, 0.30, 1.00);
    /// Endfield pointer follow (`0.16, 0.75, 0.30, 1.00`).
    pub const POINTER_FOLLOW: Self = Self::new(0.16, 0.75, 0.30, 1.00);
    /// Endfield orbital shutter (`0.18, 0.72, 0.26, 1.00`).
    pub const SHUTTER: Self = Self::new(0.18, 0.72, 0.26, 1.00);
    /// Standard ease-in (`0.42, 0.00, 1.00, 1.00`).
    pub const EASE_IN: Self = Self::new(0.42, 0.00, 1.00, 1.00);
    /// Standard ease-out (`0.00, 0.00, 0.58, 1.00`).
    pub const EASE_OUT: Self = Self::new(0.00, 0.00, 0.58, 1.00);

    #[inline]
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    #[inline]
    pub const fn control_points(self) -> (f32, f32, f32, f32) {
        (self.x1, self.y1, self.x2, self.y2)
    }

    /// Converts this curve into a [`gpui_kit::base::Easing`].
    #[inline]
    pub fn to_easing(self) -> Easing {
        Easing::CubicBezier {
            x1: self.x1,
            y1: self.y1,
            x2: self.x2,
            y2: self.y2,
        }
    }

    #[inline]
    fn sample_axis(p1: f32, p2: f32, u: f32) -> f32 {
        // ((1 - 3*p2 + 3*p1)*u + (3*p2 - 6*p1))*u + 3*p1) * u
        let a = 1.0 - 3.0 * p2 + 3.0 * p1;
        let b = 3.0 * p2 - 6.0 * p1;
        let c = 3.0 * p1;
        ((a * u + b) * u + c) * u
    }

    #[inline]
    fn sample_axis_deriv(p1: f32, p2: f32, u: f32) -> f32 {
        let a = 1.0 - 3.0 * p2 + 3.0 * p1;
        let b = 3.0 * p2 - 6.0 * p1;
        let c = 3.0 * p1;
        (3.0 * a * u + 2.0 * b) * u + c
    }

    /// Evaluates `y(t)` at normalized time `x ∈ [0.0, 1.0]`.
    #[inline]
    pub fn sample(self, x: f32) -> f32 {
        if !x.is_finite() || x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }

        // Solve x(u) = x using bracketed Newton-Raphson with bisection fallback.
        let mut lo = 0.0_f32;
        let mut hi = 1.0_f32;
        let mut u = x;

        for _ in 0..8 {
            let err = Self::sample_axis(self.x1, self.x2, u) - x;
            if err.abs() < 1e-6 {
                return Self::sample_axis(self.y1, self.y2, u);
            }
            if err < 0.0 {
                lo = u;
            } else {
                hi = u;
            }
            let deriv = Self::sample_axis_deriv(self.x1, self.x2, u);
            if deriv.abs() > 1e-6 {
                let next = u - err / deriv;
                if next > lo && next < hi {
                    u = next;
                    continue;
                }
            }
            u = 0.5 * (lo + hi);
        }

        for _ in 0..10 {
            let err = Self::sample_axis(self.x1, self.x2, u) - x;
            if err.abs() < 1e-6 {
                break;
            }
            if err < 0.0 {
                lo = u;
            } else {
                hi = u;
            }
            u = 0.5 * (lo + hi);
        }

        Self::sample_axis(self.y1, self.y2, u)
    }
}

/// Frame-rate independent closed-form damped mechanical rebound (`decay = 11.0`, `omega = 15.0`).
///
/// Maps normalized progress `t ∈ [0.0, 1.0]` with a crisp tactical overshoot around `t ≈ 0.21`
/// and exact endpoint snapping (`t <= 0.0 => 0.0`, `t >= 1.0 => 1.0`).
#[inline]
pub fn damped_rebound(t: f32) -> f32 {
    const DECAY: f32 = 11.0;
    const OMEGA: f32 = 15.0;

    if !t.is_finite() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    1.0 - (-DECAY * t).exp() * (OMEGA * t).cos()
}

/// Deterministic stepped character decode for uppercase ASCII technical tags
/// (e.g. `SYS-01 // CORE MATRIX`) during finite `220ms` module transitions.
///
/// - Returns `target` untouched when `progress >= 1.0` or non-finite.
/// - Preserves whitespace, punctuation, and non-ASCII/CJK glyphs so text width never jitters.
pub fn decode_technical_text(target: &str, progress: f32) -> SharedString {
    if !progress.is_finite() || progress >= 1.0 {
        return SharedString::from(target.to_owned());
    }
    let p = progress.clamp(0.0, 1.0);
    const CIPHER: &[u8] = b"0123456789ABCDEF/-_#";

    let total_ascii = target
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .count();
    if total_ascii == 0 {
        return SharedString::from(target.to_owned());
    }

    let revealed = ((p * total_ascii as f32).floor() as usize).min(total_ascii);
    let step = (p * 12.0).floor() as usize;

    let mut out = String::with_capacity(target.len());
    let mut ascii_ix = 0usize;
    for ch in target.chars() {
        if ch.is_ascii_alphanumeric() {
            if ascii_ix < revealed {
                out.push(ch);
            } else {
                let hash = ascii_ix
                    .wrapping_mul(17)
                    .wrapping_add(step.wrapping_mul(7))
                    .wrapping_add(ch as usize);
                out.push(CIPHER[hash % CIPHER.len()] as char);
            }
            ascii_ix += 1;
        } else {
            out.push(ch);
        }
    }
    SharedString::from(out)
}

/// Tier-aware wrapper around [`decode_technical_text`].
///
/// Returns `target` untouched in [`FxTier::Eco`] or once `progress >= 1.0`.
#[inline]
pub fn decode_technical_text_with_tier(
    target: &str,
    progress: f32,
    tier: FxTier,
) -> SharedString {
    if tier.is_eco() || !progress.is_finite() || progress >= 1.0 {
        return SharedString::from(target.to_owned());
    }
    decode_technical_text(target, progress)
}

/// Builds a finite [`Transition`] using an Endfield [`CubicBezier`].
#[inline]
pub fn ef_transition_policy(duration: Duration, curve: CubicBezier) -> Transition {
    Transition::new(duration).easing(curve.to_easing())
}

/// Finite, interruptible value transition backed by [`gpui_kit::base::transition`].
///
/// Collapses to an instant snap (0 animation frames) when [`FxTier::Eco`] or
/// `cx.reduce_motion()` is active, and settles to 0 FPS once complete.
pub fn ef_transition<T>(
    id: impl Into<TransitionId>,
    target: T,
    duration: Duration,
    curve: CubicBezier,
    tier: FxTier,
    window: &mut Window,
    cx: &mut App,
) -> T
where
    T: Interpolate + PartialEq + 'static,
{
    let policy = if tier.is_eco() || cx.reduce_motion() {
        Transition::new(Duration::ZERO)
    } else {
        ef_transition_policy(duration, curve)
    };
    transition(id, target, policy, window, cx)
}

/// Finite, velocity-preserving spring backed by [`gpui_kit::base::spring`].
///
/// Collapses to an instant snap (0 animation frames) when [`FxTier::Eco`] or
/// `cx.reduce_motion()` is active, and settles to 0 FPS once within `epsilon`.
pub fn ef_spring<T>(
    id: impl Into<TransitionId>,
    target: T,
    policy: Spring,
    tier: FxTier,
    window: &mut Window,
    cx: &mut App,
) -> T::Output
where
    T: SpringTarget,
{
    let effective = if tier.is_eco() || cx.reduce_motion() {
        policy.with_travel(false)
    } else {
        policy
    };
    spring(id, target, effective, window, cx)
}

/// Crisp Endfield tactical control spring (`180ms`, `damping = 0.88`, `epsilon = 0.005`).
#[inline]
pub const fn snap_spring() -> Spring {
    Spring::new(Duration::from_millis(180))
        .with_damping(0.88)
        .with_epsilon(0.005)
}

/// Tactile Endfield toggle knob spring (`stiffness = 480`, `damping = 32`, `mass = 1.0`
/// -> `response = 2π / √480 ≈ 287ms`, `ζ = 32 / (2√480) ≈ 0.73`, `epsilon = 0.002`).
///
/// Delivers crisp mechanical knob travel with a tiny physical settle and strict 0 FPS idle.
#[inline]
pub const fn toggle_spring() -> Spring {
    Spring::new(Duration::from_millis(287))
        .with_damping(0.73)
        .with_epsilon(0.002)
}

/// Silky segmented-control indicator glide spring (`stiffness = 460`, `damping = 32`, `mass = 1.0`
/// -> `response = 2π / √460 ≈ 293ms`, `ζ = 32 / (2√460) ≈ 0.75`, `epsilon = 0.25px`).
///
/// Drives pixel-accurate sliding active plate `(x, w)` across uneven Chinese/English labels
/// at 120–240 Hz and settles cleanly to 0 FPS on arrival.
#[inline]
pub const fn segment_spring() -> Spring {
    Spring::new(Duration::from_millis(293))
        .with_damping(0.75)
        .with_epsilon(0.25)
}

/// Endfield orbital morph spring (`260ms`, `damping = 0.82`, `epsilon = 0.1`).
#[inline]
pub const fn orbital_spring() -> Spring {
    Spring::new(Duration::from_millis(260))
        .with_damping(0.82)
        .with_epsilon(0.1)
}

/// Crisp Endfield live-telemetry spring (`150ms`, `damping = 0.94`, `epsilon = 0.35`).
///
/// Fast-settling (< 180 ms) so primary gauges glide smoothly on dirty ticks without
/// driving continuous 120–240 Hz spin between 500–1000 ms telemetry snapshots.
#[inline]
pub const fn telemetry_spring() -> Spring {
    Spring::new(Duration::from_millis(150))
        .with_damping(0.94)
        .with_epsilon(0.35)
}

/// Maps a single master `0.0..=1.0` finite transition progress into smooth staggered
/// per-item eased progress along [`CubicBezier::DECELERATE`] (`0.16, 1.0, 0.30, 1.0`).
///
/// Zero per-item animation state or heap allocations: drive an entire grid or list
/// cascade from one finite transition and settle cleanly to 0 FPS when `elapsed_frac >= 1.0`.
///
/// - `spread` controls the fraction of the master timeline reserved for staggering item
///   start offsets (clamped to `0.0..=0.85`); each item gets the remaining `1.0 - spread`
///   window to complete its full `0.0 -> 1.0` decelerate curve.
#[inline]
pub fn ef_stagger_progress(elapsed_frac: f32, index: usize, total: usize, spread: f32) -> f32 {
    if !elapsed_frac.is_finite() || elapsed_frac <= 0.0 {
        return 0.0;
    }
    if elapsed_frac >= 1.0 {
        return 1.0;
    }

    let clamped_spread = if spread.is_finite() {
        spread.clamp(0.0, 0.85)
    } else {
        0.0
    };
    if total <= 1 || clamped_spread <= 1e-4 {
        return CubicBezier::DECELERATE.sample(elapsed_frac);
    }

    let clamped_ix = index.min(total - 1);
    let start = clamped_spread * (clamped_ix as f32 / (total - 1) as f32);
    if elapsed_frac <= start {
        return 0.0;
    }

    let travel = (1.0 - clamped_spread).max(1e-4);
    let local = ((elapsed_frac - start) / travel).clamp(0.0, 1.0);
    CubicBezier::DECELERATE.sample(local)
}

#[inline]
fn active_sweep_phase(elapsed: Duration, period_ms: u64) -> f32 {
    let period_secs = (period_ms.clamp(100, 60_000) as f32) / 1000.0;
    (elapsed.as_secs_f32() / period_secs).rem_euclid(1.0)
}

/// Strictly bounded live-operation sweep phase (`Some(0.0..1.0)`) ONLY while `active == true`
/// (e.g. active MFT laser scan or active closed-loop fan calibration).
///
/// Guarantees **0 FPS idle spin**:
/// - Returns `None` and schedules **zero** animation frames the exact frame `active == false`
///   (or when `fx_tier.is_eco()` / `cx.reduce_motion()` is enabled).
/// - Resets its internal start anchor when deactivated so the next run begins cleanly at `0.0`.
pub fn ef_active_sweep(
    active: bool,
    id: impl Into<ElementId>,
    period_ms: u64,
    fx_tier: FxTier,
    window: &mut Window,
    cx: &mut App,
) -> Option<f32> {
    let state_id = ElementId::NamedChild(id.into().into(), "ef-active-sweep".into());
    let anchor = window.use_keyed_state(state_id, cx, |_, _| Option::<Instant>::None);

    if !active || fx_tier.is_eco() || cx.reduce_motion() {
        if anchor.read(cx).is_some() {
            anchor.update(cx, |started, _| *started = None);
        }
        return None;
    }

    let now = cx.background_executor().now();
    let started_at = match *anchor.read(cx) {
        Some(ts) => ts,
        None => {
            anchor.update(cx, |started, _| *started = Some(now));
            now
        }
    };

    window.request_animation_frame();
    Some(active_sweep_phase(now.saturating_duration_since(started_at), period_ms))
}

#[derive(Clone, Copy, Debug, Default)]
struct ClickPulseTracker {
    last_seq: u64,
    started_at: Option<Instant>,
}

#[inline]
fn click_pulse_sample(elapsed: Duration, duration_ms: u64) -> Option<f32> {
    if duration_ms == 0 {
        return None;
    }
    let dur_secs = (duration_ms.clamp(16, 4000) as f32) / 1000.0;
    let elapsed_secs = elapsed.as_secs_f32();
    if !elapsed_secs.is_finite() || elapsed_secs >= dur_secs {
        return None;
    }
    let raw = (elapsed_secs / dur_secs).clamp(0.0, 1.0);
    Some(CubicBezier::DECELERATE.sample(raw).clamp(0.001, 0.999))
}

/// Computes a tactile vertical recoil bounce (`+max_px -> 0px`) from a finite
/// [`ef_click_pulse`] progress value (`0.0` at rest -> `0.0px`).
#[inline]
pub fn ef_click_recoil_px(pulse_p: f32, max_px: f32) -> f32 {
    if !pulse_p.is_finite() || !max_px.is_finite() || pulse_p <= 0.0 || pulse_p >= 1.0 {
        return 0.0;
    }
    let decay = (1.0 - pulse_p).powi(2);
    let rebound = 1.0 - 0.18 * (pulse_p * std::f32::consts::TAU).sin();
    (max_px * decay * rebound).clamp(-max_px * 0.25, max_px)
}

/// Strictly finite one-shot kinetic click pulse (`0.0` at rest, animating `0.0 -> 1.0`
/// along [`CubicBezier::DECELERATE`] over `duration_ms` whenever `trigger_seq` changes).
///
/// Guarantees **0 FPS idle spin**:
/// - Returns `0.0` with zero frame requests when `trigger_seq == 0`, once `duration_ms`
///   has elapsed, or when [`FxTier::Eco`] / `cx.reduce_motion()` is active.
/// - Re-triggers cleanly mid-flight whenever `trigger_seq` increments again.
pub fn ef_click_pulse(
    id: impl Into<ElementId>,
    trigger_seq: u64,
    duration_ms: u64,
    fx_tier: FxTier,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let state_id = ElementId::NamedChild(id.into().into(), "ef-click-pulse".into());
    let tracker = window.use_keyed_state(state_id, cx, |_, _| ClickPulseTracker::default());

    if trigger_seq == 0 || duration_ms == 0 || fx_tier.is_eco() || cx.reduce_motion() {
        let cur = *tracker.read(cx);
        if cur.last_seq != trigger_seq || cur.started_at.is_some() {
            tracker.update(cx, |st, _| {
                st.last_seq = trigger_seq;
                st.started_at = None;
            });
        }
        return 0.0;
    }

    let now = cx.background_executor().now();
    let cur = *tracker.read(cx);

    let started_at = if cur.last_seq != trigger_seq {
        tracker.update(cx, |st, _| {
            st.last_seq = trigger_seq;
            st.started_at = Some(now);
        });
        now
    } else {
        match cur.started_at {
            Some(ts) => ts,
            None => return 0.0,
        }
    };

    let elapsed = now.saturating_duration_since(started_at);
    if let Some(p) = click_pulse_sample(elapsed, duration_ms) {
        window.request_animation_frame();
        p
    } else {
        tracker.update(cx, |st, _| st.started_at = None);
        0.0
    }
}

/// Self-contained keyed click-pulse state for stateless `RenderOnce` controls.
///
/// Allocate via [`ef_click_pulse_state`], call [`ClickPulseState::trigger`] inside
/// `.on_click` / `.on_mouse_down`, and read the finite `0.0 -> 1.0 -> 0.0` shockwave
/// progress with [`ClickPulseState::sample`] — zero boilerplate at call sites and
/// strictly 0 FPS when settled.
#[derive(Clone)]
pub struct ClickPulseState {
    seq: Entity<u64>,
}

impl ClickPulseState {
    /// Current trigger counter (`0` prior to the first click).
    #[inline]
    pub fn seq(&self, cx: &App) -> u64 {
        *self.seq.read(cx)
    }

    /// Triggers a fresh kinetic click shockwave and refreshes the window immediately.
    #[inline]
    pub fn trigger(&self, window: &mut Window, cx: &mut App) {
        self.seq.update(cx, |seq, cx| {
            *seq = seq.wrapping_add(1).max(1);
            cx.notify();
        });
        window.refresh();
    }

    /// Samples the finite click pulse (`0.0` at rest, `(0.0, 1.0)` while active).
    #[inline]
    pub fn sample(
        &self,
        id: impl Into<ElementId>,
        duration_ms: u64,
        fx_tier: FxTier,
        window: &mut Window,
        cx: &mut App,
    ) -> f32 {
        ef_click_pulse(id, self.seq(cx), duration_ms, fx_tier, window, cx)
    }
}

/// Allocates or retrieves a keyed [`ClickPulseState`] for a stateless `RenderOnce` element.
pub fn ef_click_pulse_state(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> ClickPulseState {
    let state_id = ElementId::NamedChild(id.into().into(), "ef-click-pulse-seq".into());
    let seq = window.use_keyed_state(state_id, cx, |_, _| 0_u64);
    ClickPulseState { seq }
}

/// Wraps `el` in a finite Endfield entrance slide + fade (`CubicBezier::DECELERATE`):
/// slides from `(dx_px, dy_px)` (typically `14px -> 0px`) to rest while smoothly fading
/// `0.0 -> 1.0` alpha (recommended `210ms`), then settles strictly to 0 FPS.
///
/// When `tier.is_eco()` (or `duration_ms == 0`), returns `el.into_any_element()` immediately
/// with 0 animation frames.
pub fn ef_enter_slide<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    dx_px: f32,
    dy_px: f32,
    duration_ms: u64,
    tier: FxTier,
) -> AnyElement {
    if tier.is_eco() || duration_ms == 0 {
        return el.into_any_element();
    }

    let dx = if dx_px.is_finite() { dx_px } else { 0.0 };
    let dy = if dy_px.is_finite() { dy_px } else { 0.0 };
    let dur = Duration::from_millis(duration_ms.clamp(16, 2000));
    let anim = Animation::new(dur).with_easing(|t| CubicBezier::DECELERATE.sample(t));

    el.with_animation(id, anim, move |mut this, e| {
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
        this.opacity((e / 0.55).clamp(0.0, 1.0))
    })
    .into_any_element()
}

/// Endfield `stIn` staggered cascade entrance (`32ms * index.min(8)` delay folded into
/// a single finite [`Animation`] curve along [`CubicBezier::DECELERATE`]).
///
/// When `tier.is_eco()`, returns `el.into_any_element()` immediately with 0 animation frames.
pub fn ef_stagger_enter<E: IntoElement + Styled + 'static>(
    el: E,
    id: impl Into<ElementId>,
    index: usize,
    dx_px: f32,
    dy_px: f32,
    tier: FxTier,
) -> AnyElement {
    if tier.is_eco() {
        return el.into_any_element();
    }

    let dx = if dx_px.is_finite() { dx_px } else { 0.0 };
    let dy = if dy_px.is_finite() { dy_px } else { 0.0 };
    let (total_ms, delay_frac) = stagger_timing(index);
    let anim = Animation::new(Duration::from_millis(total_ms)).with_easing(move |t| {
        if t <= delay_frac {
            0.0
        } else {
            let local = ((t - delay_frac) / (1.0 - delay_frac).max(1e-4)).clamp(0.0, 1.0);
            CubicBezier::DECELERATE.sample(local)
        }
    });

    el.with_animation(id, anim, move |mut this, e| {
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
        this.opacity((e / 0.55).clamp(0.0, 1.0))
    })
    .into_any_element()
}

#[inline]
fn stagger_timing(index: usize) -> (u64, f32) {
    const STEP_MS: u64 = 32;
    const TRAVEL_MS: u64 = 210;
    let delay_ms = (index.min(8) as u64) * STEP_MS;
    let total_ms = delay_ms + TRAVEL_MS;
    (total_ms, delay_ms as f32 / total_ms as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_bezier_curves_are_bounded_and_monotonic() {
        let curves = [
            CubicBezier::STANDARD,
            CubicBezier::DECELERATE,
            CubicBezier::SNAP,
            CubicBezier::LIST_SLIDE,
            CubicBezier::POINTER_FOLLOW,
            CubicBezier::SHUTTER,
            CubicBezier::EASE_IN,
            CubicBezier::EASE_OUT,
        ];

        for curve in curves {
            assert_eq!(curve.sample(-0.5), 0.0);
            assert_eq!(curve.sample(0.0), 0.0);
            assert_eq!(curve.sample(1.0), 1.0);
            assert_eq!(curve.sample(1.5), 1.0);
            assert_eq!(curve.sample(f32::NAN), 0.0);

            let mut prev = 0.0_f32;
            for step in 1..=100 {
                let x = step as f32 / 100.0;
                let y = curve.sample(x);
                assert!(y.is_finite());
                assert!(
                    (0.0..=1.0).contains(&y),
                    "curve {:?} out of bounds at x={}: y={}",
                    curve,
                    x,
                    y
                );
                assert!(
                    y + 1e-5 >= prev,
                    "curve {:?} not monotonic at x={}: {} < {}",
                    curve,
                    x,
                    y,
                    prev
                );
                prev = y;
            }
        }
    }

    #[test]
    fn damped_rebound_handles_endpoints_and_overshoot() {
        assert_eq!(damped_rebound(-1.0), 0.0);
        assert_eq!(damped_rebound(0.0), 0.0);
        assert_eq!(damped_rebound(1.0), 1.0);
        assert_eq!(damped_rebound(2.0), 1.0);
        assert_eq!(damped_rebound(f32::NAN), 0.0);

        let peak = damped_rebound(std::f32::consts::PI / 15.0);
        assert!(peak > 1.0 && peak < 1.15, "expected crisp rebound peak, got {peak}");
    }

    #[test]
    fn decode_technical_text_is_deterministic_and_preserves_structure() {
        let label = "SYS-01 // 核心矩阵 CORE";
        assert_eq!(decode_technical_text(label, 1.0).as_ref(), label);
        assert_eq!(decode_technical_text(label, 1.5).as_ref(), label);
        assert_eq!(decode_technical_text(label, f32::NAN).as_ref(), label);
        assert_eq!(
            decode_technical_text_with_tier(label, 0.25, FxTier::Eco).as_ref(),
            label
        );

        let mid_a = decode_technical_text(label, 0.45);
        let mid_b = decode_technical_text(label, 0.45);
        assert_eq!(mid_a, mid_b);
        assert!(mid_a.contains(" // 核心矩阵 "));
        assert_eq!(mid_a.chars().count(), label.chars().count());
    }

    #[test]
    fn telemetry_spring_and_stagger_timing_match_endfield_spec() {
        let sp = telemetry_spring();
        assert_eq!(
            format!("{sp:?}"),
            format!(
                "{:?}",
                Spring::new(Duration::from_millis(150))
                    .with_damping(0.94)
                    .with_epsilon(0.35)
            )
        );

        let (t0, f0) = stagger_timing(0);
        assert_eq!(t0, 210);
        assert_eq!(f0, 0.0);

        let (t3, f3) = stagger_timing(3);
        assert_eq!(t3, 210 + 96);
        assert!(f3 > 0.0 && f3 < 0.5);

        // Capped at index 8 (8 * 32 = 256ms delay)
        assert_eq!(stagger_timing(8), stagger_timing(25));
    }

    #[test]
    fn stagger_progress_cascades_smoothly_and_bounds_cleanly() {
        assert_eq!(ef_stagger_progress(-0.2, 0, 4, 0.4), 0.0);
        assert_eq!(ef_stagger_progress(0.0, 2, 4, 0.4), 0.0);
        assert_eq!(ef_stagger_progress(1.0, 3, 4, 0.4), 1.0);
        assert_eq!(ef_stagger_progress(1.4, 3, 4, 0.4), 1.0);
        assert_eq!(ef_stagger_progress(f32::NAN, 1, 4, 0.4), 0.0);

        // Earlier items strictly lead later items mid-flight
        let p0 = ef_stagger_progress(0.35, 0, 5, 0.45);
        let p2 = ef_stagger_progress(0.35, 2, 5, 0.45);
        let p4 = ef_stagger_progress(0.35, 4, 5, 0.45);
        assert!(p0 > p2 && p2 > p4);
        assert_eq!(p4, 0.0, "last item has not started yet at t=0.35 with spread=0.45");

        // Single-item degenerate case matches CubicBezier::DECELERATE directly
        let single = ef_stagger_progress(0.5, 0, 1, 0.4);
        assert!((single - CubicBezier::DECELERATE.sample(0.5)).abs() < 1e-6);
    }

    #[test]
    fn active_sweep_phase_wraps_cleanly_in_unit_interval() {
        assert_eq!(active_sweep_phase(Duration::ZERO, 1000), 0.0);
        assert!((active_sweep_phase(Duration::from_millis(250), 1000) - 0.25).abs() < 1e-5);
        assert!((active_sweep_phase(Duration::from_millis(1250), 1000) - 0.25).abs() < 1e-5);
        // Zero / tiny period clamped safely to 100ms
        let p = active_sweep_phase(Duration::from_millis(50), 0);
        assert!((p - 0.5).abs() < 1e-5);
    }

    #[test]
    fn click_pulse_sample_is_strictly_finite_and_eased() {
        assert_eq!(click_pulse_sample(Duration::ZERO, 0), None);
        let p0 = click_pulse_sample(Duration::ZERO, 280).expect("active at t=0");
        assert!(p0 > 0.0 && p0 < 0.05);

        let p_mid = click_pulse_sample(Duration::from_millis(140), 280).expect("active mid-flight");
        assert!(p_mid > 0.5 && p_mid < 1.0, "DECELERATE leads at 50% time, got {p_mid}");

        // Terminates cleanly at and beyond duration_ms (0 FPS idle!)
        assert_eq!(click_pulse_sample(Duration::from_millis(280), 280), None);
        assert_eq!(click_pulse_sample(Duration::from_millis(450), 280), None);
    }

    #[test]
    fn click_recoil_and_segment_spring_match_spec() {
        assert_eq!(ef_click_recoil_px(0.0, 1.5), 0.0);
        assert_eq!(ef_click_recoil_px(1.0, 1.5), 0.0);
        assert_eq!(ef_click_recoil_px(f32::NAN, 1.5), 0.0);

        let start = ef_click_recoil_px(0.01, 1.5);
        let late = ef_click_recoil_px(0.75, 1.5);
        assert!(start > 1.3 && start <= 1.5);
        assert!(late.abs() < 0.25);

        let sp = segment_spring();
        assert_eq!(
            format!("{sp:?}"),
            format!(
                "{:?}",
                Spring::new(Duration::from_millis(293))
                    .with_damping(0.75)
                    .with_epsilon(0.25)
            )
        );
    }
}
