use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{Button as BaseButton, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, BorderStyle, BoxShadow, Bounds, ClickEvent, ContentMask, Corners, CursorStyle,
    Edges, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, PathBuilder, Pixels, Point, RenderOnce, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div, fill,
    linear_color_stop, linear_gradient, point, px, quad, relative, size, transparent_black,
};
use smallvec::SmallVec;

use crate::fonts::EndfieldFonts;
use crate::geometry::offset_bounds;
use crate::icons::{EndfieldIcon, endfield_icon};
use crate::motion::{
    FxTier, decode_technical_text_with_tier, ef_active_sweep, ef_click_pulse, ef_click_pulse_state,
    ef_click_recoil_px, ef_spring, segment_spring, snap_spring, telemetry_spring,
};
use crate::tokens::EndfieldTokens;

type ClickCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[inline]
fn active_tokens(cx: &App) -> EndfieldTokens {
    EndfieldTokens::try_global(cx)
        .copied()
        .unwrap_or_else(EndfieldTokens::alabaster)
}

#[inline]
fn active_fonts(cx: &App) -> EndfieldFonts {
    EndfieldFonts::try_global(cx).cloned().unwrap_or_default()
}

/// Paints crisp 1px top & left optical rim catchlights + subtle bottom recessed shadow bevel
/// using pure GPU-instanced `paint_quad` (0 MSAA).
fn paint_chamfer_bevels(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    catchlight: Hsla,
    dark_bevel: Hsla,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w <= 2.0 || h <= 2.0 {
        return;
    }
    // 1px bright top specular catchlight
    window.paint_quad(fill(
        Bounds::new(bounds.origin, size(px(w), px(1.))),
        catchlight,
    ));
    // 1px left optical catchlight (slightly softer than top edge)
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.origin.x, bounds.origin.y + px(1.)),
            size(px(1.), px((h - 2.0).max(0.0))),
        ),
        catchlight.alpha(catchlight.a * 0.65),
    ));
    // 1px bottom recessed shadow bevel
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.origin.x, bounds.bottom() - px(1.)),
            size(px(w), px(1.)),
        ),
        dark_bevel,
    ));
}

/// Paints Endfield tactical corner L-tick micro-brackets using pure `paint_quad`s (0 MSAA).
/// `corners` is `(top_left, top_right, bottom_right)`.
fn paint_corner_l_ticks(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    arm_px: f32,
    thick_px: f32,
    color: Hsla,
    corners: (bool, bool, bool),
) {
    let (top_left, top_right, bottom_right) = corners;
    let bx: f32 = bounds.origin.x.into();
    let by: f32 = bounds.origin.y.into();
    let bw: f32 = bounds.size.width.into();
    let bh: f32 = bounds.size.height.into();
    if !(bx.is_finite() && by.is_finite() && bw.is_finite() && bh.is_finite())
        || bw <= arm_px * 2.0
        || bh <= arm_px * 2.0
        || color.a <= 0.002
    {
        return;
    }
    if top_left {
        window.paint_quad(fill(
            Bounds::new(point(px(bx), px(by)), size(px(arm_px), px(thick_px))),
            color,
        ));
        window.paint_quad(fill(
            Bounds::new(point(px(bx), px(by)), size(px(thick_px), px(arm_px))),
            color,
        ));
    }
    if top_right {
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx + bw - arm_px), px(by)),
                size(px(arm_px), px(thick_px)),
            ),
            color,
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx + bw - thick_px), px(by)),
                size(px(thick_px), px(arm_px)),
            ),
            color,
        ));
    }
    if bottom_right {
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx + bw - arm_px), px(by + bh - thick_px)),
                size(px(arm_px), px(thick_px)),
            ),
            color,
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(px(bx + bw - thick_px), px(by + bh - arm_px)),
                size(px(thick_px), px(arm_px)),
            ),
            color,
        ));
    }
}

/// Paints a crisp slanted Endfield luminous sheen ribbon sweeping from `x = -20%` (`progress = 0.0`)
/// to `x = +120%` (`progress = 1.0`) using pure GPU-instanced `paint_quad` + `linear_gradient(115.0, ...)`
/// clipped cleanly to `bounds` — **0 `paint_path`, 0 MSAA**.
pub(crate) fn paint_diagonal_slash_band(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    _cut: Pixels,
    progress: f32,
    band_width_px: f32,
    color: Hsla,
) {
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let bw: f32 = bounds.size.width.into();
    let bh: f32 = bounds.size.height.into();
    if !(x0.is_finite()
        && y0.is_finite()
        && bw.is_finite()
        && bh.is_finite()
        && progress.is_finite()
        && band_width_px.is_finite())
        || bw <= 2.0
        || bh <= 2.0
        || band_width_px <= 0.5
        || color.a <= 0.002
    {
        return;
    }

    let cx = x0 + (-0.20 + progress.clamp(0.0, 1.0) * 1.40) * bw;
    let half_w = band_width_px * 0.5;
    let trail_w = (band_width_px * 0.65).max(4.0);
    let lead_w = (band_width_px * 0.35).max(2.0);
    let clear = color.alpha(0.0);

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // Trailing slanted luminous ramp (`115°` diagonal specular gradient)
        let trail_bounds = Bounds::new(
            point(px(cx - half_w), px(y0)),
            size(px(trail_w), px(bh)),
        );
        window.paint_quad(fill(
            trail_bounds,
            linear_gradient(
                115.0,
                linear_color_stop(clear, 0.0),
                linear_color_stop(color, 1.0),
            ),
        ));
        // Leading crisp falloff edge
        let lead_bounds = Bounds::new(
            point(px(cx - half_w + trail_w - 0.5), px(y0)),
            size(px(lead_w + 0.5), px(bh)),
        );
        window.paint_quad(fill(
            lead_bounds,
            linear_gradient(
                115.0,
                linear_color_stop(color, 0.0),
                linear_color_stop(clear, 1.0),
            ),
        ));
    });
}

/// Paints the signature Endfield finite kinetic click shockwave (`pulse_p ∈ (0.0, 1.0)`) using
/// pure GPU-instanced `paint_quad` + `linear_gradient(115.0, ...)` — **0 `paint_path`, 0 MSAA**:
/// 1. Subtle plate impact flash (`alpha: 0.22 -> 0.0`)
/// 2. Sweeping `115°` diagonal specular light bar (`x: -20% -> 120%`)
/// 3. Expanding outer border `outline` flash (`alpha: 0.95 -> 0.0`)
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_kinetic_click_shockwave(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    corner_radius: Pixels,
    pulse_p: f32,
    slash_col: Hsla,
    rim_col: Hsla,
    flash_col: Hsla,
) {
    if !pulse_p.is_finite() || pulse_p <= 0.0 || pulse_p >= 1.0 {
        return;
    }
    let bw: f32 = bounds.size.width.into();
    let bh: f32 = bounds.size.height.into();
    if !(bw.is_finite() && bh.is_finite()) || bw <= 2.0 || bh <= 2.0 {
        return;
    }

    let corners = Corners::all(corner_radius);

    // 1. Crisp plate impact surge (0.22 -> 0.0)
    let impact_a = (1.0 - pulse_p).powi(2) * 0.22;
    if impact_a > 0.004 {
        window.paint_quad(fill(bounds, flash_col.alpha(impact_a)).corner_radii(corners));
    }

    // 2. Luminous 115° diagonal specular sweep (x: -20% -> 120%)
    let sheen_env = (pulse_p * std::f32::consts::PI).sin().max(0.0).powf(0.75);
    if sheen_env > 0.01 {
        let outer_w = (bw * 0.36).clamp(24.0, 78.0);
        let core_w = (bw * 0.14).clamp(10.0, 26.0);
        paint_diagonal_slash_band(
            window,
            bounds,
            corner_radius,
            pulse_p,
            outer_w,
            slash_col.alpha(0.32 * sheen_env),
        );
        paint_diagonal_slash_band(
            window,
            bounds,
            corner_radius,
            pulse_p,
            core_w,
            slash_col.alpha(0.70 * sheen_env),
        );
    }

    // 3. Expanding luminous outer border `outline` flash (alpha: 0.95 -> 0.0)
    let rim_a = (1.0 - pulse_p).powf(1.5) * 0.95;
    if rim_a > 0.01 {
        let expand = 2.0 * pulse_p;
        let stroke_w = 1.25 + 1.15 * (1.0 - pulse_p);
        let rim_bounds = Bounds::new(
            point(bounds.origin.x - px(expand), bounds.origin.y - px(expand)),
            size(
                bounds.size.width + px(expand * 2.0),
                bounds.size.height + px(expand * 2.0),
            ),
        );
        window.paint_quad(quad(
            rim_bounds,
            corners,
            transparent_black(),
            Edges::all(px(stroke_w)),
            rim_col.alpha(rim_a),
            BorderStyle::Solid,
        ));
    }
}

/// Paints a crisp Endfield 2×2 rotating tactical quad micro-indicator for `.loading(true)`
/// buttons using 4 GPU-instanced `paint_quad`s — **0 `paint_path`, 0 MSAA**.
fn paint_button_spinner_quad(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    phase: Option<f32>,
    color: Hsla,
) {
    let bx: f32 = bounds.origin.x.into();
    let by: f32 = bounds.origin.y.into();
    let bw: f32 = bounds.size.width.into();
    let bh: f32 = bounds.size.height.into();
    if !(bx.is_finite() && by.is_finite() && bw.is_finite() && bh.is_finite())
        || bw <= 4.0
        || bh <= 4.0
    {
        return;
    }
    let side = bw.min(bh);
    let ox = bx + (bw - side) * 0.5;
    let oy = by + (bh - side) * 0.5;
    let gap = 2.0_f32;
    let cell = ((side - gap - 2.0) * 0.5).clamp(2.5, 6.0);
    let inset = (side - (cell * 2.0 + gap)) * 0.5;

    // Clockwise 2×2 tactical beacon slots: TL -> TR -> BR -> BL
    let slots = [
        (ox + inset, oy + inset),
        (ox + inset + cell + gap, oy + inset),
        (ox + inset + cell + gap, oy + inset + cell + gap),
        (ox + inset, oy + inset + cell + gap),
    ];

    let head = phase.unwrap_or(0.0) * 4.0;
    for (i, &(sx, sy)) in slots.iter().enumerate() {
        let alpha = if phase.is_some() {
            // Smooth clockwise decaying trail across all 4 cells
            let dist = ((head - i as f32).rem_euclid(4.0)) / 4.0;
            let trail = (1.0 - dist).powf(1.8);
            0.22 + 0.78 * trail
        } else {
            // Eco / reduce-motion static diagonal tactical cadence
            if i % 2 == 0 { 0.92 } else { 0.32 }
        };
        window.paint_quad(
            fill(
                Bounds::new(point(px(sx), px(sy)), size(px(cell), px(cell))),
                color.alpha(color.a * alpha),
            )
            .corner_radii(Corners::all(px(1.))),
        );
    }
}

// ============================================================================
// 1. HudOpticalStrip — Hard 3-band #FF1AAC / #00FFA2 / #FFFA00 prism bar
// ============================================================================

/// Hard 3-band Arknights: Endfield optical prism tri-strip (`#FF1AAC` / `#00FFA2` / `#FFFA00`).
#[derive(IntoElement)]
pub struct HudOpticalStrip {
    height: Pixels,
    style: StyleRefinement,
}

impl Default for HudOpticalStrip {
    fn default() -> Self {
        Self::new()
    }
}

impl HudOpticalStrip {
    /// Creates a crisp `2px` optical tri-strip spanning its container's width.
    pub fn new() -> Self {
        Self {
            height: px(2.),
            style: StyleRefinement::default(),
        }
    }

    /// Uses the bold `4px` optical tri-strip thickness.
    pub fn thick(mut self) -> Self {
        self.height = px(4.);
        self
    }

    /// Sets an explicit strip height (`2px` or `4px` standard).
    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }
}

impl Styled for HudOpticalStrip {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudOpticalStrip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let c0 = ef.prism_magenta;
        let c1 = ef.prism_mint;
        let c2 = ef.prism_yellow;

        div()
            .w_full()
            .h(self.height)
            .flex_none()
            .refine_style(&self.style)
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, _| {
                        let w: f32 = bounds.size.width.into();
                        let h: f32 = bounds.size.height.into();
                        if !w.is_finite() || !h.is_finite() || w <= 0.5 || h <= 0.5 {
                            return;
                        }
                        let x = bounds.origin.x;
                        let y = bounds.origin.y;
                        let w1 = (w / 3.0).round();
                        let w2 = (w * 2.0 / 3.0).round() - w1;
                        let w3 = (w - w1 - w2).max(0.0);

                        window.paint_quad(fill(Bounds::new(point(x, y), size(px(w1), px(h))), c0));
                        window.paint_quad(fill(
                            Bounds::new(point(x + px(w1), y), size(px(w2), px(h))),
                            c1,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(point(x + px(w1 + w2), y), size(px(w3), px(h))),
                            c2,
                        ));
                    },
                )
                .size_full(),
            )
    }
}

// ============================================================================
// 2. HudModuleHeader — Sculptural architectural industrial header
// ============================================================================

/// Clean architectural module header:
/// - Tiny `10.5px` uppercase subtitle/category caption
/// - Bold sculptural `32px HarmonyOS Sans Black` title + optional right action slot
/// - Structural rule: `48×3px` matte yellow lead + `1px` hairline + real functional counter badge
#[derive(IntoElement)]
pub struct HudModuleHeader {
    category: SharedString,
    title: SharedString,
    subtitle: SharedString,
    counter: Option<SharedString>,
    action: Option<AnyElement>,
    decode_progress: f32,
    fx_tier: Option<FxTier>,
    style: StyleRefinement,
}

impl HudModuleHeader {
    pub fn new(
        category: impl Into<SharedString>,
        _sys_code: impl Into<SharedString>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
    ) -> Self {
        Self {
            category: category.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            counter: None,
            action: None,
            decode_progress: 1.0,
            fx_tier: None,
            style: StyleRefinement::default(),
        }
    }

    /// Sets the right-aligned `#151515` tabular counter badge (e.g. `"01/12"` or `"32T"`).
    pub fn counter(mut self, counter: impl Into<SharedString>) -> Self {
        self.counter = Some(counter.into());
        self
    }

    /// Optional right-aligned toolbar / action slot on the title row.
    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.action = Some(element.into_any_element());
        self
    }

    /// Drives finite transition character decode (`0.0..=1.0`) for `sys_code` & `subtitle`.
    pub fn decode_progress(mut self, progress: f32) -> Self {
        self.decode_progress = progress;
        self
    }

    /// Explicit FX tier override (otherwise reads global [`FxTier`]).
    pub fn fx_tier(mut self, tier: FxTier) -> Self {
        self.fx_tier = Some(tier);
        self
    }
}

impl Styled for HudModuleHeader {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudModuleHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let tier = self.fx_tier.unwrap_or_else(|| FxTier::current(cx));

        let subtitle_text = if self.subtitle.is_empty() {
            SharedString::new_static("")
        } else {
            decode_technical_text_with_tier(self.subtitle.as_ref(), self.decode_progress, tier)
        };
        let caption_text = if !subtitle_text.is_empty() {
            Some(subtitle_text)
        } else if !self.category.is_empty() {
            Some(self.category)
        } else {
            None
        };

        let lead_color = if ef.is_dark {
            ef.accent_yellow
        } else {
            ef.accent_ink
        };

        v_flex()
            .relative()
            .overflow_hidden()
            .w_full()
            .gap(px(6.))
            .refine_style(&self.style)
            // Bold sculptural 32px HarmonyOS Sans Black title + tiny 10.5px uppercase caption + action slot
            .child(
                h_flex()
                    .relative()
                    .w_full()
                    .justify_between()
                    .items_end()
                    .gap(px(16.))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .min_w_0()
                            .when_some(caption_text, |col, cap| {
                                col.child(
                                    div()
                                        .font(fonts.sans_font(FontWeight::MEDIUM))
                                        .text_size(px(10.5))
                                        .text_color(ef.text_muted)
                                        .child(cap),
                                )
                            })
                            .child(
                                div()
                                    .font(fonts.sans_font(FontWeight::BLACK))
                                    .text_size(px(32.))
                                    .line_height(relative(1.05))
                                    .text_color(ef.text_title)
                                    .child(self.title),
                            ),
                    )
                    .when_some(self.action, |this, action| this.child(action)),
            )
            // Clean architectural rule: 48×3px matte yellow lead + 1px hairline + real functional counter
            .child(
                h_flex()
                    .relative()
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .child(div().w(px(48.)).h(px(3.)).flex_none().bg(lead_color))
                    .child(div().flex_1().h(px(1.)).bg(ef.border_hairline))
                    .when_some(self.counter, |this, counter| {
                        this.child(
                            div()
                                .flex_none()
                                .px(px(8.))
                                .py(px(2.))
                                .bg(ef.bg_counter)
                                .font(fonts.numeral_font(FontWeight::BOLD))
                                .text_size(px(10.5))
                                .text_color(ef.accent_yellow)
                                .child(counter),
                        )
                    }),
            )
    }
}

// ============================================================================
// 4. HudButton — Multi-layer elevated chamfered 9px tactile switch
// ============================================================================

/// Semantic surface materiality variants for [`HudButton`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HudButtonVariant {
    /// Industrial protocol yellow gradient (`#FFFC6B → #E9CF12`), obsidian `#121212` ink.
    Primary,
    /// Warm-mineral ceramic alabaster gradient (`#E4E5E0 → #C6C7C2`), `#121212` ink, 1px specular top edge.
    Ceramic,
    /// Recessed obsidian / mineral control plate with luminous hairline border & accent hover rim.
    #[default]
    Tactical,
    /// Crimson power / destructive chamfered plate (`#E83333`).
    Danger,
    /// Transparent ghost button with crisp rim on hover.
    Ghost,
}

/// Sizing tiers for [`HudButton`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HudButtonSize {
    Sm,
    #[default]
    Md,
    Lg,
}

/// Keyboard-focusable matte industrial Endfield action button — strict 1:1 replica of
/// `EndfieldHUD/Sources/HUDDesignButtons.swift::HUDButton`:
/// - `Primary`: matte 3-stop `#FFFC6B → #FFFA00 (38%) → #E9CF12` 9px top-right chamfer + exact `4×4px` `#111111` bottom-right registration pixel.
/// - `Tactical` (`secondary`): sharp `0px` matte block (`#383838` → `#484848` dark / `#DEDEDA` → `#CDCDC9` light) with left `4×12px` accent bar smoothly morphing into a `▶` triangle on hover/select.
/// - `Ceramic` (`light`): matte `#ECEDE8 → #CDCEC9` 9px top-right chamfer, `#151515` ink.
/// - `Danger`: matte `#E5383B → #C4272A` 9px chamfer + `4×4px` `#111111` registration pixel.
/// - `Ghost`: matte transparent surface with hairline only on hover/selected.
#[derive(IntoElement)]
pub struct HudButton {
    id: ElementId,
    label: SharedString,
    icon: Option<EndfieldIcon>,
    prefix_tag: Option<SharedString>,
    badge: Option<SharedString>,
    variant: HudButtonVariant,
    size: HudButtonSize,
    cut: Pixels,
    disabled: bool,
    loading: bool,
    selected: bool,
    on_click: Option<ClickCallback>,
    style: StyleRefinement,
}

impl HudButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            prefix_tag: None,
            badge: None,
            variant: HudButtonVariant::Tactical,
            size: HudButtonSize::Md,
            cut: px(9.),
            disabled: false,
            loading: false,
            selected: false,
            on_click: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn variant(mut self, variant: HudButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn primary(self) -> Self {
        self.variant(HudButtonVariant::Primary)
    }

    pub fn ceramic(self) -> Self {
        self.variant(HudButtonVariant::Ceramic)
    }

    pub fn tactical(self) -> Self {
        self.variant(HudButtonVariant::Tactical)
    }

    pub fn danger(self) -> Self {
        self.variant(HudButtonVariant::Danger)
    }

    pub fn ghost(self) -> Self {
        self.variant(HudButtonVariant::Ghost)
    }

    pub fn size(mut self, size: HudButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn small(self) -> Self {
        self.size(HudButtonSize::Sm)
    }

    pub fn large(self) -> Self {
        self.size(HudButtonSize::Lg)
    }

    /// Sets custom top-right 45° chamfer cut size (default `9px`, matching `HUDMetric.buttonChamfer`).
    pub fn cut(mut self, cut: Pixels) -> Self {
        self.cut = cut;
        self
    }

    /// Leading `15px` crisp geometric [`EndfieldIcon`] before the label.
    pub fn icon(mut self, icon: EndfieldIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Leading technical index or shortcut prefix (e.g. `"[01]"`).
    pub fn prefix_tag(mut self, tag: impl Into<SharedString>) -> Self {
        self.prefix_tag = Some(tag.into());
        self
    }

    /// Trailing micro-badge.
    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shows an active 120–240 Hz sweeping Endfield energy bar + rotating micro-spinner arc,
    /// settling back to strictly 0 FPS the instant `loading == false`.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl Styled for HudButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// Paints `HudButton`'s left vertical accent bar smoothly morphing into a crisp stepped
/// Endfield right-pointing tactical chevron (`4×12` bar → stepped `▶` indicator) using pure
/// GPU-instanced `paint_quad`s — **0 `paint_path`, 0 MSAA**.
fn paint_secondary_morph_bar(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    morph_t: f32,
    color: Hsla,
) {
    let bx: f32 = bounds.origin.x.into();
    let by: f32 = bounds.origin.y.into();
    let bh: f32 = bounds.size.height.into();
    if !(bx.is_finite() && by.is_finite() && bh.is_finite()) || bh < 12.0 {
        return;
    }
    let ox = bx + 8.0;
    let cy = by + bh * 0.5;
    let t = morph_t.clamp(0.0, 1.0);

    if t <= 0.02 {
        window.paint_quad(fill(
            Bounds::new(point(px(ox), px(cy - 6.0)), size(px(4.0), px(12.0))),
            color,
        ));
        return;
    }

    // 3 stepped vertical slices that seamlessly form a 4×12 bar at t=0 and a sharp ▶ arrow at t=1
    let slices = [
        (0.0_f32, 2.0_f32, 12.0_f32, 8.0_f32, 2.0_f32),
        (1.5_f32, 4.0_f32, 12.0_f32, 4.8_f32, 2.0_f32),
        (2.0_f32, 6.0_f32, 12.0_f32, 2.2_f32, 2.2_f32),
    ];
    for &(x0, x1, h0, h1, sw) in &slices {
        let sx = ox + x0 + (x1 - x0) * t;
        let sh = h0 + (h1 - h0) * t;
        window.paint_quad(fill(
            Bounds::new(point(px(sx), px(cy - sh * 0.5)), size(px(sw), px(sh))),
            color,
        ));
    }
}

/// Paints the exact matte 3-stop Endfield primary yellow gradient (`#FFFC6B 0% → #FFFA00 38% → #E9CF12 100%`)
/// using pure GPU-instanced `paint_quad`s (`Corners::all(px(2.))`) — **0 `paint_path`, 0 MSAA**.
fn paint_primary_three_stop_plate(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    high: Hsla,
    mid: Hsla,
    low: Hsla,
) {
    let bx: f32 = bounds.origin.x.into();
    let by: f32 = bounds.origin.y.into();
    let bw: f32 = bounds.size.width.into();
    let bh: f32 = bounds.size.height.into();
    if !(bx.is_finite() && by.is_finite() && bw.is_finite() && bh.is_finite())
        || bw <= 1.0
        || bh <= 1.0
    {
        return;
    }
    let split_h = (bh * 0.38).clamp(1.0, bh);

    // Lower 62% (`#FFFA00 → #E9CF12`), overlapped 0.5px upward to eliminate subpixel seam
    if bh - split_h > 0.5 {
        let lower_y = (by + split_h - 0.5).max(by);
        let lower_h = (by + bh - lower_y).max(0.5);
        window.paint_quad(
            fill(
                Bounds::new(point(px(bx), px(lower_y)), size(px(bw), px(lower_h))),
                linear_gradient(
                    180.,
                    linear_color_stop(mid, 0.0),
                    linear_color_stop(low, 1.0),
                ),
            )
            .corner_radii(Corners {
                top_left: px(0.),
                top_right: px(0.),
                bottom_right: px(2.),
                bottom_left: px(2.),
            }),
        );
    }

    // Upper 38% (`#FFFC6B → #FFFA00`)
    window.paint_quad(
        fill(
            Bounds::new(bounds.origin, size(px(bw), px(split_h))),
            linear_gradient(
                180.,
                linear_color_stop(high, 0.0),
                linear_color_stop(mid, 1.0),
            ),
        )
        .corner_radii(Corners {
            top_left: px(2.),
            top_right: px(2.),
            bottom_right: px(0.),
            bottom_left: px(0.),
        }),
    );
}

impl RenderOnce for HudButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let tier = FxTier::current(cx);
        let loading = self.loading;
        let disabled = self.disabled;
        let interactive = !disabled && !loading;

        let focus_id = ElementId::NamedChild(self.id.clone().into(), "ef-btn-focus".into());
        let focus_handle = window
            .use_keyed_state(focus_id, cx, |_, cx| cx.focus_handle().tab_stop(true))
            .read(cx)
            .clone();
        let is_focused = focus_handle.is_focused(window);

        let hover_id = ElementId::NamedChild(self.id.clone().into(), "ef-btn-hover".into());
        let hover_entity = window.use_keyed_state(hover_id, cx, |_, _| false);
        let is_hovered = *hover_entity.read(cx) && interactive;

        let click_pulse = ef_click_pulse_state(self.id.clone(), window, cx);
        let pulse_p = if interactive {
            click_pulse.sample(self.id.clone(), 280, tier, window, cx)
        } else {
            0.0
        };
        let load_phase = ef_active_sweep(
            loading,
            ElementId::NamedChild(self.id.clone().into(), "ef-btn-load".into()),
            1100,
            tier,
            window,
            cx,
        );

        // Verbatim EndfieldHUD HUDButton.Size metrics
        let (height, pad_x, font_sz) = match self.size {
            HudButtonSize::Sm => (px(26.), px(11.), px(10.5)),
            HudButtonSize::Md => (px(32.), px(16.), px(12.)),
            HudButtonSize::Lg => (px(40.), px(22.), px(13.)),
        };
        let is_tactical = matches!(self.variant, HudButtonVariant::Tactical);
        let pad_left = if is_tactical {
            match self.size {
                HudButtonSize::Sm => px(20.),
                HudButtonSize::Md | HudButtonSize::Lg => px(22.),
            }
        } else {
            pad_x
        };

        let hover_t = ef_spring(
            ElementId::NamedChild(self.id.clone().into(), "ef-btn-hover-t".into()),
            if is_hovered { 1.0_f32 } else { 0.0_f32 },
            snap_spring(),
            tier,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let morph_t = if is_tactical {
            ef_spring(
                ElementId::NamedChild(self.id.clone().into(), "ef-btn-bar-morph".into()),
                if (is_hovered || self.selected || loading) && !disabled {
                    1.0_f32
                } else {
                    0.0_f32
                },
                snap_spring(),
                tier,
                window,
                cx,
            )
            .clamp(0.0, 1.0)
        } else {
            0.0
        };

        let near_black: Hsla = gpui_kit::rgb(0x111111).into();
        let counter_ink: Hsla = gpui_kit::rgb(0x151515).into();
        let text_col: Hsla = match self.variant {
            HudButtonVariant::Primary => near_black,
            HudButtonVariant::Ceramic => counter_ink,
            HudButtonVariant::Tactical => {
                if ef.is_dark {
                    gpui_kit::rgb(0xEEEEEE).into()
                } else {
                    near_black
                }
            }
            HudButtonVariant::Danger => gpui_kit::rgb(0xFFFFFF).into(),
            HudButtonVariant::Ghost => {
                if self.selected {
                    ef.accent_ink
                } else {
                    ef.text_body
                }
            }
        };

        let variant = self.variant;
        let selected = self.selected;
        let is_dark = ef.is_dark;
        let accent_high = ef.accent_high;
        let accent_yellow = ef.accent_yellow;
        let accent_low = ef.accent_low;
        let accent_ink = ef.accent_ink;
        let hairline_col = ef.border_strong;
        let focus_rim = is_focused.then_some(if is_dark { accent_yellow } else { accent_ink });

        let lift_y = if interactive {
            if matches!(variant, HudButtonVariant::Ghost) {
                -0.6 * hover_t
            } else {
                -hover_t
            }
        } else {
            0.0
        };
        let recoil_y = ef_click_recoil_px(pulse_p, 1.5);
        let total_y = lift_y + recoil_y;

        let mut btn = BaseButton::new(self.id)
            .track_focus(&focus_handle)
            .disabled(disabled)
            .selected(selected)
            .accessibility_label(self.label.clone())
            .relative()
            .top(px(total_y))
            .h(height)
            .pl(pad_left)
            .pr(pad_x)
            .cursor(if disabled {
                CursorStyle::OperationNotAllowed
            } else if loading {
                CursorStyle::Arrow
            } else {
                CursorStyle::PointingHand
            })
            .when(disabled, |this| this.opacity(0.35))
            .when(interactive, |this| {
                this.active(|s| s.top(px(1.5)).opacity(0.92))
            })
            .refine_style(&self.style);

        if interactive {
            let hover_ent = hover_entity.clone();
            btn = btn.on_hover(move |hovered, _, cx| {
                hover_ent.update(cx, |state, _| *state = *hovered);
            });

            let handler = self.on_click;
            let pulse_handle = click_pulse.clone();
            btn = btn.on_click(move |ev, window, cx| {
                pulse_handle.trigger(window, cx);
                if let Some(ref cb) = handler {
                    cb(ev, window, cx);
                }
            });
        }

        let matte_brighten_alpha = 0.08 * hover_t;
        let corner_radius = match variant {
            HudButtonVariant::Primary | HudButtonVariant::Ceramic | HudButtonVariant::Danger => {
                px(2.)
            }
            HudButtonVariant::Tactical | HudButtonVariant::Ghost => px(2.),
        };
        let corners = Corners::all(corner_radius);
        let has_accent_cut = matches!(
            variant,
            HudButtonVariant::Primary | HudButtonVariant::Ceramic | HudButtonVariant::Danger
        ) && f32::from(self.cut) > 0.5;

        let (slash_col, rim_flash_col, impact_flash_col): (Hsla, Hsla, Hsla) = match variant {
            HudButtonVariant::Primary => (
                gpui_kit::hsla(56.0 / 360.0, 1.0, 0.96, 1.0),
                gpui_kit::hsla(56.0 / 360.0, 1.0, 0.95, 1.0),
                gpui_kit::hsla(0.0, 0.0, 1.0, 1.0),
            ),
            HudButtonVariant::Tactical => (
                if is_dark {
                    gpui_kit::hsla(58.0 / 360.0, 0.95, 0.84, 1.0)
                } else {
                    gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
                },
                accent_yellow,
                if is_dark { accent_yellow } else { near_black },
            ),
            HudButtonVariant::Ceramic => (
                gpui_kit::hsla(0.0, 0.0, 1.0, 1.0),
                if is_dark {
                    gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
                } else {
                    accent_ink
                },
                gpui_kit::hsla(0.0, 0.0, 1.0, 1.0),
            ),
            HudButtonVariant::Danger => (
                gpui_kit::hsla(0.0, 1.0, 0.94, 1.0),
                gpui_kit::hsla(0.0, 1.0, 0.84, 1.0),
                gpui_kit::hsla(0.0, 0.0, 1.0, 1.0),
            ),
            HudButtonVariant::Ghost => (
                if is_dark {
                    accent_yellow
                } else {
                    accent_ink
                },
                if is_dark {
                    accent_yellow
                } else {
                    accent_ink
                },
                if is_dark {
                    accent_yellow
                } else {
                    near_black
                },
            ),
        };

        let load_bar_col: Hsla = match variant {
            HudButtonVariant::Primary => near_black,
            HudButtonVariant::Danger => gpui_kit::hsla(0.0, 1.0, 0.92, 1.0),
            _ => {
                if is_dark {
                    accent_yellow
                } else {
                    accent_ink
                }
            }
        };

        btn
            // Matte architectural plate + spring hover glow + active loading energy sweep (0 paint_path!)
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, _| {
                            match variant {
                                HudButtonVariant::Primary => {
                                    paint_primary_three_stop_plate(
                                        window,
                                        bounds,
                                        accent_high,
                                        accent_yellow,
                                        accent_low,
                                    );
                                    // Crisp 1px top specular catchlight
                                    window.paint_quad(fill(
                                        Bounds::new(bounds.origin, size(bounds.size.width, px(1.))),
                                        gpui_kit::hsla(58.0 / 360.0, 1.0, 0.94, 0.55),
                                    ));
                                    // Left architectural anchor stripe
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(bounds.origin.x, bounds.origin.y + px(3.)),
                                            size(px(2.), (bounds.size.height - px(6.)).max(px(0.))),
                                        ),
                                        near_black.alpha(0.32),
                                    ));
                                    if matte_brighten_alpha > 0.002 {
                                        window.paint_quad(
                                            fill(
                                                bounds,
                                                gpui_kit::hsla(0.0, 0.0, 1.0, matte_brighten_alpha),
                                            )
                                            .corner_radii(corners),
                                        );
                                        window.paint_quad(quad(
                                            bounds,
                                            corners,
                                            transparent_black(),
                                            Edges::all(px(1.2)),
                                            gpui_kit::hsla(
                                                58.0 / 360.0,
                                                1.0,
                                                0.92,
                                                0.85 * hover_t,
                                            ),
                                            BorderStyle::Solid,
                                        ));
                                    } else {
                                        window.paint_quad(quad(
                                            bounds,
                                            corners,
                                            transparent_black(),
                                            Edges::all(px(1.)),
                                            near_black.alpha(0.18),
                                            BorderStyle::Solid,
                                        ));
                                    }
                                    // Top-right tactical notch tick + exact HUDButton signature 4×4px #111111 bottom-right registration pixel
                                    if has_accent_cut {
                                        paint_corner_l_ticks(
                                            window,
                                            bounds,
                                            6.0,
                                            1.5,
                                            near_black.alpha(0.38),
                                            (false, true, false),
                                        );
                                    }
                                    let bw: f32 = bounds.size.width.into();
                                    let bh: f32 = bounds.size.height.into();
                                    if bw >= 20.0 && bh >= 16.0 {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(
                                                    bounds.right() - px(10.),
                                                    bounds.bottom() - px(9.),
                                                ),
                                                size(px(4.), px(4.)),
                                            ),
                                            near_black,
                                        ));
                                    }
                                }
                                HudButtonVariant::Tactical => {
                                    // Crisp matte architectural plate: #383838 → #4A4A4A (dark) / #DEDEDA → #CBCBC7 (light)
                                    let fill_l = if is_dark {
                                        (0x38 as f32 + (0x4A - 0x38) as f32 * hover_t) / 255.0
                                    } else {
                                        (0xDE as f32 - (0xDE - 0xCB) as f32 * hover_t) / 255.0
                                    };
                                    let fill_col = if is_dark {
                                        gpui_kit::hsla(0.0, 0.0, fill_l, 1.0)
                                    } else {
                                        gpui_kit::hsla(60.0 / 360.0, 0.05, fill_l, 1.0)
                                    };
                                    let border_col = if hover_t > 0.01 && !selected {
                                        accent_ink.alpha(0.72 * hover_t)
                                    } else {
                                        hairline_col.alpha(if is_dark { 0.40 } else { 0.50 })
                                    };
                                    window.paint_quad(quad(
                                        bounds,
                                        corners,
                                        fill_col,
                                        Edges::all(px(1.)),
                                        border_col,
                                        BorderStyle::Solid,
                                    ));

                                    // Morphing left bar (4×12 vertical bar → stepped ▶ tactical pointer)
                                    paint_secondary_morph_bar(window, bounds, morph_t, accent_ink);

                                    // Subtle bottom-right tactical corner tick
                                    paint_corner_l_ticks(
                                        window,
                                        bounds,
                                        5.0,
                                        1.0,
                                        accent_ink.alpha(0.28 + 0.50 * hover_t),
                                        (false, false, true),
                                    );

                                    // Selected state: crisp matte 1px top/bottom hairlines
                                    if selected {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                bounds.origin,
                                                size(bounds.size.width, px(1.)),
                                            ),
                                            accent_ink.alpha(0.75 + 0.25 * hover_t),
                                        ));
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(bounds.origin.x, bounds.bottom() - px(1.)),
                                                size(bounds.size.width, px(1.)),
                                            ),
                                            accent_ink.alpha(0.75 + 0.25 * hover_t),
                                        ));
                                    }
                                }
                                HudButtonVariant::Ceramic => {
                                    // Verbatim HUDColor.lightButton: #ECEDE8 → #CDCEC9
                                    let rim = if matte_brighten_alpha > 0.002 {
                                        if is_dark {
                                            gpui_kit::hsla(0.0, 0.0, 1.0, 0.80 * hover_t)
                                        } else {
                                            near_black.alpha(0.45 * hover_t)
                                        }
                                    } else {
                                        near_black.alpha(0.18)
                                    };
                                    window.paint_quad(quad(
                                        bounds,
                                        corners,
                                        linear_gradient(
                                            180.,
                                            linear_color_stop(gpui_kit::rgb(0xECEDE8), 0.0),
                                            linear_color_stop(gpui_kit::rgb(0xCDCEC9), 1.0),
                                        ),
                                        Edges::all(px(1.)),
                                        rim,
                                        BorderStyle::Solid,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(bounds.origin, size(bounds.size.width, px(1.))),
                                        gpui_kit::hsla(0.0, 0.0, 1.0, 0.72),
                                    ));
                                    if matte_brighten_alpha > 0.002 {
                                        window.paint_quad(
                                            fill(
                                                bounds,
                                                gpui_kit::hsla(0.0, 0.0, 1.0, matte_brighten_alpha),
                                            )
                                            .corner_radii(corners),
                                        );
                                    }
                                    if has_accent_cut {
                                        paint_corner_l_ticks(
                                            window,
                                            bounds,
                                            6.0,
                                            1.5,
                                            near_black.alpha(0.32),
                                            (false, true, false),
                                        );
                                    }
                                }
                                HudButtonVariant::Danger => {
                                    let rim = if matte_brighten_alpha > 0.002 {
                                        gpui_kit::hsla(0.0, 1.0, 0.90, 0.72 * hover_t)
                                    } else {
                                        gpui_kit::hsla(0.0, 0.80, 0.72, 0.28)
                                    };
                                    window.paint_quad(quad(
                                        bounds,
                                        corners,
                                        linear_gradient(
                                            180.,
                                            linear_color_stop(gpui_kit::rgb(0xE5383B), 0.0),
                                            linear_color_stop(gpui_kit::rgb(0xC4272A), 1.0),
                                        ),
                                        Edges::all(px(1.)),
                                        rim,
                                        BorderStyle::Solid,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(bounds.origin, size(bounds.size.width, px(1.))),
                                        gpui_kit::hsla(0.0, 1.0, 0.88, 0.35),
                                    ));
                                    if matte_brighten_alpha > 0.002 {
                                        window.paint_quad(
                                            fill(
                                                bounds,
                                                gpui_kit::hsla(0.0, 0.0, 1.0, matte_brighten_alpha),
                                            )
                                            .corner_radii(corners),
                                        );
                                    }
                                    if has_accent_cut {
                                        paint_corner_l_ticks(
                                            window,
                                            bounds,
                                            6.0,
                                            1.5,
                                            near_black.alpha(0.38),
                                            (false, true, false),
                                        );
                                    }
                                    let bw: f32 = bounds.size.width.into();
                                    let bh: f32 = bounds.size.height.into();
                                    if bw >= 20.0 && bh >= 16.0 {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(
                                                    bounds.right() - px(10.),
                                                    bounds.bottom() - px(9.),
                                                ),
                                                size(px(4.), px(4.)),
                                            ),
                                            near_black,
                                        ));
                                    }
                                }
                                HudButtonVariant::Ghost => {
                                    if hover_t > 0.01 {
                                        let hover_bg = if is_dark {
                                            gpui_kit::hsla(0.0, 0.0, 1.0, 0.08 * hover_t)
                                        } else {
                                            gpui_kit::hsla(0.0, 0.0, 0.0, 0.07 * hover_t)
                                        };
                                        let rim = if selected {
                                            accent_ink.alpha(0.88)
                                        } else {
                                            hairline_col
                                                .alpha((hairline_col.a * 1.6).min(0.90) * hover_t)
                                        };
                                        window.paint_quad(quad(
                                            bounds,
                                            corners,
                                            hover_bg,
                                            Edges::all(px(1.)),
                                            rim,
                                            BorderStyle::Solid,
                                        ));
                                    } else if selected {
                                        window.paint_quad(quad(
                                            bounds,
                                            corners,
                                            transparent_black(),
                                            Edges::all(px(1.)),
                                            accent_ink.alpha(0.7),
                                            BorderStyle::Solid,
                                        ));
                                    }
                                }
                            }

                            // Active `.loading(true)` sweeping luminous Endfield energy bar (0 FPS when loading == false)
                            if loading {
                                let bw: f32 = bounds.size.width.into();
                                let ox: f32 = bounds.origin.x.into();
                                if let Some(phase) = load_phase {
                                    let sweep_w = (bw * 0.34).clamp(24.0, 74.0);
                                    paint_diagonal_slash_band(
                                        window,
                                        bounds,
                                        corner_radius,
                                        phase,
                                        sweep_w,
                                        load_bar_col.alpha(0.24),
                                    );
                                    paint_diagonal_slash_band(
                                        window,
                                        bounds,
                                        corner_radius,
                                        phase,
                                        (sweep_w * 0.36).max(8.0),
                                        gpui_kit::hsla(0.0, 0.0, 1.0, 0.42),
                                    );
                                    // Crisp 2px bottom laser rail gliding cleanly across the button
                                    let seg_w = (bw * 0.36).clamp(18.0, 88.0);
                                    let raw_x = ox + (-seg_w + phase * (bw + seg_w));
                                    let x0 = raw_x.max(ox);
                                    let x1 = (raw_x + seg_w).min(ox + bw);
                                    if x1 > x0 + 0.5 {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(px(x0), bounds.bottom() - px(2.)),
                                                size(px(x1 - x0), px(2.)),
                                            ),
                                            load_bar_col.alpha(0.92),
                                        ));
                                    }
                                } else {
                                    // Eco / reduce-motion static active indicator rail
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(bounds.origin.x, bounds.bottom() - px(2.)),
                                            size(bounds.size.width, px(2.)),
                                        ),
                                        load_bar_col.alpha(0.70),
                                    ));
                                }
                                window.paint_quad(quad(
                                    bounds,
                                    corners,
                                    transparent_black(),
                                    Edges::all(px(1.)),
                                    load_bar_col.alpha(0.55),
                                    BorderStyle::Solid,
                                ));
                            }

                            if let Some(fcol) = focus_rim {
                                window.paint_quad(quad(
                                    bounds,
                                    corners,
                                    transparent_black(),
                                    Edges::all(px(1.5)),
                                    fcol,
                                    BorderStyle::Solid,
                                ));
                            }
                        },
                    )
                    .size_full(),
                ),
            )
            // Self-contained 280ms Endfield Kinetic Click Shockwave (mounted ONLY while pulsing -> 0 FPS idle!)
            .when(pulse_p > 0.0, |this| {
                this.child(
                    div().absolute().inset_0().child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |_, bounds, window, _| {
                                paint_kinetic_click_shockwave(
                                    window,
                                    bounds,
                                    corner_radius,
                                    pulse_p,
                                    slash_col,
                                    rim_flash_col,
                                    impact_flash_col,
                                );
                            },
                        )
                        .size_full(),
                    ),
                )
            })
            // Foreground crisp icon / loading micro-quad indicator + HarmonyOS Sans Bold typography
            .child(
                h_flex()
                    .relative()
                    .items_center()
                    .gap(px(8.))
                    .text_color(text_col)
                    .when(loading, |row| {
                        row.child(
                            div().size(px(14.)).flex_none().child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |_, bounds, window, _| {
                                        paint_button_spinner_quad(
                                            window,
                                            bounds,
                                            load_phase,
                                            text_col,
                                        );
                                    },
                                )
                                .size_full(),
                            ),
                        )
                    })
                    .when(!loading, |row| {
                        row.when_some(self.icon, |r, icon| {
                            r.child(endfield_icon(icon, 15.0, text_col))
                        })
                    })
                    .when_some(self.prefix_tag, |row, tag| {
                        row.child(
                            div()
                                .font(fonts.numeral_font(FontWeight::BOLD))
                                .text_size(px(10.))
                                .opacity(0.8)
                                .child(tag),
                        )
                    })
                    .child(
                        div()
                            .font(fonts.sans_font(FontWeight::BOLD))
                            .text_size(font_sz)
                            .child(self.label),
                    )
                    .when_some(self.badge, |row, badge| {
                        row.child(
                            div()
                                .font(fonts.numeral_font(FontWeight::SEMIBOLD))
                                .text_size(px(10.))
                                .opacity(0.75)
                                .child(badge),
                        )
                    }),
            )
    }
}

// ============================================================================
// 4b. HudIconButton — 1:1 EndfieldHUD HUDIconButton matte square/round icon button
// ============================================================================

/// Visual polarity variants for [`HudIconButton`] (`EndfieldHUD/Sources/HUDDesignButtons.swift`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HudIconButtonStyle {
    /// Matte `#2B2B2B` (`#E3E3DE` light) square with `1px #444444 → #888888` hover ring.
    #[default]
    Dark,
    /// Solid `#FFFA00` fill, `#111111` icon, zero ring.
    On,
    /// Matte `#ECEDE8` fill, `1px #B9BAB5` ring, `#151515` icon.
    Light,
    /// Hollow circle with `2px #DDDDDD` ring inverting to solid white + dark arrow on hover.
    Back,
}

/// Crisp matte icon-only button replicating `EndfieldHUD::HUDIconButton` (lines 124–178).
#[derive(IntoElement)]
pub struct HudIconButton {
    id: ElementId,
    icon: EndfieldIcon,
    label: Option<SharedString>,
    variant: HudIconButtonStyle,
    is_on: bool,
    round: bool,
    big: bool,
    custom_side: Option<Pixels>,
    custom_icon_size: Option<f32>,
    disabled: bool,
    on_click: Option<ClickCallback>,
    style: StyleRefinement,
}

impl HudIconButton {
    pub fn new(id: impl Into<ElementId>, icon: EndfieldIcon) -> Self {
        Self {
            id: id.into(),
            icon,
            label: None,
            variant: HudIconButtonStyle::Dark,
            is_on: false,
            round: false,
            big: false,
            custom_side: None,
            custom_icon_size: None,
            disabled: false,
            on_click: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn variant(mut self, variant: HudIconButtonStyle) -> Self {
        self.variant = variant;
        self
    }

    pub fn dark(self) -> Self {
        self.variant(HudIconButtonStyle::Dark)
    }

    /// Toggles the active yellow `#FFFA00` + `#111111` state (matches `HUDIconButton.isOn`).
    pub fn on(mut self, is_on: bool) -> Self {
        self.is_on = is_on;
        self
    }

    pub fn light(self) -> Self {
        self.variant(HudIconButtonStyle::Light)
    }

    pub fn back(self) -> Self {
        self.variant(HudIconButtonStyle::Back)
    }

    pub fn round(mut self, round: bool) -> Self {
        self.round = round;
        self
    }

    pub fn big(mut self, big: bool) -> Self {
        self.big = big;
        self
    }

    pub fn side(mut self, side: Pixels) -> Self {
        self.custom_side = Some(side);
        self
    }

    pub fn icon_size(mut self, size_px: f32) -> Self {
        self.custom_icon_size = Some(size_px);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl Styled for HudIconButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudIconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let tier = FxTier::current(cx);

        let side = self
            .custom_side
            .unwrap_or_else(|| if self.big { px(44.) } else { px(30.) });
        let side_f: f32 = side.into();
        let icon_sz = self.custom_icon_size.unwrap_or(match self.variant {
            HudIconButtonStyle::Back => 14.0,
            _ if self.big => 20.0,
            _ => 15.0,
        });

        let hover_id = ElementId::NamedChild(self.id.clone().into(), "ef-icon-btn-hover".into());
        let hover_entity = window.use_keyed_state(hover_id, cx, |_, _| false);
        let is_hovered = *hover_entity.read(cx) && !self.disabled;

        let hover_t = ef_spring(
            ElementId::NamedChild(self.id.clone().into(), "ef-icon-btn-t".into()),
            if is_hovered { 1.0_f32 } else { 0.0_f32 },
            snap_spring(),
            tier,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let click_pulse = ef_click_pulse_state(self.id.clone(), window, cx);
        let pulse_p = if !self.disabled {
            click_pulse.sample(self.id.clone(), 260, tier, window, cx)
        } else {
            0.0
        };
        let lift_y = if !self.disabled {
            -hover_t + ef_click_recoil_px(pulse_p, 1.2)
        } else {
            0.0
        };

        let near_black: Hsla = gpui_kit::rgb(0x111111).into();
        let counter_ink: Hsla = gpui_kit::rgb(0x151515).into();
        let is_on = self.is_on || matches!(self.variant, HudIconButtonStyle::On);
        let is_back = matches!(self.variant, HudIconButtonStyle::Back);
        let is_round = is_back || self.round;

        let (bg_col, border_col, icon_col): (Hsla, Option<Hsla>, Hsla) = if is_back {
            let fg: Hsla = if ef.is_dark {
                gpui_kit::rgb(0xFFFFFF).into()
            } else {
                near_black
            };
            let inv: Hsla = if ef.is_dark {
                near_black
            } else {
                gpui_kit::rgb(0xFFFFFF).into()
            };
            let ring: Hsla = if ef.is_dark {
                gpui_kit::rgb(0xDDDDDD).into()
            } else {
                gpui_kit::rgb(0x2A2A2A).into()
            };
            (
                fg.alpha(hover_t),
                Some(ring),
                if hover_t >= 0.5 { inv } else { fg },
            )
        } else if is_on {
            (ef.accent_yellow, None, near_black)
        } else if matches!(self.variant, HudIconButtonStyle::Light) {
            (
                gpui_kit::rgb(0xECEDE8).into(),
                Some(gpui_kit::rgb(0xB9BAB5).into()),
                counter_ink,
            )
        } else {
            let fill_c: Hsla = if ef.is_dark {
                gpui_kit::rgb(0x2B2B2B).into()
            } else {
                gpui_kit::rgb(0xE3E3DE).into()
            };
            let ring_l = if ef.is_dark {
                (0x44 as f32 + (0x88 - 0x44) as f32 * hover_t) / 255.0
            } else {
                (0xB8 as f32 - (0xB8 - 0x70) as f32 * hover_t) / 255.0
            };
            let text_c: Hsla = if ef.is_dark {
                gpui_kit::rgb(0xEEEEEE).into()
            } else {
                near_black
            };
            (fill_c, Some(gpui_kit::hsla(0.0, 0.0, ring_l, 1.0)), text_c)
        };

        let radius = if is_round { px(999.) } else { px(2.) };
        let pulse_rim = if is_on {
            gpui_kit::hsla(56.0 / 360.0, 1.0, 0.96, 1.0)
        } else if ef.is_dark {
            ef.accent_yellow
        } else {
            ef.accent_ink
        };
        let pulse_slash = if ef.is_dark || is_on {
            gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
        } else {
            ef.accent_yellow
        };

        let mut btn = BaseButton::new(self.id)
            .relative()
            .top(px(lift_y))
            .w(side)
            .h(side)
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius)
            .bg(bg_col)
            .when_some(border_col, |b, ring| {
                if is_back && side_f >= 30.0 {
                    b.border_2().border_color(ring)
                } else {
                    b.border_1().border_color(ring)
                }
            })
            .disabled(self.disabled)
            .cursor(if self.disabled {
                CursorStyle::OperationNotAllowed
            } else {
                CursorStyle::PointingHand
            })
            .when(self.disabled, |b| b.opacity(0.35))
            .when(!self.disabled, |b| {
                b.active(|s| s.top(px(1.0)).opacity(0.90))
            })
            .when_some(self.label, |b, lbl| b.accessibility_label(lbl))
            .refine_style(&self.style);

        if !self.disabled {
            let hover_ent = hover_entity.clone();
            btn = btn.on_hover(move |hovered, _, cx| {
                hover_ent.update(cx, |state, _| *state = *hovered);
            });
            let handler = self.on_click;
            let pulse_handle = click_pulse.clone();
            btn = btn.on_click(move |ev, window, cx| {
                pulse_handle.trigger(window, cx);
                if let Some(ref cb) = handler {
                    cb(ev, window, cx);
                }
            });
        }

        btn.when(pulse_p > 0.0, |b| {
            b.child(
                div().absolute().inset_0().child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, _| {
                            if is_round {
                                let expand = 6.0 * pulse_p;
                                let rim_a = (1.0 - pulse_p).powf(1.5) * 0.95;
                                let ring_w = (1.8 * (1.0 - 0.5 * pulse_p)).max(0.8);
                                let ring_bounds = Bounds::new(
                                    point(
                                        bounds.origin.x - px(expand),
                                        bounds.origin.y - px(expand),
                                    ),
                                    size(
                                        bounds.size.width + px(expand * 2.0),
                                        bounds.size.height + px(expand * 2.0),
                                    ),
                                );
                                window.paint_quad(quad(
                                    ring_bounds,
                                    Corners::all(px(999.)),
                                    transparent_black(),
                                    Edges::all(px(ring_w)),
                                    pulse_rim.alpha(rim_a),
                                    BorderStyle::Solid,
                                ));
                                let flash_a = (1.0 - pulse_p).powi(2) * 0.24;
                                window.paint_quad(
                                    fill(bounds, pulse_slash.alpha(flash_a))
                                        .corner_radii(Corners::all(px(999.))),
                                );
                            } else {
                                paint_kinetic_click_shockwave(
                                    window,
                                    bounds,
                                    px(2.),
                                    pulse_p,
                                    pulse_slash,
                                    pulse_rim,
                                    pulse_rim,
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
            )
        })
        .child(endfield_icon(self.icon, icon_sz, icon_col))
    }
}

// ============================================================================
// 5. HudTabs — [Q]/[E] keycap segmented rail with elevated active yellow tab
// ============================================================================

/// Descriptor for one tab entry inside [`HudTabs`].
#[derive(Clone, Debug)]
pub struct HudTabItem {
    pub id: SharedString,
    pub label: SharedString,
    pub badge: Option<SharedString>,
}

impl HudTabItem {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            badge: None,
        }
    }

    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }
}

type TabSelectCallback = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Endfield `[Q]` / `[E]` keycap segmented navigation bar where the active tab rises
/// `+3px` out of a recessed trough in luminous protocol yellow with contact shadow & bloom.
#[derive(IntoElement)]
pub struct HudTabs {
    id: ElementId,
    items: Vec<HudTabItem>,
    selected_ix: usize,
    show_keycaps: bool,
    on_select: Option<TabSelectCallback>,
    style: StyleRefinement,
}

impl HudTabs {
    pub fn new(id: impl Into<ElementId>, items: Vec<HudTabItem>, selected_ix: usize) -> Self {
        Self {
            id: id.into(),
            items,
            selected_ix,
            show_keycaps: true,
            on_select: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn show_keycaps(mut self, show: bool) -> Self {
        self.show_keycaps = show;
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl Styled for HudTabs {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudTabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let tier = FxTier::current(cx);
        let count = self.items.len();
        let selected_ix = if count == 0 {
            0
        } else {
            self.selected_ix.min(count - 1)
        };
        let on_select = self.on_select;
        let active_shadows = ef.elevated_plate_shadows();
        let active_bloom = ef.bloom_halo(ef.accent_yellow);
        let well_shadows = ef.recessed_well_shadows();

        let make_keycap = |cap_id: ElementId, key: &'static str, target_ix: Option<usize>| {
            let cb = on_select.clone();
            let mut b = BaseButton::new(cap_id)
                .relative()
                .h(px(24.))
                .w(px(24.))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(ef.bg_control_hover, 0.0),
                    linear_color_stop(ef.bg_panel, 1.0),
                ))
                .border_1()
                .border_color(ef.border_strong)
                .text_color(ef.text_muted)
                .font(fonts.mono_font(FontWeight::BOLD))
                .text_size(px(10.))
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(ef.bg_control_hover).text_color(ef.text_title))
                .active(|s| s.top(px(1.0)).opacity(0.92))
                .child(key);

            if let (Some(idx), Some(handler)) = (target_ix, cb) {
                b = b.on_click(move |_, window, cx| handler(idx, window, cx));
            } else {
                b = b.disabled(true);
            }
            b
        };

        let prev_ix = (count > 1).then(|| (selected_ix + count - 1) % count);
        let next_ix = (count > 1).then(|| (selected_ix + 1) % count);

        let tabs_root_id = self.id.clone();
        let tab_elements: Vec<_> = self
            .items
            .into_iter()
            .enumerate()
            .map(|(ix, item)| {
                let is_active = ix == selected_ix;
                let tab_id = ElementId::NamedChild(tabs_root_id.clone().into(), item.id.clone());
                let spring_id = ElementId::NamedChild(tab_id.clone().into(), "tab-act".into());
                let active_t = ef_spring(
                    spring_id,
                    if is_active { 1.0_f32 } else { 0.0_f32 },
                    snap_spring(),
                    tier,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                let cb = on_select.clone();
                let active_top = ef.accent_high;
                let active_bot = ef.accent_low;
                let active_bar = if ef.is_dark {
                    ef.accent_yellow
                } else {
                    ef.accent_ink
                };
                let idle_top = ef.bg_panel;
                let idle_bot = ef.bg_well;
                let idle_border = ef.border_hairline;
                let catchlight: Hsla = gpui_kit::rgba(0xFFFFFFB3).into();
                let dark_bevel = ef.optical_bevel_dark();

                let mut tab = BaseButton::new(tab_id)
                    .selected(is_active)
                    .accessibility_label(item.label.clone())
                    .relative()
                    // Active tab smoothly rises +3px taller via snap_spring!
                    .h(px(30.0 + 3.0 * active_t))
                    .px(px(14.))
                    .cursor(CursorStyle::PointingHand)
                    .active(|s| s.top(px(1.0)).opacity(0.92))
                    .when(!is_active, |b| b.hover(|s| s.bg(ef.bg_control_hover)));

                if let Some(handler) = cb {
                    tab = tab.on_click(move |_, window, cx| handler(ix, window, cx));
                }

                let tab_active_shadows = active_shadows.clone();
                let tab_active_bloom = active_bloom.clone();
                let tab_well_shadows = well_shadows.clone();

                tab.child(
                    div().absolute().inset_0().child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |_, bounds, window, _| {
                                // Recessed idle trough underneath while transitioning
                                if active_t < 0.99 {
                                    window.paint_quad(fill(
                                        bounds,
                                        linear_gradient(
                                            180.,
                                            linear_color_stop(idle_top, 0.0),
                                            linear_color_stop(idle_bot, 1.0),
                                        ),
                                    ));
                                    window.paint_inset_shadows(
                                        bounds,
                                        Corners::default(),
                                        &tab_well_shadows,
                                    );
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            bounds.origin,
                                            size(bounds.size.width, px(1.)),
                                        ),
                                        idle_border,
                                    ));
                                }

                                // Smoothly animated protocol-yellow active highlight + expanding bottom bar (0 paint_path!)
                                if active_t > 0.01 {
                                    if active_t > 0.35 {
                                        window.paint_drop_shadows(
                                            bounds,
                                            Corners::default(),
                                            &tab_active_shadows,
                                        );
                                        window.paint_drop_shadows(
                                            bounds,
                                            Corners::default(),
                                            &tab_active_bloom,
                                        );
                                    }
                                    window.paint_quad(
                                        fill(
                                            bounds,
                                            linear_gradient(
                                                180.,
                                                linear_color_stop(
                                                    active_top.alpha(active_top.a * active_t),
                                                    0.0,
                                                ),
                                                linear_color_stop(
                                                    active_bot.alpha(active_bot.a * active_t),
                                                    1.0,
                                                ),
                                            ),
                                        )
                                        .corner_radii(Corners {
                                            top_left: px(2.),
                                            top_right: px(2.),
                                            bottom_right: px(0.),
                                            bottom_left: px(0.),
                                        }),
                                    );
                                    paint_chamfer_bevels(
                                        window,
                                        bounds,
                                        catchlight.alpha(catchlight.a * active_t),
                                        dark_bevel.alpha(dark_bevel.a * active_t),
                                    );
                                    paint_corner_l_ticks(
                                        window,
                                        bounds,
                                        5.0,
                                        1.5,
                                        gpui_kit::hsla(0.0, 0.0, 0.07, 0.35 * active_t),
                                        (false, true, false),
                                    );
                                    let bw: f32 = bounds.size.width.into();
                                    let bar_w = (bw * active_t).max(0.0);
                                    if bar_w > 0.5 {
                                        let ox: f32 = bounds.origin.x.into();
                                        let y = bounds.bottom() - px(2.);
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(px(ox + (bw - bar_w) * 0.5), y),
                                                size(px(bar_w), px(2.)),
                                            ),
                                            active_bar,
                                        ));
                                    }
                                }
                            },
                        )
                        .size_full(),
                    ),
                )
                .child(
                    h_flex()
                        .relative()
                        .gap(px(6.))
                        .text_color(if active_t >= 0.5 {
                            ef.plate_ink
                        } else {
                            ef.text_muted
                        })
                        .child(
                            div()
                                .font(fonts.sans_font(if is_active {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::MEDIUM
                                }))
                                .text_size(px(12.))
                                .child(item.label),
                        )
                        .when_some(item.badge, |row, badge| {
                            row.child(
                                div()
                                    .font(fonts.mono_font(FontWeight::BOLD))
                                    .text_size(px(10.))
                                    .px(px(4.))
                                    .py(px(1.))
                                    .bg(if is_active {
                                        ef.plate_ink.alpha(0.14)
                                    } else {
                                        ef.bg_control
                                    })
                                    .child(badge),
                            )
                        }),
                )
            })
            .collect();

        h_flex()
            .items_end()
            .gap(px(6.))
            .border_b_1()
            .border_color(ef.border_hairline)
            .refine_style(&self.style)
            .when(self.show_keycaps, |row| {
                row.child(div().pb(px(4.)).child(make_keycap(
                    ElementId::NamedChild(self.id.clone().into(), "key-q".into()),
                    "Q",
                    prev_ix,
                )))
            })
            .child(h_flex().items_end().gap(px(4.)).children(tab_elements))
            .when(self.show_keycaps, |row| {
                row.child(div().pb(px(4.)).child(make_keycap(
                    ElementId::NamedChild(self.id.into(), "key-e".into()),
                    "E",
                    next_ix,
                )))
            })
    }
}

// ============================================================================
// 6. CeramicPlate — Floating multi-layer ceramic slab with offset underplate
// ============================================================================

/// Warm-mineral ceramic alabaster floating plate (`#E4E5E0 → #D3D4CF → #C6C7C2`)
/// elevated with layered floating drop shadow, offset depth underplate (`+3px, +4px`),
/// `1px` bright top/left specular catchlights, bottom-right dark bevel, `#2A2A2A`→`#E9CF12`
/// left structural notch, `ENDFIELD` micro-tag, and selective active yellow lock bloom.
#[derive(IntoElement)]
pub struct CeramicPlate {
    id: Option<ElementId>,
    active: bool,
    cut: Pixels,
    depth_offset: Point<Pixels>,
    micro_tag: Option<SharedString>,
    on_click: Option<ClickCallback>,
    children: SmallVec<[AnyElement; 4]>,
    style: StyleRefinement,
}

impl Default for CeramicPlate {
    fn default() -> Self {
        Self::new()
    }
}

impl CeramicPlate {
    pub fn new() -> Self {
        Self {
            id: None,
            active: false,
            cut: px(12.),
            depth_offset: point(px(3.), px(4.)),
            micro_tag: None,
            on_click: None,
            children: SmallVec::new(),
            style: StyleRefinement::default(),
        }
    }

    /// Assigns an interactive [`ElementId`] enabling tactile press depression and click sheen.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Attaches a click handler (requires `.id(...)` or creates a click-flash reaction).
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// Engages the active yellow lock rim, selective luminous bloom halo, and yellow notch (`#E9CF12`).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Sets top-right 45° chamfer cut (default `12px`).
    pub fn cut(mut self, cut: Pixels) -> Self {
        self.cut = cut;
        self
    }

    /// Custom `(dx, dy)` offset for the floating translucent underplate (default `(+3px, +4px)`).
    pub fn depth_offset(mut self, dx: Pixels, dy: Pixels) -> Self {
        self.depth_offset = point(dx, dy);
        self
    }

    /// Replaces or hides (`None`) the corner `ENDFIELD` micro-tag.
    pub fn micro_tag(mut self, tag: Option<impl Into<SharedString>>) -> Self {
        self.micro_tag = tag.map(Into::into);
        self
    }
}

impl Styled for CeramicPlate {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for CeramicPlate {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for CeramicPlate {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let tier = FxTier::current(cx);
        let active = self.active;
        let cut = self.cut;
        let depth_offset = self.depth_offset;

        let top_col = ef.plate_high;
        let mid_top = ef.plate_light_top;
        let bot_col = ef.plate_low;
        let highlight = ef.plate_highlight;
        let dark_bevel = ef.optical_bevel_dark();
        let underplate_col = ef.holo_underplate();
        let underplate_rim = ef.border_hairline;
        let shadows = ef.elevated_plate_shadows();
        let active_bloom = active.then(|| ef.bloom_halo(ef.accent_yellow));

        let notch_col = if active { ef.accent_low } else { ef.plate_notch };
        let rim_col = if active {
            if ef.is_dark {
                ef.accent_yellow
            } else {
                ef.accent_ink
            }
        } else {
            ef.plate_bracket.alpha(0.60)
        };
        let rim_w = if active { px(1.5) } else { px(1.) };

        let has_accent_cut = f32::from(cut) > 0.5;
        let plate_corners = Corners::all(px(2.));
        let bg_canvas = div().absolute().inset_0().child(
            canvas(
                |bounds, _, _| bounds,
                move |_, bounds, window, _| {
                    // 1. Floating drop shadow + selective active yellow bloom
                    window.paint_drop_shadows(bounds, plate_corners, &shadows);
                    if let Some(bloom) = active_bloom {
                        window.paint_drop_shadows(bounds, plate_corners, &bloom);
                    }

                    // 2. Offset translucent smoked-glass depth underplate (single instanced quad!)
                    let under = offset_bounds(bounds, depth_offset.x, depth_offset.y);
                    window.paint_quad(quad(
                        under,
                        plate_corners,
                        underplate_col,
                        Edges::all(px(1.)),
                        underplate_rim,
                        BorderStyle::Solid,
                    ));

                    // 3. Multi-stop warm-mineral metallic-ceramic fill + outer hairline/active yellow lock rim
                    window.paint_quad(quad(
                        bounds,
                        plate_corners,
                        linear_gradient(
                            180.,
                            linear_color_stop(top_col, 0.0),
                            linear_color_stop(bot_col, 1.0),
                        ),
                        Edges::all(rim_w),
                        rim_col,
                        BorderStyle::Solid,
                    ));
                    // Subtle upper porcelain sheen wash for 3-stop mineral metallic depth
                    let sheen_h: f32 = bounds.size.height.into();
                    if sheen_h > 8.0 {
                        let upper_bounds = Bounds::new(
                            bounds.origin,
                            size(bounds.size.width, px((sheen_h * 0.45).round())),
                        );
                        window.paint_quad(
                            fill(
                                upper_bounds,
                                linear_gradient(
                                    180.,
                                    linear_color_stop(mid_top.alpha(0.55), 0.0),
                                    linear_color_stop(mid_top.alpha(0.0), 1.0),
                                ),
                            )
                            .corner_radii(Corners {
                                top_left: px(2.),
                                top_right: px(2.),
                                bottom_right: px(0.),
                                bottom_left: px(0.),
                            }),
                        );
                    }

                    // 4. Specular 1px top/left catchlight + dark bottom bevel + architectural corner L-tick
                    paint_chamfer_bevels(window, bounds, highlight, dark_bevel);
                    if has_accent_cut {
                        paint_corner_l_ticks(
                            window,
                            bounds,
                            7.0,
                            1.5,
                            rim_col.alpha((rim_col.a * 1.25).min(0.92)),
                            (false, true, true),
                        );
                    }

                    // 5. Left structural notch (#2A2A2A idle -> #E9CF12 active)
                    let h: f32 = bounds.size.height.into();
                    if h > 10.0 {
                        let notch_h = (h * 0.42).clamp(12.0, 28.0);
                        let notch_y = bounds.origin.y + px(((h - notch_h) * 0.5).round());
                        let notch_bounds = Bounds::new(
                            point(bounds.origin.x, notch_y),
                            size(px(3.), px(notch_h)),
                        );
                        if active {
                            let notch_glow = [BoxShadow::new(
                                px(0.),
                                px(0.),
                                notch_col.alpha(0.55),
                            )
                            .blur_radius(px(5.))];
                            window.paint_drop_shadows(
                                notch_bounds,
                                Corners::default(),
                                &notch_glow,
                            );
                        }
                        window.paint_quad(fill(notch_bounds, notch_col));
                    }
                },
            )
            .size_full(),
        );

        let micro_tag_el = self.micro_tag.map(|tag| {
            div()
                .absolute()
                .right(px(8.))
                .bottom(px(4.))
                .font(fonts.mono_font(FontWeight::BOLD))
                .text_size(px(8.))
                .text_color(ef.plate_sublabel.alpha(0.65))
                .child(tag)
        });
        let content = v_flex().relative().size_full().children(self.children);

        if let Some(plate_id) = self.id {
            let sheen_id = ElementId::NamedChild(plate_id.clone().into(), "ef-plate-sheen".into());
            let click_pulse = ef_click_pulse_state(plate_id.clone(), window, cx);
            let sheen_p = click_pulse.sample(sheen_id, 280, tier, window, cx);
            let on_click = self.on_click;
            let pulse_click = click_pulse;
            let accent = ef.accent_yellow;

            div()
                .id(plate_id)
                .relative()
                .pl(px(14.))
                .pr(px(14.))
                .py(px(10.))
                .font(fonts.sans_font(FontWeight::NORMAL))
                .text_color(ef.plate_ink)
                .cursor(CursorStyle::PointingHand)
                .active(|s| s.top(px(1.5)).opacity(0.92))
                .on_click(move |ev, window, cx| {
                    pulse_click.trigger(window, cx);
                    if let Some(ref cb) = on_click {
                        cb(ev, window, cx);
                    }
                })
                .refine_style(&self.style)
                .child(bg_canvas)
                .when(sheen_p > 0.0, |this| {
                    this.child(
                        div().absolute().inset_0().overflow_hidden().child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |_, bounds, window, _| {
                                    let bw: f32 = bounds.size.width.into();
                                    let flash_a = (1.0 - sheen_p).powi(2) * 0.24;
                                    let sheen_a =
                                        (sheen_p * std::f32::consts::PI).sin().max(0.0) * 0.44;
                                    if flash_a > 0.005 {
                                        window.paint_quad(
                                            fill(bounds, accent.alpha(flash_a))
                                                .corner_radii(plate_corners),
                                        );
                                    }
                                    if sheen_a > 0.005 {
                                        paint_diagonal_slash_band(
                                            window,
                                            bounds,
                                            px(2.),
                                            sheen_p,
                                            (bw * 0.28).clamp(26.0, 96.0),
                                            gpui_kit::hsla(0.0, 0.0, 1.0, sheen_a),
                                        );
                                    }
                                },
                            )
                            .size_full(),
                        ),
                    )
                })
                .when_some(micro_tag_el, |this, tag| this.child(tag))
                .child(content)
                .into_any_element()
        } else {
            div()
                .relative()
                .pl(px(14.))
                .pr(px(14.))
                .py(px(10.))
                .font(fonts.sans_font(FontWeight::NORMAL))
                .text_color(ef.plate_ink)
                .refine_style(&self.style)
                .child(bg_canvas)
                .when_some(micro_tag_el, |this, tag| this.child(tag))
                .child(content)
                .into_any_element()
        }
    }
}

// ============================================================================
// 7. HologramPanel — Multi-layer floating smoked-glass holographic plane
// ============================================================================

/// Authentic *Arknights: Endfield* floating holographic display panel:
/// - Layered ambient + contact drop shadows & selective luminous bloom halo
/// - Offset depth-separated translucent smoked-glass underplate (`+4px, +5px`)
/// - Chamfered translucent glass plane with vertical optical gradient
/// - Recessed inner dark optical well (`paint_inset_shadows`) with sparse micro-dot mesh
/// - Diagonal specular glass reflection strip (`diagonal_glass_sheen_path`)
/// - Bright `1px` top/left optical rim catchlights + 4-corner calibration brackets (`l_bracket_paths`)
/// - Optional floating header rail (`title`, `code`, optical status indicator)
#[derive(IntoElement)]
pub struct HologramPanel {
    title: Option<SharedString>,
    code: Option<SharedString>,
    cut: Pixels,
    depth_offset: Point<Pixels>,
    accent: Option<Hsla>,
    glow: Option<Hsla>,
    show_mesh: bool,
    show_sheen: bool,
    children: SmallVec<[AnyElement; 4]>,
    style: StyleRefinement,
}

impl Default for HologramPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl HologramPanel {
    pub fn new() -> Self {
        Self {
            title: None,
            code: None,
            cut: px(14.),
            depth_offset: point(px(4.), px(5.)),
            accent: None,
            glow: None,
            show_mesh: false,
            show_sheen: true,
            children: SmallVec::new(),
            style: StyleRefinement::default(),
        }
    }

    /// Optional holographic header title + technical module code (e.g. `"CORE TELEMETRY"`, `"HOLO-01"`).
    pub fn header(
        mut self,
        title: impl Into<SharedString>,
        code: impl Into<SharedString>,
    ) -> Self {
        self.title = Some(title.into());
        self.code = Some(code.into());
        self
    }

    /// Sets top-right 45° chamfer cut (default `14px`).
    pub fn cut(mut self, cut: Pixels) -> Self {
        self.cut = cut;
        self
    }

    /// Sets `(dx, dy)` separation of the translucent glass underplate (default `(+4px, +5px)`).
    pub fn depth_offset(mut self, dx: Pixels, dy: Pixels) -> Self {
        self.depth_offset = point(dx, dy);
        self
    }

    /// Tints the 4-corner calibration brackets and luminous hairline accent.
    pub fn accent(mut self, color: Hsla) -> Self {
        self.accent = Some(color);
        self
    }

    /// Enables a selective luminous optical bloom halo around the holographic plane.
    pub fn glow(mut self, color: Hsla) -> Self {
        self.glow = Some(color);
        self
    }

    /// Toggles the recessed optical micro-dot matrix backplane (default `false`).
    pub fn show_mesh(mut self, show: bool) -> Self {
        self.show_mesh = show;
        self
    }

    /// Toggles the diagonal specular glass sheen highlight strip (default `true`).
    pub fn show_sheen(mut self, show: bool) -> Self {
        self.show_sheen = show;
        self
    }
}

impl Styled for HologramPanel {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for HologramPanel {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for HologramPanel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);

        let cut = self.cut;
        let depth = self.depth_offset;
        let accent = self.accent.unwrap_or(ef.accent_ink);
        let glass_top = ef.holo_glass_top();
        let glass_bot = ef.holo_glass_bot();
        let underplate = ef.holo_underplate();
        let catchlight = ef.optical_catchlight();
        let dark_bevel = ef.optical_bevel_dark();
        let sheen_col = ef.holo_glass_sheen();
        let rim_col = if ef.is_dark {
            accent.alpha(0.32)
        } else {
            ef.border_strong
        };
        let well_bg = if ef.is_dark {
            ef.bg_well.alpha(0.55)
        } else {
            ef.bg_well.alpha(0.38)
        };
        let mesh_dot = ef.grid_cross.alpha(if ef.is_dark { 0.14 } else { 0.12 });
        let floating = ef.floating_shadows();
        let well_shadows = ef.recessed_well_shadows();
        let bloom = self.glow.map(|col| ef.bloom_halo(col));
        let show_mesh = self.show_mesh;
        let show_sheen = self.show_sheen;
        let has_header = self.title.is_some() || self.code.is_some();

        div()
            .relative()
            .p(px(14.))
            .font(fonts.sans_font(FontWeight::NORMAL))
            .text_color(ef.text_body)
            .refine_style(&self.style)
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, _| {
                            let w: f32 = bounds.size.width.into();
                            let h: f32 = bounds.size.height.into();
                            if !w.is_finite() || !h.is_finite() || w <= 8.0 || h <= 8.0 {
                                return;
                            }
                            let panel_corners = Corners::all(px(2.));
                            let has_accent_cut = f32::from(cut) > 0.5;

                            // 1. Multi-layer floating ambient + contact drop shadow + selective bloom
                            window.paint_drop_shadows(bounds, panel_corners, &floating);
                            if let Some(halo) = bloom {
                                window.paint_drop_shadows(bounds, panel_corners, &halo);
                            }

                            // 2. Depth-separated translucent smoked-glass underplate (single instanced quad!)
                            let under = offset_bounds(bounds, depth.x, depth.y);
                            window.paint_quad(quad(
                                under,
                                panel_corners,
                                underplate,
                                Edges::all(px(1.)),
                                rim_col.alpha(0.45),
                                BorderStyle::Solid,
                            ));

                            // 3. Primary translucent smoked holographic glass body + crisp 1px rim
                            window.paint_quad(quad(
                                bounds,
                                panel_corners,
                                linear_gradient(
                                    180.,
                                    linear_color_stop(glass_top, 0.0),
                                    linear_color_stop(glass_bot, 1.0),
                                ),
                                Edges::all(px(1.)),
                                rim_col,
                                BorderStyle::Solid,
                            ));

                            // 4. Recessed inner optical well + subtle dot matrix backplane
                            let inset_pad = 5.0_f32;
                            if w > inset_pad * 2.0 + 4.0 && h > inset_pad * 2.0 + 4.0 {
                                let well = Bounds::new(
                                    point(
                                        bounds.origin.x + px(inset_pad),
                                        bounds.origin.y + px(inset_pad),
                                    ),
                                    size(px(w - inset_pad * 2.0), px(h - inset_pad * 2.0)),
                                );
                                window.paint_quad(fill(well, well_bg));
                                window.paint_inset_shadows(well, Corners::default(), &well_shadows);

                                if show_mesh {
                                    let ox: f32 = well.origin.x.into();
                                    let oy: f32 = well.origin.y.into();
                                    let ww: f32 = well.size.width.into();
                                    let wh: f32 = well.size.height.into();
                                    let step = 36.0_f32;
                                    let cols = ((ww / step).floor() as usize).min(24);
                                    let rows = ((wh / step).floor() as usize).min(18);
                                    for r in 1..rows {
                                        let y = oy + r as f32 * step;
                                        for c in 1..cols {
                                            let x = ox + c as f32 * step;
                                            window.paint_quad(fill(
                                                Bounds::new(
                                                    point(px(x), px(y)),
                                                    size(px(1.5), px(1.5)),
                                                ),
                                                mesh_dot,
                                            ));
                                        }
                                    }
                                }
                            }

                            // 5. Angled linear-gradient holographic glass sheen (0 paint_path!)
                            if show_sheen {
                                let sheen_clear = sheen_col.alpha(0.0);
                                window.paint_quad(
                                    fill(
                                        bounds,
                                        linear_gradient(
                                            118.,
                                            linear_color_stop(sheen_col, 0.0),
                                            linear_color_stop(sheen_clear, 0.42),
                                        ),
                                    )
                                    .corner_radii(panel_corners),
                                );
                            }

                            // 6. Clean architectural 1px bevel + subtle Endfield top accent stripe & corner L-ticks
                            paint_chamfer_bevels(window, bounds, catchlight, dark_bevel);
                            window.paint_quad(fill(
                                Bounds::new(
                                    bounds.origin,
                                    size(px((w * 0.22).clamp(24.0, 96.0)), px(2.)),
                                ),
                                accent.alpha(0.68),
                            ));
                            if has_accent_cut {
                                paint_corner_l_ticks(
                                    window,
                                    bounds,
                                    8.0,
                                    1.5,
                                    accent.alpha(0.55),
                                    (false, true, true),
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
            )
            .child(
                v_flex()
                    .relative()
                    .size_full()
                    .gap(px(10.))
                    .when(has_header, |col| {
                        col.child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .pb(px(6.))
                                .border_b_1()
                                .border_color(ef.border_hairline)
                                .child(
                                    h_flex()
                                        .gap(px(8.))
                                        .child(div().w(px(6.)).h(px(6.)).bg(accent))
                                        .when_some(self.title, |row, title| {
                                            row.child(
                                                div()
                                                    .font(fonts.sans_font(FontWeight::BOLD))
                                                    .text_size(px(13.))
                                                    .text_color(ef.text_title)
                                                    .child(title),
                                            )
                                        }),
                                )
                                .when_some(self.code, |row, code| {
                                    row.child(
                                        div()
                                            .font(fonts.mono_font(FontWeight::BOLD))
                                            .text_size(px(10.))
                                            .text_color(accent)
                                            .child(code),
                                    )
                                }),
                        )
                    })
                    .children(self.children),
            )
    }
}

// ============================================================================
// 8. HudStatPlate — Sculpted recessed optical instrument bay + L-bracket
// ============================================================================

/// Recessed Endfield optical instrument bay featuring a dark inner-beveled well
/// (`paint_inset_shadows`), vertical metallic-obsidian gradient, bright `1px` top catchlight,
/// `8×8px` `2px`-thick top-left L-bracket, tabular monospace readout (`tnum`), unit,
/// uppercase label, and optional luminous semantic status bar.
#[derive(IntoElement)]
pub struct HudStatPlate {
    label: SharedString,
    value: SharedString,
    unit: Option<SharedString>,
    sublabel: Option<SharedString>,
    accent: Option<Hsla>,
    bar_fraction: Option<f32>,
    bar_color: Option<Hsla>,
    style: StyleRefinement,
}

impl HudStatPlate {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            unit: None,
            sublabel: None,
            accent: None,
            bar_fraction: None,
            bar_color: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    pub fn sublabel(mut self, sublabel: impl Into<SharedString>) -> Self {
        self.sublabel = Some(sublabel.into());
        self
    }

    /// Tints the top-left L-bracket and unit accent color.
    pub fn accent(mut self, color: Hsla) -> Self {
        self.accent = Some(color);
        self
    }

    /// Adds a recessed `3px` semantic status bar (`0.0..=1.0`) with luminous tip.
    pub fn status_bar(mut self, fraction: f32, color: Hsla) -> Self {
        self.bar_fraction = Some(if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        });
        self.bar_color = Some(color);
        self
    }
}

impl Styled for HudStatPlate {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudStatPlate {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let bracket_color = self.accent.unwrap_or(ef.accent_ink);
        let well_top = ef.bg_well;
        let well_bot = ef.bg_well_bottom;
        let well_shadows = ef.recessed_well_shadows();
        let drop_shadow = [BoxShadow::new(
            px(0.),
            px(2.),
            if ef.is_dark {
                gpui_kit::rgba(0x00000066).into()
            } else {
                gpui_kit::rgba(0x12121214).into()
            },
        )
        .blur_radius(px(5.))];
        let border_col = ef.border_hairline;
        let catchlight = ef.optical_catchlight().alpha(if ef.is_dark { 0.18 } else { 0.70 });

        div()
            .relative()
            .px(px(12.))
            .py(px(10.))
            .refine_style(&self.style)
            // Clean architectural recessed telemetry well (no L-bracket or micro-dot stickers)
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, _| {
                            let plate_corners = Corners::all(px(2.));
                            window.paint_drop_shadows(bounds, plate_corners, &drop_shadow);
                            window.paint_quad(quad(
                                bounds,
                                plate_corners,
                                linear_gradient(
                                    180.,
                                    linear_color_stop(well_top, 0.0),
                                    linear_color_stop(well_bot, 1.0),
                                ),
                                Edges::all(px(1.)),
                                border_col,
                                BorderStyle::Solid,
                            ));
                            window.paint_inset_shadows(bounds, plate_corners, &well_shadows);

                            // Crisp top rim catchlight + top-left Endfield optical L-bracket tick
                            window.paint_quad(fill(
                                Bounds::new(bounds.origin, size(bounds.size.width, px(1.))),
                                catchlight,
                            ));
                            paint_corner_l_ticks(
                                window,
                                bounds,
                                8.0,
                                2.0,
                                bracket_color,
                                (true, false, false),
                            );
                        },
                    )
                    .size_full(),
                ),
            )
            .child(
                v_flex()
                    .relative()
                    .gap(px(4.))
                    .child(
                        div()
                            .font(fonts.mono_font(FontWeight::SEMIBOLD))
                            .text_size(px(10.))
                            .text_color(ef.text_muted)
                            .child(self.label),
                    )
                    .child(
                        h_flex()
                            .items_baseline()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font(fonts.mono_font(FontWeight::BOLD))
                                    .text_size(px(20.))
                                    .line_height(relative(1.05))
                                    .text_color(ef.text_title)
                                    .child(self.value),
                            )
                            .when_some(self.unit, |row, unit| {
                                row.child(
                                    div()
                                        .font(fonts.mono_font(FontWeight::BOLD))
                                        .text_size(px(11.))
                                        .text_color(bracket_color)
                                        .child(unit),
                                )
                            }),
                    )
                    .when_some(self.sublabel, |col, sub| {
                        col.child(
                            div()
                                .font(fonts.mono_font(FontWeight::NORMAL))
                                .text_size(px(10.))
                                .text_color(ef.text_muted)
                                .child(sub),
                        )
                    })
                    .when_some(self.bar_fraction, |col, frac| {
                        let fill_col = self.bar_color.unwrap_or(bracket_color);
                        let trough_col = ef.bg_field;
                        let tip_bloom = ef.bloom_halo(fill_col);
                        col.child(
                            div().mt(px(4.)).w_full().h(px(3.)).child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |_, bounds, window, _| {
                                        window.paint_quad(fill(bounds, trough_col));
                                        let w: f32 = bounds.size.width.into();
                                        let fill_w = (w * frac).clamp(0.0, w);
                                        if fill_w > 0.5 {
                                            let bar = Bounds::new(
                                                bounds.origin,
                                                size(px(fill_w), bounds.size.height),
                                            );
                                            window.paint_drop_shadows(
                                                bar,
                                                Corners::default(),
                                                &tip_bloom,
                                            );
                                            window.paint_quad(fill(bar, fill_col));
                                        }
                                    },
                                )
                                .size_full(),
                            ),
                        )
                    }),
            )
    }
}

// ============================================================================
// 11. HudBigNumeral — Dramatic 68–84px tabular hero numeral + 0.28x unit
// ============================================================================

/// High-contrast sculptural hero telemetry numeral (`68–84px` tabular figures)
/// paired with a top-aligned `0.28×` accent unit and optional micro-caption.
#[derive(IntoElement)]
pub struct HudBigNumeral {
    value: SharedString,
    unit: SharedString,
    caption: Option<SharedString>,
    size: Pixels,
    weight: FontWeight,
    value_color: Option<Hsla>,
    unit_color: Option<Hsla>,
    style: StyleRefinement,
}

impl HudBigNumeral {
    pub fn new(value: impl Into<SharedString>, unit: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            unit: unit.into(),
            caption: None,
            size: px(68.),
            weight: FontWeight::BLACK,
            value_color: None,
            unit_color: None,
            style: StyleRefinement::default(),
        }
    }

    /// Sets numeral font size (clamped to `36..=96px`, default `68px`).
    pub fn size(mut self, size: Pixels) -> Self {
        let s: f32 = size.into();
        if s.is_finite() {
            self.size = px(s.clamp(36.0, 96.0));
        }
        self
    }

    /// Overrides numeral [`FontWeight`] (default `FontWeight::BLACK`).
    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    /// Uses sculptural `HarmonyOS Sans Black` (`FontWeight::BLACK`).
    pub fn black(mut self) -> Self {
        self.weight = FontWeight::BLACK;
        self
    }

    /// Uses ultra-refined `HarmonyOS Sans Light` (`FontWeight::LIGHT`).
    pub fn light(mut self) -> Self {
        self.weight = FontWeight::LIGHT;
        self
    }

    pub fn caption(mut self, caption: impl Into<SharedString>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    pub fn value_color(mut self, color: Hsla) -> Self {
        self.value_color = Some(color);
        self
    }

    pub fn unit_color(mut self, color: Hsla) -> Self {
        self.unit_color = Some(color);
        self
    }
}

impl Styled for HudBigNumeral {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudBigNumeral {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let vcol = self.value_color.unwrap_or(ef.text_title);
        let ucol = self.unit_color.unwrap_or(ef.accent_ink);
        let size_px: f32 = self.size.into();
        let unit_px = (size_px * 0.28).clamp(11.0, 24.0);
        let unit_top_pad = (size_px * 0.08).round();

        v_flex()
            .gap(px(2.))
            .refine_style(&self.style)
            .child(
                h_flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div()
                            .font(fonts.numeral_font(self.weight))
                            .text_size(self.size)
                            .line_height(relative(0.88))
                            .text_color(vcol)
                            .child(self.value),
                    )
                    .child(
                        div()
                            .pt(px(unit_top_pad))
                            .font(fonts.sans_font(FontWeight::MEDIUM))
                            .text_size(px(unit_px))
                            .line_height(relative(1.0))
                            .text_color(ucol)
                            .child(self.unit),
                    ),
            )
            .when_some(self.caption, |col, cap| {
                col.child(
                    div()
                        .font(fonts.numeral_font(FontWeight::NORMAL))
                        .text_size(px(10.5))
                        .text_color(ef.text_muted)
                        .child(cap),
                )
            })
    }
}

// ============================================================================
// 11b. EndfieldMicroTag — Crisp 7px dark micro label + 44×7 /// hatch tail
// ============================================================================

/// Minimal industrial micro-tag: crisp dark `[COREPILOT]` label paired with
/// a `44×7px` `-45°` diagonal hatch tail (`///`).
#[derive(IntoElement)]
pub struct EndfieldMicroTag {
    label: SharedString,
    inverted: bool,
    hatch_width: Pixels,
    style: StyleRefinement,
}

impl Default for EndfieldMicroTag {
    fn default() -> Self {
        Self::new("COREPILOT")
    }
}

impl EndfieldMicroTag {
    pub fn new(label: impl Into<SharedString>) -> Self {
        let raw: SharedString = label.into();
        let clean = if raw.trim().is_empty() || raw.eq_ignore_ascii_case("ENDFIELD") {
            SharedString::new_static("COREPILOT")
        } else {
            raw
        };
        Self {
            label: clean,
            inverted: false,
            hatch_width: px(44.),
            style: StyleRefinement::default(),
        }
    }

    /// Switches to the light-plate inverted polarity (`#E9E9E9` block with `#111111` ink).
    pub fn inverted(mut self, inverted: bool) -> Self {
        self.inverted = inverted;
        self
    }

    /// Overrides the trailing diagonal hatch tail width (default `44px`).
    pub fn hatch_width(mut self, width: Pixels) -> Self {
        let w: f32 = width.into();
        if w.is_finite() {
            self.hatch_width = px(w.clamp(0.0, 240.0));
        }
        self
    }
}

impl Styled for EndfieldMicroTag {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for EndfieldMicroTag {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);

        let (tag_bg, tag_fg): (Hsla, Hsla) = if self.inverted {
            (gpui_kit::rgb(0xE9E9E9).into(), gpui_kit::rgb(0x111111).into())
        } else {
            (gpui_kit::rgb(0x161616).into(), gpui_kit::rgb(0xE9E9E9).into())
        };
        let hatch_col: Hsla = if self.inverted {
            gpui_kit::rgba(0x12121275).into()
        } else if ef.is_dark {
            gpui_kit::rgba(0xFFFFFF45).into()
        } else {
            gpui_kit::rgba(0x1212126B).into()
        };
        let hatch_w: f32 = self.hatch_width.into();

        h_flex()
            .items_center()
            .gap(px(0.))
            .flex_none()
            .refine_style(&self.style)
            .child(
                div()
                    .h(px(11.))
                    .px(px(4.))
                    .bg(tag_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font(fonts.sans_font(FontWeight::BOLD))
                    .text_size(px(7.))
                    .line_height(relative(1.0))
                    .text_color(tag_fg)
                    .child(self.label),
            )
            .when(hatch_w > 0.5, |row| {
                row.child(
                    div().w(self.hatch_width).h(px(7.)).flex_none().child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |_, bounds, window, _| {
                                let ox: f32 = bounds.origin.x.into();
                                let oy: f32 = bounds.origin.y.into();
                                let bw: f32 = bounds.size.width.into();
                                let bh: f32 = bounds.size.height.into();
                                if !(ox.is_finite()
                                    && oy.is_finite()
                                    && bw.is_finite()
                                    && bh.is_finite())
                                    || bw <= 1.0
                                    || bh <= 1.0
                                {
                                    return;
                                }
                                let step = 3.5_f32;
                                let bar_w = 1.4_f32;
                                let count = ((bw / step).floor() as usize).min(64);
                                for i in 0..count {
                                    let x = ox + i as f32 * step;
                                    // Crisp stepped tactical micro-hash bars (0 paint_path!)
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(x), px(oy)), size(px(bar_w), px(bh))),
                                        linear_gradient(
                                            135.,
                                            linear_color_stop(hatch_col, 0.0),
                                            linear_color_stop(
                                                hatch_col.alpha(hatch_col.a * 0.55),
                                                1.0,
                                            ),
                                        ),
                                    ));
                                }
                            },
                        )
                        .size_full(),
                    ),
                )
            })
    }
}

// ============================================================================
// 12. HudHazardBanner & HudHazardTag — Industrial #F97501/#111111 stripes + ▲ icon
// ============================================================================

fn hazard_triangle_canvas(color: Hsla, size_px: f32) -> impl IntoElement {
    // Cached 64×64 SDF AlphaMask triangle icon (`window.paint_image`, 0 paint_path / 0 MSAA)
    endfield_icon(EndfieldIcon::Warn, size_px, color)
}

/// Paints repeating industrial caution hazard chevron blocks inside a vertical strip
/// using pure GPU-instanced `paint_quad`s — **0 `paint_path`, 0 MSAA**.
fn paint_quad_hazard_stripes(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    stripe_color: Hsla,
    bar_h: f32,
    gap_h: f32,
) {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let bw: f32 = bounds.size.width.into();
    let bh: f32 = bounds.size.height.into();
    if !(ox.is_finite() && oy.is_finite() && bw.is_finite() && bh.is_finite())
        || bw <= 1.0
        || bh <= 1.0
    {
        return;
    }
    let pitch = (bar_h + gap_h).max(2.0);
    let half_w = (bw * 0.5).max(1.0);
    let rows = ((bh / pitch).ceil() as usize + 1).min(48);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for r in 0..rows {
            let y_left = oy + r as f32 * pitch;
            let y_right = y_left + pitch * 0.45;
            window.paint_quad(fill(
                Bounds::new(point(px(ox), px(y_left)), size(px(half_w), px(bar_h))),
                stripe_color,
            ));
            window.paint_quad(fill(
                Bounds::new(
                    point(px(ox + half_w), px(y_right)),
                    size(px((bw - half_w).max(1.0)), px(bar_h)),
                ),
                stripe_color.alpha(stripe_color.a * 0.88),
            ));
        }
    });
}

/// Full-width Endfield caution banner with floating ambient shadow, `-45°` `#F97501` / `#111111`
/// hazard stripes, filled warning triangle icon, luminous top catchlight, bold title,
/// optional detail copy, and optional action slot.
#[derive(IntoElement)]
pub struct HudHazardBanner {
    title: SharedString,
    detail: Option<SharedString>,
    action: Option<AnyElement>,
    style: StyleRefinement,
}

impl HudHazardBanner {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            detail: None,
            action: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.action = Some(element.into_any_element());
        self
    }
}

impl Styled for HudHazardBanner {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudHazardBanner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let orange = ef.hazard_orange;
        let dark_stripe: Hsla = gpui_kit::rgb(0x111111).into();
        let bg_top = if ef.is_dark {
            orange.alpha(0.16)
        } else {
            orange.alpha(0.15)
        };
        let bg_bot = orange.alpha(0.06);
        let shadows = ef.elevated_plate_shadows();

        let stripe_band = move || {
            div().w(px(14.)).h_full().flex_none().bg(dark_stripe).child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, _| {
                        paint_quad_hazard_stripes(window, bounds, orange, 5.0, 5.0);
                    },
                )
                .size_full(),
            )
        };

        h_flex()
            .items_stretch()
            .w_full()
            .bg(linear_gradient(
                180.,
                linear_color_stop(bg_top, 0.0),
                linear_color_stop(bg_bot, 1.0),
            ))
            .border_1()
            .border_color(orange.alpha(0.70))
            .shadow(shadows.to_vec())
            .refine_style(&self.style)
            .child(stripe_band())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .min_w_0()
                            .child(hazard_triangle_canvas(orange, 14.0))
                            .child(
                                v_flex()
                                    .gap(px(2.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font(fonts.sans_font(FontWeight::BOLD))
                                            .text_size(px(12.))
                                            .text_color(if ef.is_dark {
                                                orange
                                            } else {
                                                ef.text_title
                                            })
                                            .child(self.title),
                                    )
                                    .when_some(self.detail, |col, detail| {
                                        col.child(
                                            div()
                                                .font(fonts.sans_font(FontWeight::NORMAL))
                                                .text_size(px(11.))
                                                .text_color(ef.text_body)
                                                .child(detail),
                                        )
                                    }),
                            ),
                    )
                    .when_some(self.action, |row, act| row.child(act)),
            )
            .child(stripe_band())
    }
}

/// Compact inline Endfield hazard badge with `-45°` stripe lead + `▲` triangle icon.
#[derive(IntoElement)]
pub struct HudHazardTag {
    label: SharedString,
    critical: bool,
    style: StyleRefinement,
}

impl HudHazardTag {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            critical: false,
            style: StyleRefinement::default(),
        }
    }

    /// Switches from hazard orange (`#F97501`) to critical crimson (`#E5383B`).
    pub fn critical(mut self, critical: bool) -> Self {
        self.critical = critical;
        self
    }
}

impl Styled for HudHazardTag {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudHazardTag {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let accent = if self.critical {
            ef.tel_danger
        } else {
            ef.hazard_orange
        };
        let dark_stripe: Hsla = gpui_kit::rgb(0x111111).into();

        h_flex()
            .items_stretch()
            .h(px(20.))
            .bg(accent.alpha(0.14))
            .border_1()
            .border_color(accent.alpha(0.70))
            .refine_style(&self.style)
            .child(
                div().w(px(8.)).h_full().flex_none().bg(dark_stripe).child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, _| {
                            paint_quad_hazard_stripes(window, bounds, accent, 3.0, 3.0);
                        },
                    )
                    .size_full(),
                ),
            )
            .child(
                h_flex()
                    .gap(px(5.))
                    .px(px(6.))
                    .child(hazard_triangle_canvas(accent, 9.0))
                    .child(
                        div()
                            .font(fonts.mono_font(FontWeight::BOLD))
                            .text_size(px(10.))
                            .text_color(if ef.is_dark { accent } else { ef.text_title })
                            .child(self.label),
                    ),
            )
    }
}

// ============================================================================
// 13. HudCells — 20–40-cell segmented industrial capacity/load bar
// ============================================================================

/// Segmented industrial load/capacity bar (`20–40` crisp cells painted in one GPU `canvas`
/// via `paint_quad` — zero multi-div overhead) with automatic semantic color thresholds
/// and subtle top specular catchlights on active cells.
#[derive(IntoElement)]
pub struct HudCells {
    anim_id: Option<ElementId>,
    fraction: f32,
    cells: usize,
    height: Pixels,
    warn_at: f32,
    crit_at: f32,
    color_ok: Option<Hsla>,
    color_warn: Option<Hsla>,
    color_crit: Option<Hsla>,
    style: StyleRefinement,
}

impl HudCells {
    pub fn new(fraction: f32) -> Self {
        Self {
            anim_id: None,
            fraction: if fraction.is_finite() {
                fraction.clamp(0.0, 1.0)
            } else {
                0.0
            },
            cells: 24,
            height: px(10.),
            warn_at: 0.72,
            crit_at: 0.90,
            color_ok: None,
            color_warn: None,
            color_crit: None,
            style: StyleRefinement::default(),
        }
    }

    /// Enables smooth 120–240 Hz spring interpolation (`telemetry_spring()`) keyed by `id`.
    pub fn anim_id(mut self, id: impl Into<ElementId>) -> Self {
        self.anim_id = Some(id.into());
        self
    }

    /// Number of discrete cells (clamped `4..=64`, default `24`).
    pub fn cells(mut self, count: usize) -> Self {
        self.cells = count.clamp(4, 64);
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }

    /// Overrides the normal/ok cell color (e.g. `ef.tel_vcache` or `ef.tel_gpu`).
    pub fn color(mut self, color: Hsla) -> Self {
        self.color_ok = Some(color);
        self
    }

    /// Sets warn & critical normalized thresholds (`0.0..=1.0`).
    pub fn thresholds(mut self, warn_at: f32, crit_at: f32) -> Self {
        if warn_at.is_finite() {
            self.warn_at = warn_at.clamp(0.0, 1.0);
        }
        if crit_at.is_finite() {
            self.crit_at = crit_at.clamp(self.warn_at, 1.0);
        }
        self
    }

    pub fn threshold_colors(mut self, ok: Hsla, warn: Hsla, crit: Hsla) -> Self {
        self.color_ok = Some(ok);
        self.color_warn = Some(warn);
        self.color_crit = Some(crit);
        self
    }
}

impl Styled for HudCells {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for HudCells {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let c_ok = self.color_ok.unwrap_or(ef.tel_cpu);
        let c_warn = self.color_warn.unwrap_or(ef.tel_power);
        let c_crit = self.color_crit.unwrap_or(ef.tel_danger);
        let c_dim = if ef.is_dark {
            ef.border_hairline
        } else {
            ef.bg_control
        };
        let specular: Hsla = gpui_kit::rgba(0xFFFFFF4D).into();

        // Scale to 0..100 for telemetry_spring() (epsilon = 0.15 => 0.15% precision)
        let fraction = if let Some(anim_id) = self.anim_id {
            let tier = FxTier::current(cx);
            let smooth_pct = ef_spring(
                anim_id,
                self.fraction * 100.0,
                telemetry_spring(),
                tier,
                window,
                cx,
            );
            (smooth_pct / 100.0).clamp(0.0, 1.0)
        } else {
            self.fraction
        };
        let cells = self.cells;
        let warn_at = self.warn_at;
        let crit_at = self.crit_at;

        div()
            .w_full()
            .h(self.height)
            .refine_style(&self.style)
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, _| {
                        let w: f32 = bounds.size.width.into();
                        let h: f32 = bounds.size.height.into();
                        if !w.is_finite() || !h.is_finite() || w <= 2.0 || h <= 1.0 || cells == 0 {
                            return;
                        }
                        let ox: f32 = bounds.origin.x.into();
                        let oy: f32 = bounds.origin.y.into();

                        let gap = if w / (cells as f32) < 5.0 { 1.0 } else { 2.0 };
                        let total_gap = gap * (cells.saturating_sub(1) as f32);
                        let cell_w = ((w - total_gap) / cells as f32).max(1.0);
                        let exact_lit = fraction * cells as f32;
                        let full_lit = exact_lit.floor() as usize;
                        let partial_frac = (exact_lit - full_lit as f32).clamp(0.0, 1.0);

                        for i in 0..cells {
                            let x = ox + i as f32 * (cell_w + gap);
                            let pos = (i + 1) as f32 / cells as f32;
                            let active_col = if pos >= crit_at {
                                c_crit
                            } else if pos >= warn_at {
                                c_warn
                            } else {
                                c_ok
                            };
                            let cell_bounds =
                                Bounds::new(point(px(x), px(oy)), size(px(cell_w), px(h)));

                            if i < full_lit {
                                window.paint_quad(fill(cell_bounds, active_col));
                                if h >= 5.0 {
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(x), px(oy)), size(px(cell_w), px(1.))),
                                        specular,
                                    ));
                                }
                            } else if i == full_lit && partial_frac > 0.08 {
                                window.paint_quad(fill(cell_bounds, c_dim));
                                window.paint_quad(fill(
                                    cell_bounds,
                                    active_col.alpha(active_col.a * partial_frac),
                                ));
                                if h >= 5.0 {
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(x), px(oy)), size(px(cell_w), px(1.))),
                                        specular.alpha(specular.a * partial_frac),
                                    ));
                                }
                            } else {
                                window.paint_quad(fill(cell_bounds, c_dim));
                            }
                        }
                    },
                )
                .size_full(),
            )
    }
}

// ============================================================================
// 14. HudConfirmBar — Edge-faded holographic charcoal confirmation band
// ============================================================================

/// Full-viewport dimmed scrim + Endfield edge-faded holographic charcoal confirmation band
/// with deep floating shadows, luminous protocol edge bloom, calibration corner brackets,
/// optical prism accent, and Cancel / Confirm [`HudButton`]s.
#[derive(IntoElement)]
pub struct HudConfirmBar {
    id: ElementId,
    title: SharedString,
    detail: Option<SharedString>,
    cancel_label: SharedString,
    confirm_label: SharedString,
    destructive: bool,
    on_cancel: Option<ClickCallback>,
    on_confirm: Option<ClickCallback>,
}

impl HudConfirmBar {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        cancel_label: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            detail: None,
            cancel_label: cancel_label.into(),
            confirm_label: confirm_label.into(),
            destructive: false,
            on_cancel: None,
            on_confirm: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Styles the confirm button as crimson [`HudButtonVariant::Danger`] with hazard accent.
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    pub fn on_cancel(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_cancel = Some(Rc::new(handler));
        self
    }

    pub fn on_confirm(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_confirm = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for HudConfirmBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);

        let scrim: Hsla = gpui_kit::rgba(0x000000B0).into();
        let band_core_top: Hsla = gpui_kit::rgba(0x1B1E22F4).into();
        let band_core_bot: Hsla = gpui_kit::rgba(0x111316F6).into();
        let band_edge: Hsla = gpui_kit::rgba(0x14151700).into();
        let accent = if self.destructive {
            ef.power_crimson
        } else {
            ef.accent_yellow
        };
        let band_title: Hsla = gpui_kit::rgb(0xF2F3EE).into();
        let band_body: Hsla = gpui_kit::rgb(0xB8B9B3).into();
        let band_shadows = [
            BoxShadow::new(px(0.), px(14.), gpui_kit::rgba(0x000000A6).into())
                .blur_radius(px(22.)),
            BoxShadow::new(px(0.), px(-10.), gpui_kit::rgba(0x00000080).into())
                .blur_radius(px(18.)),
        ];
        let rule_bloom = ef.bloom_halo(accent);

        let backdrop_cancel = self.on_cancel.clone();
        let cancel_id = ElementId::NamedChild(self.id.clone().into(), "cancel".into());
        let confirm_id = ElementId::NamedChild(self.id.clone().into(), "confirm".into());
        let band_id = ElementId::NamedChild(self.id.clone().into(), "band".into());

        let mut cancel_btn = HudButton::new(cancel_id, self.cancel_label).tactical();
        if let Some(cb) = self.on_cancel {
            cancel_btn = cancel_btn.on_click(move |ev, window, cx| cb(ev, window, cx));
        }

        let mut confirm_btn = HudButton::new(confirm_id, self.confirm_label).variant(
            if self.destructive {
                HudButtonVariant::Danger
            } else {
                HudButtonVariant::Primary
            },
        );
        if let Some(cb) = self.on_confirm {
            confirm_btn = confirm_btn.on_click(move |ev, window, cx| cb(ev, window, cx));
        }

        div()
            .id(self.id)
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(scrim)
            .when_some(backdrop_cancel, |this, cb| {
                this.on_click(move |ev, window, cx| cb(ev, window, cx))
            })
            .child(
                // Edge-faded holographic charcoal confirmation band
                div()
                    .id(band_id)
                    .relative()
                    .w_full()
                    .py(px(24.))
                    .px(px(40.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    // Multi-layered floating charcoal glass backdrop + luminous rule
                    .child(
                        div().absolute().inset_0().child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |_, bounds, window, _| {
                                    let w: f32 = bounds.size.width.into();
                                    let h: f32 = bounds.size.height.into();
                                    if !w.is_finite() || !h.is_finite() || w <= 4.0 || h <= 2.0 {
                                        return;
                                    }
                                    let fade_w = (w * 0.12).min(120.0);
                                    let mid_w = (w - fade_w * 2.0).max(0.0);
                                    let ox = bounds.origin.x;
                                    let oy = bounds.origin.y;
                                    let center_bounds = Bounds::new(
                                        point(ox + px(fade_w), oy),
                                        size(px(mid_w), px(h)),
                                    );

                                    window.paint_drop_shadows(
                                        center_bounds,
                                        Corners::default(),
                                        &band_shadows,
                                    );

                                    window.paint_quad(fill(
                                        Bounds::new(point(ox, oy), size(px(fade_w), px(h))),
                                        linear_gradient(
                                            90.,
                                            linear_color_stop(band_edge, 0.0),
                                            linear_color_stop(band_core_top, 1.0),
                                        ),
                                    ));
                                    window.paint_quad(fill(
                                        center_bounds,
                                        linear_gradient(
                                            180.,
                                            linear_color_stop(band_core_top, 0.0),
                                            linear_color_stop(band_core_bot, 1.0),
                                        ),
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(ox + px(fade_w + mid_w), oy),
                                            size(px(fade_w), px(h)),
                                        ),
                                        linear_gradient(
                                            90.,
                                            linear_color_stop(band_core_top, 0.0),
                                            linear_color_stop(band_edge, 1.0),
                                        ),
                                    ));

                                    // Luminous top protocol rule with selective bloom + bottom hairline
                                    let top_rule = Bounds::new(
                                        point(ox + px(fade_w * 0.5), oy),
                                        size(px((w - fade_w).max(0.0)), px(1.5)),
                                    );
                                    window.paint_drop_shadows(
                                        top_rule,
                                        Corners::default(),
                                        &rule_bloom,
                                    );
                                    window.paint_quad(fill(top_rule, accent.alpha(0.85)));
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(ox + px(fade_w * 0.5), oy + px(h - 1.0)),
                                            size(px((w - fade_w).max(0.0)), px(1.)),
                                        ),
                                        gpui_kit::rgba(0xFFFFFF29),
                                    ));
                                },
                            )
                            .size_full(),
                        ),
                    )
                    .child(
                        v_flex()
                            .relative()
                            .w_full()
                            .max_w(px(760.))
                            .mx_auto()
                            .gap(px(14.))
                            .child(HudOpticalStrip::new())
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .gap(px(24.))
                                    .child(
                                        h_flex()
                                            .gap(px(14.))
                                            .min_w_0()
                                            .child(hazard_triangle_canvas(accent, 18.0))
                                            .child(
                                                v_flex()
                                                    .gap(px(4.))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .font(fonts.sans_font(FontWeight::BOLD))
                                                            .text_size(px(16.))
                                                            .text_color(band_title)
                                                            .child(self.title),
                                                    )
                                                    .when_some(self.detail, |col, detail| {
                                                        col.child(
                                                            div()
                                                                .font(fonts.sans_font(
                                                                    FontWeight::NORMAL,
                                                                ))
                                                                .text_size(px(12.))
                                                                .text_color(band_body)
                                                                .child(detail),
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_none()
                                            .gap(px(10.))
                                            .child(cancel_btn)
                                            .child(confirm_btn),
                                    ),
                            ),
                    ),
            )
    }
}

// ============================================================================
// 15. SparklineCanvas & DualSparklineCanvas — NaN-safe decimated GPU charts
// ============================================================================

/// Zero-copy or owned telemetry series payload for [`SparklineCanvas`] and [`DualSparklineCanvas`].
#[derive(Clone, Debug)]
pub enum SparklineData {
    Shared(Arc<[f32]>),
    Owned(Vec<f32>),
}

impl SparklineData {
    #[inline]
    pub fn as_slice(&self) -> &[f32] {
        match self {
            Self::Shared(arc) => arc,
            Self::Owned(vec) => vec,
        }
    }
}

impl From<Arc<[f32]>> for SparklineData {
    fn from(value: Arc<[f32]>) -> Self {
        Self::Shared(value)
    }
}

impl From<Vec<f32>> for SparklineData {
    fn from(value: Vec<f32>) -> Self {
        Self::Owned(value)
    }
}

impl From<&[f32]> for SparklineData {
    fn from(value: &[f32]) -> Self {
        Self::Owned(value.to_vec())
    }
}

fn series_min_max(samples: &[f32]) -> (f32, f32) {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &v in samples {
        if v.is_finite() {
            if v < lo {
                lo = v;
            }
            if v > hi {
                hi = v;
            }
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        (0.0, 1.0)
    } else if (hi - lo).abs() < 1e-5 {
        let pad = (hi.abs() * 0.1).max(1.0);
        (lo - pad, hi + pad)
    } else {
        (lo, hi)
    }
}

struct SeriesPaintStyle {
    y_min: f32,
    y_max: f32,
    stroke_color: Hsla,
    stroke_w: Pixels,
    fill_area: bool,
    fill_alpha_top: f32,
}

fn paint_series(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    samples: &[f32],
    style: SeriesPaintStyle,
) {
    let SeriesPaintStyle {
        y_min,
        y_max,
        stroke_color,
        stroke_w,
        fill_area,
        fill_alpha_top,
    } = style;
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if samples.len() < 2
        || !w.is_finite()
        || !h.is_finite()
        || w <= 2.0
        || h <= 2.0
        || !y_min.is_finite()
        || !y_max.is_finite()
    {
        return;
    }

    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let pad_y = 2.0_f32.min(h * 0.15);
    let plot_h = (h - pad_y * 2.0).max(1.0);
    let span = (y_max - y_min).max(1e-5);

    let to_y = |v: f32| -> f32 {
        let norm = ((v - y_min) / span).clamp(0.0, 1.0);
        oy + pad_y + (1.0 - norm) * plot_h
    };

    // Enforce <= 2 * width_px points so 36,000-sample curves stay well within <= 0.4ms budget.
    // Streams directly into PathBuilder with ZERO intermediate Vec<Point> / decimation allocations.
    let max_buckets = ((w.ceil() as usize).saturating_mul(2)).clamp(16, 2048);
    let bottom_y = px(oy + h);
    let mut area = fill_area.then(PathBuilder::fill);
    let mut line = PathBuilder::stroke(stroke_w);
    let mut emitted = 0usize;
    let mut last_x = px(ox);

    let mut push_pt = |p: Point<Pixels>| {
        if emitted == 0 {
            if let Some(ref mut a) = area {
                a.move_to(point(p.x, bottom_y));
                a.line_to(p);
            }
            line.move_to(p);
        } else {
            if let Some(ref mut a) = area {
                a.line_to(p);
            }
            line.line_to(p);
        }
        last_x = p.x;
        emitted += 1;
    };

    if samples.len() <= max_buckets {
        let denom = (samples.len() - 1) as f32;
        let mut last_valid = y_min;
        for (i, &raw) in samples.iter().enumerate() {
            let v = if raw.is_finite() {
                last_valid = raw;
                raw
            } else {
                last_valid
            };
            let x = ox + (i as f32 / denom) * w;
            push_pt(point(px(x), px(to_y(v))));
        }
    } else {
        let bucket_count = (max_buckets / 2).max(1);
        let n = samples.len();
        let denom = bucket_count.saturating_sub(1).max(1) as f32;
        for b in 0..bucket_count {
            let start = (b * n) / bucket_count;
            let end = (((b + 1) * n) / bucket_count).max(start + 1).min(n);
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for &v in &samples[start..end] {
                if v.is_finite() {
                    if v < lo {
                        lo = v;
                    }
                    if v > hi {
                        hi = v;
                    }
                }
            }
            if !lo.is_finite() || !hi.is_finite() {
                lo = 0.0;
                hi = 0.0;
            }
            let x = ox + (b as f32 / denom) * w;
            push_pt(point(px(x), px(to_y(hi))));
            if (hi - lo).abs() > 1e-4 {
                push_pt(point(px(x), px(to_y(lo))));
            }
        }
    }

    if emitted < 2 {
        return;
    }

    if let Some(mut a) = area {
        a.line_to(point(last_x, bottom_y));
        a.close();
        if let Ok(path) = a.build() {
            window.paint_path(
                path,
                linear_gradient(
                    180.,
                    linear_color_stop(stroke_color.alpha(fill_alpha_top), 0.0),
                    linear_color_stop(stroke_color.alpha(0.01), 1.0),
                ),
            );
        }
    }

    if let Ok(path) = line.build() {
        window.paint_path(path, stroke_color);
    }
}

fn paint_ref_line(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    value: f32,
    y_min: f32,
    y_max: f32,
    color: Hsla,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !value.is_finite() || !w.is_finite() || !h.is_finite() || w <= 2.0 || h <= 2.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let pad_y = 2.0_f32.min(h * 0.15);
    let plot_h = (h - pad_y * 2.0).max(1.0);
    let span = (y_max - y_min).max(1e-5);
    let norm = ((value - y_min) / span).clamp(0.0, 1.0);
    let y = oy + pad_y + (1.0 - norm) * plot_h;

    let mut dash = PathBuilder::stroke(px(1.)).dash_array(&[px(4.), px(3.)]);
    dash.move_to(point(px(ox), px(y)));
    dash.line_to(point(px(ox + w), px(y)));
    if let Ok(path) = dash.build() {
        window.paint_path(path, color);
    }
}

/// NaN-safe, auto-decimated GPUI `Canvas` sparkline with area gradient fill,
/// crisp stroke, optional recessed optical well, horizontal guide lines, and dashed reference line.
#[derive(IntoElement)]
pub struct SparklineCanvas {
    data: SparklineData,
    color: Option<Hsla>,
    stroke_width: Pixels,
    range: Option<(f32, f32)>,
    reference_line: Option<f32>,
    reference_color: Option<Hsla>,
    fill_area: bool,
    show_grid: bool,
    recessed_well: bool,
    style: StyleRefinement,
}

impl SparklineCanvas {
    pub fn new(data: impl Into<SparklineData>) -> Self {
        Self {
            data: data.into(),
            color: None,
            stroke_width: px(1.5),
            range: None,
            reference_line: None,
            reference_color: None,
            fill_area: true,
            show_grid: false,
            recessed_well: false,
            style: StyleRefinement::default(),
        }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn stroke_width(mut self, width: Pixels) -> Self {
        self.stroke_width = width;
        self
    }

    /// Fixes the Y-axis range `(min, max)` instead of auto-scaling.
    pub fn range(mut self, min: f32, max: f32) -> Self {
        if min.is_finite() && max.is_finite() && max > min {
            self.range = Some((min, max));
        }
        self
    }

    /// Paints a horizontal dashed average / threshold line at `value`.
    pub fn reference_line(mut self, value: f32) -> Self {
        if value.is_finite() {
            self.reference_line = Some(value);
        }
        self
    }

    pub fn reference_color(mut self, color: Hsla) -> Self {
        self.reference_color = Some(color);
        self
    }

    pub fn fill_area(mut self, fill_area: bool) -> Self {
        self.fill_area = fill_area;
        self
    }

    pub fn show_grid(mut self, show: bool) -> Self {
        self.show_grid = show;
        self
    }

    /// Wraps the chart in a sculpted dark optical recessed well (`paint_inset_shadows`).
    pub fn recessed_well(mut self, recessed: bool) -> Self {
        self.recessed_well = recessed;
        self
    }
}

impl Styled for SparklineCanvas {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

/// Deepens vivid neon yellow traces automatically on Alabaster light backgrounds so
/// sparklines and oscilloscopes stay razor-legible in both theme modes.
#[inline]
fn legible_trace_color(color: Hsla, ef: &EndfieldTokens) -> Hsla {
    if !ef.is_dark && color.l > 0.46 && color.s > 0.55 && (color.h - 0.16).abs() < 0.08 {
        ef.accent_ink
    } else {
        color
    }
}

impl RenderOnce for SparklineCanvas {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let default_col = if ef.is_dark {
            ef.tel_cpu
        } else {
            ef.accent_ink
        };
        let stroke_color = legible_trace_color(self.color.unwrap_or(default_col), &ef);
        let ref_color = self
            .reference_color
            .unwrap_or_else(|| stroke_color.alpha(0.55));
        let grid_color: Hsla = if ef.is_dark {
            ef.grid_line
        } else {
            gpui_kit::rgba(0x00000014).into()
        };
        let well_top = ef.bg_well;
        let well_bot = ef.bg_well_bottom;
        let well_shadows = ef.recessed_well_shadows();
        let data = self.data;
        let range = self.range;
        let ref_val = self.reference_line;
        let stroke_w = self.stroke_width;
        let fill_area = self.fill_area;
        let show_grid = self.show_grid;
        let recessed_well = self.recessed_well;

        div()
            .w_full()
            .h(px(48.))
            .refine_style(&self.style)
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, _| {
                        let samples = data.as_slice();
                        let (y_min, y_max) = range.unwrap_or_else(|| series_min_max(samples));

                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            if recessed_well {
                                window.paint_quad(fill(
                                    bounds,
                                    linear_gradient(
                                        180.,
                                        linear_color_stop(well_top, 0.0),
                                        linear_color_stop(well_bot, 1.0),
                                    ),
                                ));
                                window.paint_inset_shadows(
                                    bounds,
                                    Corners::default(),
                                    &well_shadows,
                                );
                            }

                            if show_grid {
                                let w = bounds.size.width;
                                let h: f32 = bounds.size.height.into();
                                let oy: f32 = bounds.origin.y.into();
                                for frac in [0.25_f32, 0.50, 0.75] {
                                    let y = oy + (h * frac).round();
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(bounds.origin.x, px(y)),
                                            size(w, px(1.)),
                                        ),
                                        grid_color,
                                    ));
                                }
                            }

                            paint_series(
                                window,
                                bounds,
                                samples,
                                SeriesPaintStyle {
                                    y_min,
                                    y_max,
                                    stroke_color,
                                    stroke_w,
                                    fill_area,
                                    fill_alpha_top: 0.28,
                                },
                            );

                            if let Some(rv) = ref_val {
                                paint_ref_line(window, bounds, rv, y_min, y_max, ref_color);
                            }
                        });
                    },
                )
                .size_full(),
            )
    }
}

/// Dual-series NaN-safe, auto-decimated GPUI `Canvas` sparkline (e.g., CPU + GPU,
/// CCD0 + CCD1, FPS + 1% Low, Disk Read + Write).
#[derive(IntoElement)]
pub struct DualSparklineCanvas {
    primary: SparklineData,
    secondary: SparklineData,
    primary_color: Option<Hsla>,
    secondary_color: Option<Hsla>,
    stroke_width: Pixels,
    range: Option<(f32, f32)>,
    shared_scale: bool,
    reference_line: Option<f32>,
    show_grid: bool,
    recessed_well: bool,
    style: StyleRefinement,
}

impl DualSparklineCanvas {
    pub fn new(primary: impl Into<SparklineData>, secondary: impl Into<SparklineData>) -> Self {
        Self {
            primary: primary.into(),
            secondary: secondary.into(),
            primary_color: None,
            secondary_color: None,
            stroke_width: px(1.5),
            range: None,
            shared_scale: true,
            reference_line: None,
            show_grid: true,
            recessed_well: false,
            style: StyleRefinement::default(),
        }
    }

    pub fn colors(mut self, primary: Hsla, secondary: Hsla) -> Self {
        self.primary_color = Some(primary);
        self.secondary_color = Some(secondary);
        self
    }

    pub fn stroke_width(mut self, width: Pixels) -> Self {
        self.stroke_width = width;
        self
    }

    pub fn range(mut self, min: f32, max: f32) -> Self {
        if min.is_finite() && max.is_finite() && max > min {
            self.range = Some((min, max));
        }
        self
    }

    /// When `true` (default), both series share one Y-axis scale; when `false`, each auto-scales independently.
    pub fn shared_scale(mut self, shared: bool) -> Self {
        self.shared_scale = shared;
        self
    }

    pub fn reference_line(mut self, value: f32) -> Self {
        if value.is_finite() {
            self.reference_line = Some(value);
        }
        self
    }

    pub fn show_grid(mut self, show: bool) -> Self {
        self.show_grid = show;
        self
    }

    pub fn recessed_well(mut self, recessed: bool) -> Self {
        self.recessed_well = recessed;
        self
    }
}

impl Styled for DualSparklineCanvas {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for DualSparklineCanvas {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let default_c1 = if ef.is_dark {
            ef.tel_cpu
        } else {
            ef.accent_ink
        };
        let default_c2: Hsla = if ef.is_dark {
            ef.tel_gpu
        } else {
            gpui_kit::rgb(0x22252A).into()
        };
        let c1 = legible_trace_color(self.primary_color.unwrap_or(default_c1), &ef);
        let c2 = legible_trace_color(self.secondary_color.unwrap_or(default_c2), &ef);
        let grid_color: Hsla = if ef.is_dark {
            ef.grid_line
        } else {
            gpui_kit::rgba(0x00000014).into()
        };
        let ref_color = ef.border_strong;
        let well_top = ef.bg_well;
        let well_bot = ef.bg_well_bottom;
        let well_shadows = ef.recessed_well_shadows();

        let primary = self.primary;
        let secondary = self.secondary;
        let range = self.range;
        let shared = self.shared_scale;
        let stroke_w = self.stroke_width;
        let ref_val = self.reference_line;
        let show_grid = self.show_grid;
        let recessed_well = self.recessed_well;

        div()
            .w_full()
            .h(px(64.))
            .refine_style(&self.style)
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, _| {
                        let s1 = primary.as_slice();
                        let s2 = secondary.as_slice();

                        let ((min1, max1), (min2, max2)) = if let Some(r) = range {
                            (r, r)
                        } else if shared {
                            let (lo1, hi1) = series_min_max(s1);
                            let (lo2, hi2) = series_min_max(s2);
                            let r = (lo1.min(lo2), hi1.max(hi2));
                            (r, r)
                        } else {
                            (series_min_max(s1), series_min_max(s2))
                        };

                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            if recessed_well {
                                window.paint_quad(fill(
                                    bounds,
                                    linear_gradient(
                                        180.,
                                        linear_color_stop(well_top, 0.0),
                                        linear_color_stop(well_bot, 1.0),
                                    ),
                                ));
                                window.paint_inset_shadows(
                                    bounds,
                                    Corners::default(),
                                    &well_shadows,
                                );
                            }

                            if show_grid {
                                let w = bounds.size.width;
                                let h: f32 = bounds.size.height.into();
                                let oy: f32 = bounds.origin.y.into();
                                for frac in [0.25_f32, 0.50, 0.75] {
                                    let y = oy + (h * frac).round();
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(bounds.origin.x, px(y)),
                                            size(w, px(1.)),
                                        ),
                                        grid_color,
                                    ));
                                }
                            }

                            paint_series(
                                window,
                                bounds,
                                s2,
                                SeriesPaintStyle {
                                    y_min: min2,
                                    y_max: max2,
                                    stroke_color: c2,
                                    stroke_w,
                                    fill_area: true,
                                    fill_alpha_top: 0.18,
                                },
                            );
                            paint_series(
                                window,
                                bounds,
                                s1,
                                SeriesPaintStyle {
                                    y_min: min1,
                                    y_max: max1,
                                    stroke_color: c1,
                                    stroke_w,
                                    fill_area: true,
                                    fill_alpha_top: 0.24,
                                },
                            );

                            if let Some(rv) = ref_val {
                                paint_ref_line(window, bounds, rv, min1, max1, ref_color);
                            }
                        });
                    },
                )
                .size_full(),
            )
    }
}

// ============================================================================
// 19. HudSegmentedControl — Verbatim EndfieldHUD HUDSegmentedControl
// ============================================================================

/// 1:1 verbatim replica of `EndfieldHUD/Sources/HUDDesignRows.swift::HUDSegmentedControl`
/// (lines 205–283):
/// - Sharp `0px` radius equal-column / fit-content segments separated by a `4px` gap (`30px` tall,
///   or `26px` when `compact`)
/// - Unselected: matte `#212121` (dark) / `#E8E9E4` (light) with `1px` border (`#3A3A3A` dark /
///   `#B8B9B4` light) whose border & text brighten cleanly on hover
/// - Selected: `#FFFA00` Protocol Yellow when `yellow == true`, or `#D3D4CF` ceramic with a crisp
///   `3px` solid `#111111` left anchor bar when `yellow == false`; `#111111` Bold ink
/// - Strictly 0 FPS idle spin (zero timers, zero animation loops).
#[derive(IntoElement)]
pub struct HudSegmentedControl {
    id: ElementId,
    options: Vec<SharedString>,
    selected_ix: usize,
    yellow: bool,
    compact: bool,
    on_select: Option<TabSelectCallback>,
    style: StyleRefinement,
}

impl HudSegmentedControl {
    pub fn new(id: impl Into<ElementId>, options: Vec<SharedString>, selected_ix: usize) -> Self {
        Self {
            id: id.into(),
            options,
            selected_ix,
            yellow: false,
            compact: false,
            on_select: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn yellow(mut self, yellow: bool) -> Self {
        self.yellow = yellow;
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn on_select(
        mut self,
        handler: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl Styled for HudSegmentedControl {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

#[derive(Clone, Debug, Default)]
struct SegmentedLayoutCache {
    container_x: f32,
    rects: Vec<(f32, f32)>,
    seeded: bool,
    last_selected: Option<usize>,
    change_seq: u64,
}

impl RenderOnce for HudSegmentedControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = active_tokens(cx);
        let fonts = active_fonts(cx);
        let tier = FxTier::current(cx);
        let count = self.options.len();
        if count == 0 {
            return h_flex().refine_style(&self.style);
        }

        let height = if self.compact { px(26.) } else { px(30.) };
        let pad_x = if self.compact { px(10.) } else { px(12.) };
        let font_sz = if self.compact { px(11.5) } else { px(12.5) };
        let min_seg_w = if self.compact { px(40.) } else { px(48.) };

        let near_black: Hsla = gpui_kit::rgb(0x111111).into();
        let ceramic_bg: Hsla = gpui_kit::rgb(0xD3D4CF).into();
        let yellow_bg: Hsla = ef.accent_yellow;
        let anchor_bar_col: Hsla = if ef.is_dark {
            ef.accent_yellow
        } else {
            near_black
        };

        let (idle_bg, idle_border, idle_text, hover_bg, hover_border, hover_text): (
            Hsla,
            Hsla,
            Hsla,
            Hsla,
            Hsla,
            Hsla,
        ) = if ef.is_dark {
            (
                gpui_kit::rgb(0x212121).into(),
                gpui_kit::rgb(0x3A3A3A).into(),
                gpui_kit::rgb(0xCCCCCC).into(),
                gpui_kit::rgb(0x2D2D2C).into(),
                gpui_kit::rgb(0x888882).into(),
                gpui_kit::rgb(0xFFFFFF).into(),
            )
        } else {
            (
                gpui_kit::rgb(0xE8E9E4).into(),
                gpui_kit::rgb(0xB8B9B4).into(),
                gpui_kit::rgb(0x3A3A3A).into(),
                gpui_kit::rgb(0xDBDDD6).into(),
                gpui_kit::rgb(0x666762).into(),
                near_black,
            )
        };

        let lerp_hsla = |a: Hsla, b: Hsla, t: f32| -> Hsla {
            gpui_kit::hsla(
                a.h + (b.h - a.h) * t,
                a.s + (b.s - a.s) * t,
                a.l + (b.l - a.l) * t,
                a.a + (b.a - a.a) * t,
            )
        };

        let root_id = self.id;
        let selected_ix = self.selected_ix.min(count - 1);
        let yellow = self.yellow;
        let on_select = self.on_select;

        let cache_entity = window.use_keyed_state(
            ElementId::NamedChild(root_id.clone().into(), "seg-layout-cache".into()),
            cx,
            |_, _| Rc::new(RefCell::new(SegmentedLayoutCache::default())),
        );
        let layout_cache = cache_entity.read(cx).clone();

        // Detect external/programmatic selection switches as well as explicit clicks for the 240ms sheen pulse
        let click_pulse = ef_click_pulse_state(root_id.clone(), window, cx);
        let combined_seq = {
            let mut cache = layout_cache.borrow_mut();
            if let Some(prev) = cache.last_selected {
                if prev != selected_ix {
                    cache.change_seq = cache.change_seq.wrapping_add(1);
                }
            }
            cache.last_selected = Some(selected_ix);
            click_pulse.seq(cx).wrapping_add(cache.change_seq)
        };
        let switch_pulse_p = ef_click_pulse(root_id.clone(), combined_seq, 240, tier, window, cx);

        // Read pixel-exact measured segment rect `(x, w)` from previous layout to drive dual `ef_spring`s
        let measured_target: Option<(f32, f32)> = {
            let cache = layout_cache.borrow();
            if cache.rects.len() == count {
                cache
                    .rects
                    .get(selected_ix)
                    .copied()
                    .filter(|(x, w)| x.is_finite() && w.is_finite() && *w > 1.0)
            } else {
                None
            }
        };

        let animated_rect: Option<(f32, f32)> = measured_target.map(|(tx, tw)| {
            let sx = ef_spring(
                ElementId::NamedChild(root_id.clone().into(), "seg-slide-x".into()),
                tx,
                segment_spring(),
                tier,
                window,
                cx,
            );
            let sw = ef_spring(
                ElementId::NamedChild(root_id.clone().into(), "seg-slide-w".into()),
                tw,
                segment_spring(),
                tier,
                window,
                cx,
            );
            (sx, sw.max(4.0))
        });

        const SEG_KEYS: [&str; 16] = [
            "seg-0", "seg-1", "seg-2", "seg-3", "seg-4", "seg-5", "seg-6", "seg-7", "seg-8",
            "seg-9", "seg-10", "seg-11", "seg-12", "seg-13", "seg-14", "seg-15",
        ];
        let mut hover_ts: SmallVec<[f32; 8]> = SmallVec::with_capacity(count);
        let segments: Vec<_> = self
            .options
            .into_iter()
            .enumerate()
            .map(|(ix, label)| {
                let is_selected = ix == selected_ix;
                let seg_key = SEG_KEYS
                    .get(ix)
                    .map(|&s| SharedString::new_static(s))
                    .unwrap_or_else(|| SharedString::from(format!("seg-{ix}")));
                let seg_id = ElementId::NamedChild(root_id.clone().into(), seg_key);
                let hover_entity = window.use_keyed_state(
                    ElementId::NamedChild(seg_id.clone().into(), "seg-hover".into()),
                    cx,
                    |_, _| false,
                );
                let is_hovered = *hover_entity.read(cx);
                let hover_t = ef_spring(
                    ElementId::NamedChild(seg_id.clone().into(), "seg-hover-t".into()),
                    if is_hovered && !is_selected {
                        1.0_f32
                    } else {
                        0.0_f32
                    },
                    snap_spring(),
                    tier,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                hover_ts.push(hover_t);

                let active_t = ef_spring(
                    ElementId::NamedChild(seg_id.clone().into(), "seg-act-t".into()),
                    if is_selected { 1.0_f32 } else { 0.0_f32 },
                    snap_spring(),
                    tier,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);

                let base_idle_text = lerp_hsla(idle_text, hover_text, hover_t);
                let text_col = lerp_hsla(base_idle_text, near_black, active_t);

                let cb = on_select.clone();
                let hover_ent = hover_entity.clone();
                let pulse_handle = click_pulse.clone();
                let probe_cache = layout_cache.clone();

                BaseButton::new(seg_id)
                    .relative()
                    .flex_auto()
                    .min_w(min_seg_w)
                    .h(height)
                    .px(pad_x + px(1.))
                    .selected(is_selected)
                    .accessibility_label(label.clone())
                    .cursor(CursorStyle::PointingHand)
                    .text_color(text_col)
                    .font(fonts.sans_font(if is_selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    }))
                    .text_size(font_sz)
                    .on_hover(move |hovered, _, cx| {
                        hover_ent.update(cx, |state, _| *state = *hovered);
                    })
                    .active(|s| s.top(px(1.0)).opacity(0.92))
                    .on_click(move |_, window, cx| {
                        pulse_handle.trigger(window, cx);
                        if let Some(ref handler) = cb {
                            handler(ix, window, cx);
                        }
                    })
                    // Zero-paint layout probe recording this segment's exact pixel rect during prepaint
                    .child(
                        div().absolute().inset_0().child(
                            canvas(
                                move |bounds, _, _| {
                                    let sx: f32 = bounds.origin.x.into();
                                    let sw: f32 = bounds.size.width.into();
                                    if sx.is_finite() && sw.is_finite() {
                                        let mut cache = probe_cache.borrow_mut();
                                        if ix < cache.rects.len() {
                                            cache.rects[ix] = (sx - cache.container_x, sw);
                                        }
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .size_full(),
                        ),
                    )
                    .child(div().relative().whitespace_nowrap().child(label))
            })
            .collect();

        let underlay_prepaint_cache = layout_cache.clone();
        let underlay_paint_cache = layout_cache;
        let accent_ink = ef.accent_ink;
        let is_dark = ef.is_dark;
        let allow_seed = tier.allows_motion() && !cx.reduce_motion();
        let active_bg = if yellow { yellow_bg } else { ceramic_bg };
        let top_catchlight = if yellow {
            gpui_kit::hsla(58.0 / 360.0, 1.0, 0.92, 0.78)
        } else {
            gpui_kit::hsla(0.0, 0.0, 1.0, 0.62)
        };
        let sheen_col = if yellow {
            gpui_kit::hsla(56.0 / 360.0, 1.0, 0.96, 1.0)
        } else {
            gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
        };
        let rim_flash_col = if yellow {
            gpui_kit::hsla(56.0 / 360.0, 1.0, 0.95, 1.0)
        } else if is_dark {
            yellow_bg
        } else {
            near_black
        };

        h_flex()
            .relative()
            .gap(px(4.))
            .items_center()
            .font(fonts.sans_font(FontWeight::NORMAL))
            .refine_style(&self.style)
            // Underlay canvas: paints all idle/hover segment wells + physically gliding active plate + 240ms switch flash
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        move |bounds, _, _| {
                            let ox: f32 = bounds.origin.x.into();
                            if ox.is_finite() {
                                let mut cache = underlay_prepaint_cache.borrow_mut();
                                cache.container_x = ox;
                                if cache.rects.len() != count {
                                    cache.rects.resize(count, (0.0, 0.0));
                                    cache.seeded = false;
                                }
                            }
                            bounds
                        },
                        move |_, bounds, window, _| {
                            let ox: f32 = bounds.origin.x.into();
                            let oy: f32 = bounds.origin.y.into();
                            let bw: f32 = bounds.size.width.into();
                            let bh: f32 = bounds.size.height.into();
                            if !(ox.is_finite()
                                && oy.is_finite()
                                && bw.is_finite()
                                && bh.is_finite())
                                || bw <= 2.0
                                || bh <= 2.0
                            {
                                return;
                            }

                            let needs_seed = {
                                let mut cache = underlay_paint_cache.borrow_mut();
                                let needs = !cache.seeded
                                    && allow_seed
                                    && cache.rects.len() == count
                                    && cache.rects[selected_ix].1 > 1.0;
                                if needs {
                                    cache.seeded = true;
                                }
                                needs
                            };
                            if needs_seed {
                                // One-shot silent seed frame on mount so even the very first click glides via ef_spring (0 FPS after)
                                window.request_animation_frame();
                            }

                            let cache_ref = underlay_paint_cache.borrow();
                            let rects_snapshot = cache_ref.rects.as_slice();

                            // 1. Paint all recessed idle/hover segment plates from pixel-exact layout bounds
                            for (ix, &(rx, rw)) in rects_snapshot.iter().enumerate() {
                                if !rx.is_finite() || !rw.is_finite() || rw <= 1.0 {
                                    continue;
                                }
                                let h_t = hover_ts.get(ix).copied().unwrap_or(0.0);
                                let bg_col = lerp_hsla(idle_bg, hover_bg, h_t);
                                let border_col = lerp_hsla(idle_border, hover_border, h_t);
                                let seg_bounds =
                                    Bounds::new(point(px(ox + rx), px(oy)), size(px(rw), px(bh)));
                                window.paint_quad(fill(seg_bounds, bg_col));
                                // 1px recessed border
                                window.paint_quad(fill(
                                    Bounds::new(point(px(ox + rx), px(oy)), size(px(rw), px(1.))),
                                    border_col,
                                ));
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(ox + rx), px(oy + bh - 1.0)),
                                        size(px(rw), px(1.)),
                                    ),
                                    border_col,
                                ));
                                window.paint_quad(fill(
                                    Bounds::new(point(px(ox + rx), px(oy)), size(px(1.), px(bh))),
                                    border_col,
                                ));
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(ox + rx + rw - 1.0), px(oy)),
                                        size(px(1.), px(bh)),
                                    ),
                                    border_col,
                                ));
                                if h_t > 0.02 && bh > 8.0 {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(ox + rx), px(oy + 4.0)),
                                            size(px(2.), px(bh - 8.0)),
                                        ),
                                        accent_ink.alpha(0.68 * h_t),
                                    ));
                                }
                            }

                            // 2. Paint the physically gliding active selection plate (ef_spring slide_x + slide_w)
                            let fallback = rects_snapshot
                                .get(selected_ix)
                                .copied()
                                .filter(|(_, w)| *w > 1.0);
                            if let Some((raw_px, raw_pw)) = animated_rect.or(fallback) {
                                let pw = raw_pw.clamp(4.0, bw);
                                let px_rel = raw_px.clamp(0.0, (bw - pw).max(0.0));
                                let plate_bounds = Bounds::new(
                                    point(px(ox + px_rel), px(oy)),
                                    size(px(pw), px(bh)),
                                );

                                // Subtle tactile depth shadow beneath the gliding plate
                                window.paint_drop_shadows(
                                    plate_bounds,
                                    Corners::default(),
                                    &[BoxShadow {
                                        color: gpui_kit::hsla(
                                            0.0,
                                            0.0,
                                            0.0,
                                            if is_dark { 0.34 } else { 0.16 },
                                        ),
                                        offset: point(px(0.), px(1.5)),
                                        blur_radius: px(6.),
                                        spread_radius: px(0.),
                                        inset: false,
                                    }],
                                );

                                // Active yellow or ceramic plate fill
                                window.paint_quad(fill(plate_bounds, active_bg));

                                // Crisp 1px top specular catchlight
                                window.paint_quad(fill(
                                    Bounds::new(plate_bounds.origin, size(px(pw), px(1.))),
                                    top_catchlight,
                                ));

                                if yellow {
                                    // Crisp 2px bottom lock bar on Protocol Yellow active pill
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(plate_bounds.origin.x, plate_bounds.bottom() - px(2.)),
                                            size(px(pw), px(2.)),
                                        ),
                                        near_black.alpha(0.28),
                                    ));
                                } else {
                                    // Signature 3px solid left anchor bar gliding smoothly with the plate
                                    window.paint_quad(fill(
                                        Bounds::new(plate_bounds.origin, size(px(3.), px(bh))),
                                        anchor_bar_col,
                                    ));
                                }

                                // 240ms crisp click flash sheen + outer border pulse on switch (0 FPS idle!)
                                if switch_pulse_p > 0.0 {
                                    paint_kinetic_click_shockwave(
                                        window,
                                        plate_bounds,
                                        px(0.),
                                        switch_pulse_p,
                                        sheen_col,
                                        rim_flash_col,
                                        sheen_col,
                                    );
                                }
                            }
                        },
                    )
                    .size_full(),
                ),
            )
            .children(segments)
    }
}

// ============================================================================
// 20. paint_hud_slider_ticks — Verbatim EndfieldHUD HUDShape.ticks(count: 11)
// ============================================================================

/// Paints `count` evenly spaced `1×4px` vertical ruler ticks spanning `bounds` (both ends included),
/// matching `EndfieldHUD/Sources/HUDDesignSlider.swift:59` (`HUDShape.ticks(count: 11)`).
///
/// Passing `count == 0` defaults to `11` ticks.
pub fn paint_hud_slider_ticks(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    count: usize,
    color: Hsla,
) {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !(ox.is_finite() && oy.is_finite() && w.is_finite() && h.is_finite())
        || w < 1.0
        || h < 1.0
    {
        return;
    }

    let n = if count == 0 { 11 } else { count.min(128) };
    let tick_w = 1.0_f32;
    let tick_h = h.min(4.0);

    if n == 1 {
        let x = ox + ((w - tick_w) * 0.5).round();
        window.paint_quad(fill(
            Bounds::new(point(px(x), px(oy)), size(px(tick_w), px(tick_h))),
            color,
        ));
        return;
    }

    let span = (w - tick_w).max(0.0);
    let denom = (n - 1) as f32;
    for i in 0..n {
        let x = ox + (span * (i as f32 / denom)).round();
        window.paint_quad(fill(
            Bounds::new(point(px(x), px(oy)), size(px(tick_w), px(tick_h))),
            color,
        ));
    }
}
