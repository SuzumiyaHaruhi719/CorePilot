//! Genuine 3D spatial projection & CorePilot architectural bay primitives.
//!
//! Provides:
//! - 3D architectural studio cyclorama backdrop with integrated topographic contours
//! - 3D volumetric glowing subsystem prisms
//! - Tilted concentric yellow sweep arcs
//! - Dotted orthogonal 3D-to-HUD leader callouts
//! - Matte 3-layer concentric capsule CTAs (`EndfieldPillButton`)
//! - Far-right translucent glass navigation rail with pop-out active block
//! - Frosted capsule toggles (`[ ON | OFF ]`).
//!
//! Strictly 0 FPS idle spin: all geometry renders purely on event-driven frames or
//! finite camera/parallax transitions.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{Button as BaseButton, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Background, BorderStyle, Bounds, BoxShadow, ClickEvent, ContentMask, Corners, CursorStyle,
    Edges, ElementId, FontWeight, Hsla, IntoElement, ParentElement, Path, PathBuilder, Pixels,
    Point, RenderOnce, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    fill, linear_color_stop, linear_gradient, point, px, quad, size, transparent_black,
};
use smallvec::SmallVec;

use crate::fonts::EndfieldFonts;
use crate::icons::{EndfieldIcon, endfield_icon};
use crate::motion::{
    FxTier, ef_active_sweep, ef_click_pulse_state, ef_click_recoil_px, ef_spring, snap_spring,
    toggle_spring,
};
use crate::primitives::paint_diagonal_slash_band;
use crate::tokens::EndfieldTokens;
use crate::topo::{TopoStyle, paint_topographic_contours};

type ClickCallback = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type ToggleCallback = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// 3D point in world/stage units (`+x` right, `+y` up, `+z` toward camera).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
}

/// Lightweight perspective/isometric 3D stage camera for GPUI `Canvas` holograms.
///
/// Caches `(sin_yaw, cos_yaw, sin_pitch, cos_pitch)` so projecting vertices costs
/// zero trig calls (~4 ns/vertex) with zero heap allocations and NaN/Inf guards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera3D {
    pub origin: Point<Pixels>,
    pub scale: f32,
    yaw_rad: f32,
    pitch_rad: f32,
    sin_yaw: f32,
    cos_yaw: f32,
    sin_pitch: f32,
    cos_pitch: f32,
    pub perspective: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Camera3D {
    #[inline]
    fn from_angles(
        origin: Point<Pixels>,
        scale: f32,
        yaw_rad: f32,
        pitch_rad: f32,
        perspective: f32,
    ) -> Self {
        let (sin_yaw, cos_yaw) = yaw_rad.sin_cos();
        let (sin_pitch, cos_pitch) = pitch_rad.sin_cos();
        Self {
            origin,
            scale: scale.max(1.0),
            yaw_rad,
            pitch_rad,
            sin_yaw,
            cos_yaw,
            sin_pitch,
            cos_pitch,
            perspective,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }

    /// Standard Endfield 3/4 architectural bay camera centered on `origin`.
    pub fn architectural(origin: Point<Pixels>, scale: f32) -> Self {
        Self::from_angles(origin, scale, -0.58, 0.44, 11.0)
    }

    /// Slightly steeper top-down cutaway camera matching `//CONTROL NEXUS`.
    pub fn nexus_cutaway(origin: Point<Pixels>, scale: f32) -> Self {
        Self::from_angles(origin, scale, -0.46, 0.56, 12.5)
    }

    /// Current camera yaw in radians.
    #[inline]
    pub const fn yaw_rad(&self) -> f32 {
        self.yaw_rad
    }

    /// Current camera pitch in radians.
    #[inline]
    pub const fn pitch_rad(&self) -> f32 {
        self.pitch_rad
    }

    /// Update camera yaw/pitch angles and refresh cached trig values.
    #[inline]
    pub fn set_angles(&mut self, yaw_rad: f32, pitch_rad: f32) {
        self.yaw_rad = yaw_rad;
        self.pitch_rad = pitch_rad.clamp(0.12, 1.25);
        let (sy, cy) = self.yaw_rad.sin_cos();
        let (sp, cp) = self.pitch_rad.sin_cos();
        self.sin_yaw = sy;
        self.cos_yaw = cy;
        self.sin_pitch = sp;
        self.cos_pitch = cp;
    }

    /// Apply subtle finite pointer parallax / camera dolly offset (radians / world units).
    #[inline]
    pub fn with_offset(mut self, d_yaw: f32, d_pitch: f32, pan_x: f32, pan_y: f32) -> Self {
        self.set_angles(self.yaw_rad + d_yaw, self.pitch_rad + d_pitch);
        self.pan_x += pan_x;
        self.pan_y += pan_y;
        self
    }

    /// Rotate world coordinates into camera space `(cx, cy, depth)` using cached trig.
    #[inline]
    pub fn to_view(&self, p: Vec3) -> (f32, f32, f32) {
        let wx = p.x - self.pan_x;
        let wy = p.y - self.pan_y;
        let wz = p.z;
        let rx = wx * self.cos_yaw + wz * self.sin_yaw;
        let rz = -wx * self.sin_yaw + wz * self.cos_yaw;
        let ry = wy * self.cos_pitch - rz * self.sin_pitch;
        let depth = wy * self.sin_pitch + rz * self.cos_pitch;
        (rx, ry, depth)
    }

    /// Project a 3D world point to window-space `Point<Pixels>` and return `(screen_pt, depth)`.
    #[inline]
    pub fn project(&self, p: Vec3) -> (Point<Pixels>, f32) {
        let (rx, ry, depth) = self.to_view(p);
        let denom = (self.perspective - depth).max(1.25);
        let k = self.perspective / denom;
        let ox: f32 = self.origin.x.into();
        let oy: f32 = self.origin.y.into();
        let sx = ox + rx * self.scale * k;
        let sy = oy - ry * self.scale * k;
        if sx.is_finite() && sy.is_finite() {
            (point(px(sx), px(sy)), depth)
        } else {
            (self.origin, 0.0)
        }
    }
}

/// Visual options for a 3D architectural studio cyclorama stage.
#[derive(Clone, Copy, Debug)]
pub struct CycloramaStyle {
    /// Horizontal camera-dolly shift (pixels) animated during module/unit switches.
    pub camera_pan_x: f32,
    /// Subtle vertical camera offset (pixels) from finite pointer parallax.
    pub parallax_y: f32,
    /// Draw the signature bold diagonal industrial-yellow architectural slash on the right flank
    /// (as seen on Endfield `Overview`).
    pub diagonal_yellow_slash: bool,
    /// Draw a tilted 3D curved yellow calibration arc sweeping across the floor
    /// (as seen on Endfield `Ability Matrix`).
    pub tilted_yellow_arc: bool,
    /// Number of elliptical floor calibration pads (`0..=4`) to paint on the floor plane.
    pub floor_pads: u8,
    /// Active floor pad index (`0..floor_pads`) highlighted in protocol yellow.
    pub active_pad: u8,
    /// Paint subtle organic topographic contour isolines (`等高线`) across the cyclorama stage.
    pub topographic_contours: bool,
}

impl Default for CycloramaStyle {
    fn default() -> Self {
        Self {
            camera_pan_x: 0.0,
            parallax_y: 0.0,
            diagonal_yellow_slash: true,
            tilted_yellow_arc: false,
            floor_pads: 4,
            active_pad: 0,
            topographic_contours: false,
        }
    }
}

fn fill_poly(window: &mut Window, pts: &[Point<Pixels>], color: impl Into<gpui_kit::Background>) {
    if pts.len() < 3 {
        return;
    }
    let mut b = PathBuilder::fill();
    b.move_to(pts[0]);
    for &p in &pts[1..] {
        b.line_to(p);
    }
    b.close();
    if let Ok(path) = b.build() {
        window.paint_path(path, color.into());
    }
}

fn stroke_poly(
    window: &mut Window,
    pts: &[Point<Pixels>],
    closed: bool,
    width: f32,
    color: Hsla,
) {
    if pts.len() < 2 || !width.is_finite() || width <= 0.0 {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(pts[0]);
    for &p in &pts[1..] {
        b.line_to(p);
    }
    if closed {
        b.close();
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// Paint an elliptical floor ring projected in perspective around `(cx, cy)`.
pub fn paint_perspective_ellipse(
    window: &mut Window,
    center: Point<Pixels>,
    rx: f32,
    ry: f32,
    stroke_w: f32,
    color: Hsla,
    segments: usize,
) {
    if !rx.is_finite() || !ry.is_finite() || rx <= 1.0 || ry <= 1.0 || segments < 8 {
        return;
    }
    let cx: f32 = center.x.into();
    let cy: f32 = center.y.into();
    let mut b = PathBuilder::stroke(px(stroke_w.max(0.5)));
    for i in 0..=segments {
        let a = (i as f32 / segments as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + rx * a.cos()), px(cy + ry * a.sin()));
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// Paint a partial elliptical arc on the perspective floor plane.
#[allow(clippy::too_many_arguments)]
pub fn paint_perspective_arc(
    window: &mut Window,
    center: Point<Pixels>,
    rx: f32,
    ry: f32,
    start_deg: f32,
    end_deg: f32,
    stroke_w: f32,
    color: Hsla,
    segments: usize,
) {
    if !rx.is_finite() || !ry.is_finite() || rx <= 1.0 || ry <= 1.0 || segments < 4 {
        return;
    }
    let cx: f32 = center.x.into();
    let cy: f32 = center.y.into();
    let mut b = PathBuilder::stroke(px(stroke_w.max(0.5)));
    for i in 0..=segments {
        let deg = start_deg + (end_deg - start_deg) * (i as f32 / segments as f32);
        let rad = deg.to_radians();
        let pt = point(px(cx + rx * rad.cos()), px(cy + ry * rad.sin()));
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CycloramaCacheKey {
    ox: i32,
    oy: i32,
    w: i32,
    h: i32,
    is_dark: bool,
    accent_u32: u32,
    pan_q: i32,
    py_q: i32,
    diagonal_yellow_slash: bool,
    tilted_yellow_arc: bool,
    floor_pads: u8,
    active_pad: u8,
}

impl CycloramaCacheKey {
    fn from_params(bounds: Bounds<Pixels>, tokens: &EndfieldTokens, style: CycloramaStyle) -> Self {
        let ox: f32 = bounds.origin.x.into();
        let oy: f32 = bounds.origin.y.into();
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        let rgba: Rgba = tokens.accent_yellow.into();
        let accent_u32 = u32::from_be_bytes([
            (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8,
        ]);
        let pan = style.camera_pan_x.clamp(-240.0, 240.0);
        let py = style.parallax_y.clamp(-28.0, 28.0);
        Self {
            ox: ox.round() as i32,
            oy: oy.round() as i32,
            w: w.round() as i32,
            h: h.round() as i32,
            is_dark: tokens.is_dark,
            accent_u32,
            pan_q: (pan * 4.0).round() as i32,
            py_q: (py * 4.0).round() as i32,
            diagonal_yellow_slash: style.diagonal_yellow_slash,
            tilted_yellow_arc: style.tilted_yellow_arc,
            floor_pads: style.floor_pads.min(4),
            active_pad: style.active_pad,
        }
    }
}

type CachedCycloramaPaths = Arc<Vec<(Path<Pixels>, Background)>>;

#[derive(Default)]
struct CycloramaPathCache {
    entries: SmallVec<[(CycloramaCacheKey, CachedCycloramaPaths); 4]>,
}

impl CycloramaPathCache {
    fn get_or_build(
        &mut self,
        key: CycloramaCacheKey,
        build: impl FnOnce() -> Vec<(Path<Pixels>, Background)>,
    ) -> CachedCycloramaPaths {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            if pos > 0 {
                let hit = self.entries.remove(pos);
                self.entries.insert(0, hit);
            }
            return self.entries[0].1.clone();
        }
        let built = Arc::new(build());
        if self.entries.len() >= 4 {
            self.entries.pop();
        }
        self.entries.insert(0, (key, built.clone()));
        built
    }
}

fn push_ellipse_subpath(
    b: &mut PathBuilder,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    segs: usize,
) {
    for s in 0..=segs {
        let a = (s as f32 / segs as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + rx * a.cos()), px(cy + ry * a.sin()));
        if s == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
}

fn build_arc_path(
    center: (f32, f32),
    radii: (f32, f32),
    angles_deg: (f32, f32),
    stroke_w: f32,
    segments: usize,
) -> Option<Path<Pixels>> {
    let (cx, cy) = center;
    let (rx, ry) = radii;
    let (start_deg, end_deg) = angles_deg;
    if !rx.is_finite() || !ry.is_finite() || rx <= 1.0 || ry <= 1.0 || segments < 4 {
        return None;
    }
    let mut b = PathBuilder::stroke(px(stroke_w.max(0.5)));
    for i in 0..=segments {
        let deg = start_deg + (end_deg - start_deg) * (i as f32 / segments as f32);
        let rad = deg.to_radians();
        let pt = point(px(cx + rx * rad.cos()), px(cy + ry * rad.sin()));
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    b.build().ok()
}

fn build_cyclorama_paths(
    bounds: Bounds<Pixels>,
    tokens: &EndfieldTokens,
    style: CycloramaStyle,
) -> Vec<(Path<Pixels>, Background)> {
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let pan = style.camera_pan_x.clamp(-240.0, 240.0);
    let py = style.parallax_y.clamp(-28.0, 28.0);
    let horizon_y = oy + h * 0.56 + py * 0.45;

    let mut out: Vec<(Path<Pixels>, Background)> = Vec::with_capacity(16);

    // 1. Subtle architectural wall grid mullions (batched into 1 Path)
    let wall_line = if tokens.is_dark {
        gpui_kit::hsla(0.0, 0.0, 1.0, 0.045)
    } else {
        gpui_kit::hsla(0.0, 0.0, 0.08, 0.08)
    };
    let wall_accent = if tokens.is_dark {
        gpui_kit::hsla(0.0, 0.0, 1.0, 0.08)
    } else {
        gpui_kit::hsla(0.0, 0.0, 0.08, 0.13)
    };
    {
        let mut wall_grid = PathBuilder::stroke(px(1.0));
        for i in -5..=5 {
            let frac = i as f32 / 5.0;
            let top_x = ox + w * 0.5 + frac * w * 0.58 + pan * 0.35;
            let bot_x = ox + w * 0.5 + frac * w * 0.52 + pan * 0.35;
            wall_grid.move_to(point(px(top_x), px(oy)));
            wall_grid.line_to(point(px(bot_x), px(horizon_y)));
        }
        for row in 1..=3 {
            let ry = oy + (horizon_y - oy) * (row as f32 / 4.0);
            wall_grid.move_to(point(px(ox), px(ry)));
            wall_grid.line_to(point(px(ox + w), px(ry)));
        }
        if let Ok(path) = wall_grid.build() {
            out.push((path, wall_line.into()));
        }
    }
    // Cyclorama horizon fold hairline
    {
        let mut horizon = PathBuilder::stroke(px(1.0));
        horizon.move_to(point(px(ox), px(horizon_y)));
        horizon.line_to(point(px(ox + w), px(horizon_y)));
        if let Ok(path) = horizon.build() {
            out.push((path, wall_accent.into()));
        }
    }

    // 2. Perspective converging floor rays (batched into 1 Path) + concentric arcs
    let floor_line = if tokens.is_dark {
        gpui_kit::hsla(0.0, 0.0, 1.0, 0.06)
    } else {
        gpui_kit::hsla(0.0, 0.0, 0.08, 0.11)
    };
    let vanish_x = ox + w * 0.44 + pan * 0.25;
    let vanish_y = horizon_y - h * 0.18;
    {
        let mut floor_rays = PathBuilder::stroke(px(1.0));
        let t = (horizon_y - vanish_y) / ((oy + h) - vanish_y).max(1.0);
        for i in -6..=6 {
            let bx = ox + w * 0.44 + (i as f32) * (w * 0.16) + pan * 0.9;
            let hx = vanish_x + (bx - vanish_x) * t;
            floor_rays.move_to(point(px(hx), px(horizon_y)));
            floor_rays.line_to(point(px(bx), px(oy + h)));
        }
        if let Ok(path) = floor_rays.build() {
            out.push((path, floor_line.into()));
        }
    }

    let arc_cx = ox + w * 0.40 + pan * 0.8;
    let arc_cy = horizon_y + h * 0.24;
    for &(rx_mul, ry_mul, alpha_mul) in &[
        (0.24_f32, 0.10_f32, 1.3_f32),
        (0.42, 0.18, 1.0),
        (0.64, 0.28, 0.8),
        (0.88, 0.39, 0.55),
    ] {
        let rx = w * rx_mul;
        let ry = h * ry_mul;
        if rx > 1.0 && ry > 1.0 {
            let mut ring = PathBuilder::stroke(px(1.0));
            push_ellipse_subpath(&mut ring, arc_cx, arc_cy, rx, ry, 64);
            if let Ok(path) = ring.build() {
                out.push((
                    path,
                    floor_line.alpha((floor_line.a * alpha_mul).min(0.22)).into(),
                ));
            }
        }
    }

    // 3. Optional bold diagonal industrial-yellow architectural slash
    if style.diagonal_yellow_slash {
        let slash_alpha = if tokens.is_dark { 0.86 } else { 0.92 };
        let slash_pts = [
            point(px(ox + w * 0.89 + pan * 0.2), px(oy)),
            point(px(ox + w * 1.03 + pan * 0.2), px(oy)),
            point(px(ox + w * 0.79 + pan * 0.2), px(oy + h)),
            point(px(ox + w * 0.67 + pan * 0.2), px(oy + h)),
        ];
        let mut fill_b = PathBuilder::fill();
        fill_b.move_to(slash_pts[0]);
        for &p in &slash_pts[1..] {
            fill_b.line_to(p);
        }
        fill_b.close();
        if let Ok(path) = fill_b.build() {
            out.push((
                path,
                linear_gradient(
                    160.0,
                    linear_color_stop(tokens.accent_yellow.alpha(slash_alpha), 0.0),
                    linear_color_stop(tokens.accent_low.alpha(slash_alpha * 0.52), 1.0),
                ),
            ));
        }
        let mut edge_b = PathBuilder::stroke(px(1.5));
        edge_b.move_to(slash_pts[0]);
        edge_b.line_to(slash_pts[3]);
        if let Ok(path) = edge_b.build() {
            out.push((path, tokens.accent_high.alpha(0.65).into()));
        }
    }

    // 4. Optional tilted 3D curved yellow calibration arc
    if style.tilted_yellow_arc {
        let scx = ox + w * 0.22 + pan * 0.5;
        let scy = oy + h * 1.04;
        let r_in_x = w * 0.30;
        let r_out_x = w * 0.52;
        let r_in_y = h * 0.56;
        let r_out_y = h * 0.94;
        let mut band = PathBuilder::fill();
        let steps = 40;
        let start_deg = -78.0_f32;
        let end_deg = -10.0_f32;
        for i in 0..=steps {
            let rad = (start_deg + (end_deg - start_deg) * (i as f32 / steps as f32)).to_radians();
            let p = point(px(scx + r_out_x * rad.cos()), px(scy + r_out_y * rad.sin()));
            if i == 0 {
                band.move_to(p);
            } else {
                band.line_to(p);
            }
        }
        for i in (0..=steps).rev() {
            let rad = (start_deg + (end_deg - start_deg) * (i as f32 / steps as f32)).to_radians();
            let p = point(px(scx + r_in_x * rad.cos()), px(scy + r_in_y * rad.sin()));
            band.line_to(p);
        }
        band.close();
        if let Ok(path) = band.build() {
            out.push((
                path,
                linear_gradient(
                    120.0,
                    linear_color_stop(tokens.accent_yellow.alpha(0.26), 0.0),
                    linear_color_stop(tokens.accent_low.alpha(0.10), 1.0),
                ),
            ));
        }
        if let Some(p) = build_arc_path(
            (scx, scy),
            (r_out_x, r_out_y),
            (start_deg, end_deg),
            2.0,
            40,
        ) {
            out.push((p, tokens.accent_yellow.alpha(0.75).into()));
        }
        if let Some(p) = build_arc_path(
            (scx, scy),
            (r_in_x, r_in_y),
            (start_deg, end_deg),
            1.2,
            40,
        ) {
            out.push((p, tokens.accent_yellow.alpha(0.45).into()));
        }
    }

    // 5. Elliptical double-ring floor calibration pads (01..04; inactive rings batched)
    let pads = style.floor_pads.min(4);
    if pads > 0 {
        let base_y = horizon_y + h * 0.25 + py * 0.35;
        let inactive_col = if tokens.is_dark {
            gpui_kit::hsla(0.0, 0.0, 1.0, 0.16)
        } else {
            gpui_kit::hsla(0.0, 0.0, 0.12, 0.26)
        };
        let mut inactive_outer = PathBuilder::stroke(px(1.0));
        let mut inactive_inner = PathBuilder::stroke(px(0.8));
        let mut has_inactive = false;

        for i in 0..pads {
            let t = if pads == 1 {
                0.5
            } else {
                i as f32 / (pads - 1) as f32
            };
            let cx = ox + w * (0.17 + t * 0.44) + pan * 0.75;
            let cy = base_y + (t - 0.5).abs() * 18.0;
            if i == style.active_pad {
                let rx = 74.0;
                let ry = 23.0;
                let ring_col = tokens
                    .accent_ink
                    .alpha(if tokens.is_dark { 0.85 } else { 0.90 });
                let mut outer = PathBuilder::stroke(px(1.6));
                push_ellipse_subpath(&mut outer, cx, cy, rx, ry, 40);
                if let Ok(path) = outer.build() {
                    out.push((path, ring_col.into()));
                }
                let mut inner = PathBuilder::stroke(px(0.8));
                push_ellipse_subpath(&mut inner, cx, cy, rx * 0.84, ry * 0.84, 32);
                if let Ok(path) = inner.build() {
                    out.push((path, ring_col.alpha(ring_col.a * 0.55).into()));
                }
            } else {
                push_ellipse_subpath(&mut inactive_outer, cx, cy, 56.0, 17.0, 40);
                push_ellipse_subpath(&mut inactive_inner, cx, cy, 56.0 * 0.84, 17.0 * 0.84, 32);
                has_inactive = true;
            }
        }

        if has_inactive {
            if let Ok(path) = inactive_outer.build() {
                out.push((path, inactive_col.into()));
            }
            if let Ok(path) = inactive_inner.build() {
                out.push((path, inactive_col.alpha(inactive_col.a * 0.55).into()));
            }
        }
    }

    out
}

fn paint_cyclorama_stage_with_cache(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    tokens: &EndfieldTokens,
    style: CycloramaStyle,
    cache: Option<&RefCell<CycloramaPathCache>>,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w <= 8.0 || h <= 8.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let pan = style.camera_pan_x.clamp(-240.0, 240.0);
    let py = style.parallax_y.clamp(-28.0, 28.0);

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // 1. Studio Cyclorama vertical lighting gradient (pure paint_quad batch)
        let (wall_top, horizon_mid, floor_bot) = if tokens.is_dark {
            (
                gpui_kit::hsla(42.0 / 360.0, 0.02, 0.135, 1.0), // warm neutral architectural graphite overhead
                gpui_kit::hsla(42.0 / 360.0, 0.02, 0.105, 1.0), // horizon cyclorama curve
                gpui_kit::hsla(42.0 / 360.0, 0.02, 0.065, 1.0), // deep warm obsidian bay floor
            )
        } else {
            (
                gpui_kit::hsla(210.0 / 360.0, 0.06, 0.87, 1.0), // bright Endfield studio upper cyclorama
                gpui_kit::hsla(210.0 / 360.0, 0.05, 0.78, 1.0), // mid mist band
                gpui_kit::hsla(210.0 / 360.0, 0.06, 0.58, 1.0), // studio floor shadow falloff
            )
        };

        let horizon_y = oy + h * 0.56 + py * 0.45;
        let upper_h = (horizon_y - oy).clamp(1.0, h);
        window.paint_quad(fill(
            Bounds::new(bounds.origin, size(px(w), px(upper_h))),
            linear_gradient(
                180.0,
                linear_color_stop(wall_top, 0.0),
                linear_color_stop(horizon_mid, 1.0),
            ),
        ));
        let lower_h = (oy + h - horizon_y).max(1.0);
        window.paint_quad(fill(
            Bounds::new(point(px(ox), px(horizon_y)), size(px(w), px(lower_h))),
            linear_gradient(
                180.0,
                linear_color_stop(horizon_mid, 0.0),
                linear_color_stop(floor_bot, 1.0),
            ),
        ));

        // 2. Single contiguous PrimitiveBatch::Paths (optional topo contours + ALL cached cyclorama paths,
        //    ZERO paint_quad calls interleaved -> 1 single MSAA pass for the entire 3D backdrop!)
        if style.topographic_contours {
            let mut topo = TopoStyle::subtle(tokens);
            topo.offset_x = (pan / w.max(1.0)) * 0.25;
            topo.offset_y = (py / h.max(1.0)) * 0.25;
            topo.scale = 1.06;
            paint_topographic_contours(window, bounds, tokens, topo);
        }

        if let Some(cache_cell) = cache {
            let key = CycloramaCacheKey::from_params(bounds, tokens, style);
            let paths = cache_cell
                .borrow_mut()
                .get_or_build(key, || build_cyclorama_paths(bounds, tokens, style));
            for (path, bg) in paths.iter() {
                window.paint_path(path.clone(), *bg);
            }
        } else {
            let paths = build_cyclorama_paths(bounds, tokens, style);
            for (path, bg) in paths {
                window.paint_path(path, bg);
            }
        }
    });
}

/// Paint the full *Arknights: Endfield* 3D Architectural Studio Cyclorama backdrop.
///
/// Renders studio lighting gradient, receding perspective wall mullions, sweeping
/// concentric floor arcs, elliptical calibration pads, and optional diagonal yellow
/// structural slash or Ability Matrix tilted sweep arc — in 1 contiguous path batch.
pub fn paint_cyclorama_stage(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    tokens: &EndfieldTokens,
    style: CycloramaStyle,
) {
    paint_cyclorama_stage_with_cache(window, bounds, tokens, style, None);
}

/// Paint a translucent glowing 3D volumetric prism/block in world coordinates
/// (`[x0..x1] × [y0..y1] × [z0..z1]`) with floor shadow, shaded faces, top specular catchlight,
/// and crisp holographic wireframe rim.
#[allow(clippy::too_many_arguments)]
pub fn paint_volumetric_box(
    window: &mut Window,
    cam: &Camera3D,
    center: Vec3,
    half_extents: Vec3,
    base_color: Hsla,
    fill_alpha: f32,
    edge_alpha: f32,
    cast_floor_shadow: bool,
) {
    let x0 = center.x - half_extents.x;
    let x1 = center.x + half_extents.x;
    let y0 = center.y - half_extents.y;
    let y1 = center.y + half_extents.y;
    let z0 = center.z - half_extents.z;
    let z1 = center.z + half_extents.z;

    if cast_floor_shadow {
        let s0 = cam.project(Vec3::new(x0 + 0.08, 0.0, z0 - 0.08)).0;
        let s1 = cam.project(Vec3::new(x1 + 0.08, 0.0, z0 - 0.08)).0;
        let s2 = cam.project(Vec3::new(x1 + 0.08, 0.0, z1 - 0.08)).0;
        let s3 = cam.project(Vec3::new(x0 + 0.08, 0.0, z1 - 0.08)).0;
        fill_poly(window, &[s0, s1, s2, s3], gpui_kit::hsla(0.0, 0.0, 0.0, 0.24));
    }

    // 7 visible projected corners (back-bottom corner is occluded)
    let b10 = cam.project(Vec3::new(x1, y0, z0)).0;
    let b11 = cam.project(Vec3::new(x1, y0, z1)).0;
    let b01 = cam.project(Vec3::new(x0, y0, z1)).0;

    let t00 = cam.project(Vec3::new(x0, y1, z0)).0;
    let t10 = cam.project(Vec3::new(x1, y1, z0)).0;
    let t11 = cam.project(Vec3::new(x1, y1, z1)).0;
    let t01 = cam.project(Vec3::new(x0, y1, z1)).0;

    let a = fill_alpha.clamp(0.02, 0.96);
    let ea = edge_alpha.clamp(0.05, 1.0);

    // Front-left face (+z face) — mid illumination
    let left_col = gpui_kit::hsla(
        base_color.h,
        base_color.s,
        (base_color.l * 0.74).clamp(0.05, 0.95),
        a * 0.88,
    );
    fill_poly(window, &[b01, b11, t11, t01], left_col);

    // Front-right face (+x face) — deeper shadow side for clear 3D form separation
    let right_col = gpui_kit::hsla(
        base_color.h,
        base_color.s,
        (base_color.l * 0.50).clamp(0.03, 0.90),
        a * 0.94,
    );
    fill_poly(window, &[b11, b10, t10, t11], right_col);

    // Top specular face (+y face) — brightest catchlight plane
    let top_hi = gpui_kit::hsla(
        base_color.h,
        (base_color.s * 0.90).clamp(0.0, 1.0),
        (base_color.l * 1.18 + 0.08).clamp(0.10, 0.96),
        (a * 1.08).min(0.98),
    );
    let top_lo = gpui_kit::hsla(
        base_color.h,
        base_color.s,
        (base_color.l * 0.92).clamp(0.08, 0.92),
        a * 0.92,
    );
    fill_poly(
        window,
        &[t00, t10, t11, t01],
        linear_gradient(
            135.0,
            linear_color_stop(top_hi, 0.0),
            linear_color_stop(top_lo, 1.0),
        ),
    );

    // Holographic glowing edges (bright top rim + subtle vertical pillars)
    let edge_hi = gpui_kit::hsla(
        base_color.h,
        (base_color.s * 0.85).clamp(0.0, 1.0),
        (base_color.l + 0.25).clamp(0.45, 0.98),
        ea,
    );
    let edge_dim = edge_hi.alpha(ea * 0.45);
    stroke_poly(window, &[t00, t10, t11, t01], true, 1.15, edge_hi);
    stroke_poly(window, &[b11, t11], false, 1.0, edge_hi.alpha(ea * 0.72));
    {
        let mut dim_edges = PathBuilder::stroke(px(0.9));
        dim_edges.move_to(b01);
        dim_edges.line_to(t01);
        dim_edges.move_to(b10);
        dim_edges.line_to(t10);
        dim_edges.move_to(b01);
        dim_edges.line_to(b11);
        dim_edges.line_to(b10);
        if let Ok(path) = dim_edges.build() {
            window.paint_path(path, edge_dim);
        }
    }
}

/// Paint a crisp dotted orthogonal leader line connecting a 3D projected anchor point
/// to a floating HUD callout tag (`//CONTROL NEXUS` style) using pure GPU-instanced
/// `paint_quad`s — **0 `paint_path`, 0 MSAA** (never fragments path batches!).
pub fn paint_dotted_leader(
    window: &mut Window,
    anchor: Point<Pixels>,
    elbow: Point<Pixels>,
    end: Point<Pixels>,
    color: Hsla,
) {
    let paint_dotted_seg = |window: &mut Window, p0: Point<Pixels>, p1: Point<Pixels>| {
        let x0: f32 = p0.x.into();
        let y0: f32 = p0.y.into();
        let x1: f32 = p1.x.into();
        let y1: f32 = p1.y.into();
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return;
        }
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = dx.hypot(dy);
        if len < 1.0 {
            return;
        }
        if dy.abs() < 0.75 {
            // Horizontal axis-aligned dashed segment: crisp 2.5×1.2px dashes every 5.5px
            let dir = dx.signum();
            let step = 5.5_f32;
            let count = ((len / step).floor() as usize + 1).min(180);
            for i in 0..count {
                let d0 = i as f32 * step;
                let seg_len = (len - d0).min(2.5);
                if seg_len <= 0.4 {
                    break;
                }
                let sx = if dir >= 0.0 {
                    x0 + d0
                } else {
                    x0 - d0 - seg_len
                };
                window.paint_quad(fill(
                    Bounds::new(point(px(sx), px(y0 - 0.6)), size(px(seg_len), px(1.2))),
                    color,
                ));
            }
        } else if dx.abs() < 0.75 {
            // Vertical axis-aligned dashed segment: crisp 1.2×2.5px dashes every 5.5px
            let dir = dy.signum();
            let step = 5.5_f32;
            let count = ((len / step).floor() as usize + 1).min(180);
            for i in 0..count {
                let d0 = i as f32 * step;
                let seg_len = (len - d0).min(2.5);
                if seg_len <= 0.4 {
                    break;
                }
                let sy = if dir >= 0.0 {
                    y0 + d0
                } else {
                    y0 - d0 - seg_len
                };
                window.paint_quad(fill(
                    Bounds::new(point(px(x0 - 0.6), px(sy)), size(px(1.2), px(seg_len))),
                    color,
                ));
            }
        } else {
            // Diagonal dotted leader segment: crisp 1.8×1.8px rounded dots every 5.0px
            let step = 5.0_f32;
            let count = ((len / step).floor() as usize + 1).min(180);
            let ux = dx / len;
            let uy = dy / len;
            let dot_corners = Corners::all(px(0.9));
            for i in 0..count {
                let dist = (i as f32 * step).min(len);
                let cx = x0 + ux * dist;
                let cy = y0 + uy * dist;
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(cx - 0.9), px(cy - 0.9)), size(px(1.8), px(1.8))),
                        color,
                    )
                    .corner_radii(dot_corners),
                );
            }
        }
    };

    paint_dotted_seg(window, anchor, elbow);
    paint_dotted_seg(window, elbow, end);

    // Glowing anchor dot at 3D target
    let ax: f32 = anchor.x.into();
    let ay: f32 = anchor.y.into();
    if ax.is_finite() && ay.is_finite() {
        window.paint_quad(
            fill(
                Bounds::new(point(px(ax - 3.5), px(ay - 3.5)), size(px(7.0), px(7.0))),
                color.alpha(0.28),
            )
            .corner_radii(Corners::all(px(3.5))),
        );
        window.paint_quad(
            fill(
                Bounds::new(point(px(ax - 2.0), px(ay - 2.0)), size(px(4.0), px(4.0))),
                color,
            )
            .corner_radii(Corners::all(px(2.0))),
        );
    }
}

// ============================================================================
// Signature Endfield Capsule CTA (`[ ───●   Label   (◎) ]`)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PillVariant {
    #[default]
    Yellow,
    CeramicWhite,
    DarkGlass,
    Danger,
}

/// Strict 1:1 replica of `EndfieldHUD/Sources/HUDDesignButtons.swift::HUDPill` (lines 180–241):
/// 3-layer concentric matte architectural bezel (1px outer hairline → 2px recessed moat →
/// 38px matte pill plate), left 1px leader line, `HarmonyOS Sans Medium 14px` label, and
/// right `28×28px` solid glyph disc (scaling crisply on hover). Zero glossy drop-shadow glow.
#[derive(IntoElement)]
pub struct EndfieldPillButton {
    id: ElementId,
    label: SharedString,
    badge: SharedString,
    icon: Option<EndfieldIcon>,
    variant: PillVariant,
    disabled: bool,
    loading: bool,
    on_click: Option<ClickCallback>,
}

impl EndfieldPillButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            badge: "→".into(),
            icon: None,
            variant: PillVariant::Yellow,
            disabled: false,
            loading: false,
            on_click: None,
        }
    }

    pub fn variant(mut self, variant: PillVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn yellow(mut self) -> Self {
        self.variant = PillVariant::Yellow;
        self
    }

    pub fn ceramic(mut self) -> Self {
        self.variant = PillVariant::CeramicWhite;
        self
    }

    pub fn dark_glass(mut self) -> Self {
        self.variant = PillVariant::DarkGlass;
        self
    }

    pub fn danger(mut self) -> Self {
        self.variant = PillVariant::Danger;
        self
    }

    pub fn badge(mut self, glyph: impl Into<SharedString>) -> Self {
        self.badge = glyph.into();
        self
    }

    /// Sets a crisp geometric [`EndfieldIcon`] inside the right `28×28px` glyph disc.
    pub fn icon(mut self, icon: EndfieldIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Shows an active sweeping Endfield-yellow energy slash across the pill + rotating
    /// tactical arc around the right icon medallion (0 FPS the instant `loading == false`).
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for EndfieldPillButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = EndfieldTokens::try_global(cx)
            .copied()
            .unwrap_or_else(EndfieldTokens::alabaster);
        let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();
        let tier = FxTier::current(cx);
        let disabled = self.disabled;
        let loading = self.loading;
        let interactive = !disabled && !loading;

        let hover_id = ElementId::NamedChild(self.id.clone().into(), "ef-pill-hover".into());
        let hover_entity = window.use_keyed_state(hover_id, cx, |_, _| false);
        let is_hovered = *hover_entity.read(cx) && interactive;

        let hover_t = ef_spring(
            ElementId::NamedChild(self.id.clone().into(), "ef-pill-hover-t".into()),
            if is_hovered { 1.0_f32 } else { 0.0_f32 },
            snap_spring(),
            tier,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let click_pulse = ef_click_pulse_state(self.id.clone(), window, cx);
        let pulse_p = if interactive {
            click_pulse.sample(self.id.clone(), 300, tier, window, cx)
        } else {
            0.0
        };
        let load_phase = ef_active_sweep(
            loading,
            ElementId::NamedChild(self.id.clone().into(), "ef-pill-load".into()),
            1150,
            tier,
            window,
            cx,
        );

        let lerp_hsla = |a: Hsla, b: Hsla, t: f32| -> Hsla {
            gpui_kit::hsla(
                a.h + (b.h - a.h) * t,
                a.s + (b.s - a.s) * t,
                a.l + (b.l - a.l) * t,
                a.a + (b.a - a.a) * t,
            )
        };

        let moat_col: Hsla = if tokens.is_dark {
            gpui_kit::rgb(0x1D1D1D).into()
        } else {
            gpui_kit::rgb(0xD2D3CE).into()
        };

        // Verbatim HUDPill color system: matte inner plate + outer hairline ring (no plastic shadow)
        let (outer_ring, base_bg, hover_bg, ink, disc_bg, disc_fg): (
            Option<Hsla>,
            Hsla,
            Hsla,
            Hsla,
            Hsla,
            Hsla,
        ) = match self.variant {
            PillVariant::CeramicWhite => (
                Some(if tokens.is_dark {
                    gpui_kit::rgba(0xE2E0E1E6).into()
                } else {
                    gpui_kit::rgba(0x2A2A2AD9).into()
                }),
                gpui_kit::rgb(0xE2E0E1).into(),
                gpui_kit::rgb(0xFFFFFF).into(),
                gpui_kit::rgb(0x161616).into(),
                gpui_kit::rgb(0x1B1B1B).into(),
                gpui_kit::rgb(0xFFFFFF).into(),
            ),
            PillVariant::Yellow => (
                Some(if tokens.is_dark {
                    tokens.accent_yellow.alpha(0.90)
                } else {
                    tokens.accent_ink.alpha(0.90)
                }),
                gpui_kit::rgb(0xF2EA1D).into(),
                gpui_kit::rgb(0xFFFC6B).into(),
                gpui_kit::rgb(0x161616).into(),
                gpui_kit::rgb(0x1B1B1B).into(),
                tokens.accent_yellow,
            ),
            PillVariant::Danger => (
                Some(gpui_kit::rgba(0xE5383BE6).into()),
                gpui_kit::rgb(0xE2E0E1).into(),
                gpui_kit::rgb(0xFFFFFF).into(),
                gpui_kit::rgb(0x161616).into(),
                gpui_kit::rgb(0xE5383B).into(),
                gpui_kit::rgb(0xFFFFFF).into(),
            ),
            PillVariant::DarkGlass => (
                None,
                gpui_kit::rgba(0x4A4A4AE6).into(),
                gpui_kit::rgba(0x606060F2).into(),
                gpui_kit::rgb(0xECECEC).into(),
                gpui_kit::rgb(0xEDEDED).into(),
                gpui_kit::rgb(0x2A2A2A).into(),
            ),
        };

        let bg = lerp_hsla(base_bg, hover_bg, hover_t);
        let line_alpha = 0.40 + 0.35 * hover_t;
        let pulse_pop = if pulse_p > 0.0 {
            (pulse_p * std::f32::consts::PI).sin().max(0.0) * 1.6
        } else {
            0.0
        };
        let disc_px = (28.0 + 2.0 * hover_t + pulse_pop).min(30.5);
        let recoil_y = ef_click_recoil_px(pulse_p, 1.6);
        let lift_y = if interactive {
            -hover_t + recoil_y
        } else {
            0.0
        };
        let on_click = self.on_click;

        let click_flash = if pulse_p > 0.0 {
            (1.0 - pulse_p).powf(1.5)
        } else {
            0.0
        };

        // Crisp hover + click flash outer bezel illumination
        let illuminated_ring = outer_ring.map(|ring| {
            let base = if loading {
                lerp_hsla(ring, tokens.accent_yellow, 0.55)
            } else {
                ring
            };
            gpui_kit::hsla(
                base.h,
                base.s,
                (base.l + 0.12 * hover_t + 0.32 * click_flash).min(0.99),
                (base.a + (1.0 - base.a) * (hover_t.max(click_flash))).min(1.0),
            )
        });
        let glass_hover_border = if click_flash > 0.01 {
            lerp_hsla(
                gpui_kit::hsla(0.0, 0.0, 1.0, 0.16 + 0.44 * hover_t),
                tokens.accent_yellow,
                click_flash * 0.9,
            )
        } else if loading {
            tokens.accent_yellow.alpha(0.72)
        } else {
            gpui_kit::hsla(0.0, 0.0, 1.0, 0.16 + 0.44 * hover_t)
        };

        let slash_col = match self.variant {
            PillVariant::Yellow => gpui_kit::hsla(56.0 / 360.0, 1.0, 0.97, 1.0),
            PillVariant::Danger => gpui_kit::hsla(0.0, 1.0, 0.94, 1.0),
            PillVariant::CeramicWhite => gpui_kit::hsla(0.0, 0.0, 1.0, 1.0),
            PillVariant::DarkGlass => tokens.accent_yellow,
        };
        let medallion_bloom_col = match self.variant {
            PillVariant::Yellow => tokens.accent_high,
            PillVariant::Danger => gpui_kit::rgb(0xFF5A5E).into(),
            PillVariant::CeramicWhite => {
                if tokens.is_dark {
                    tokens.accent_yellow
                } else {
                    tokens.accent_ink
                }
            }
            PillVariant::DarkGlass => tokens.accent_yellow,
        };
        let load_slash_col = tokens.accent_yellow;
        let load_arc_col = match self.variant {
            PillVariant::Yellow => gpui_kit::rgb(0x161616).into(),
            PillVariant::Danger => gpui_kit::rgb(0xE5383B).into(),
            _ => tokens.accent_yellow,
        };

        let mut btn = BaseButton::new(self.id)
            .relative()
            .top(px(lift_y))
            .disabled(disabled)
            .when(disabled, |b| b.opacity(0.35))
            .when(interactive, |b| {
                b.cursor(CursorStyle::PointingHand)
                    .active(|s| s.top(px(1.5)).opacity(0.92))
            })
            .when(loading, |b| b.cursor(CursorStyle::Arrow));

        if interactive {
            let hover_ent = hover_entity.clone();
            btn = btn.on_hover(move |hovered, _, cx| {
                hover_ent.update(cx, |state, _| *state = *hovered);
            });
            let pulse_handle = click_pulse.clone();
            btn = btn.on_click(move |ev, window, cx| {
                pulse_handle.trigger(window, cx);
                if let Some(ref cb) = on_click {
                    cb(ev, window, cx);
                }
            });
        }

        // Layer 3: Inner 38px matte pill plate
        let inner_pill = h_flex()
            .relative()
            .overflow_hidden()
            .h(px(38.0))
            .min_w(px(152.0))
            .pl(px(16.0))
            .pr(px(5.0))
            .gap(px(10.0))
            .items_center()
            .justify_between()
            .rounded(px(19.0))
            .bg(bg)
            // Active `.loading(true)` sweeping Endfield-yellow energy slash (0 FPS when loading == false)
            .when(loading, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(19.0))
                        .overflow_hidden()
                        .child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |_, bounds, window, _| {
                                    let bw: f32 = bounds.size.width.into();
                                    let ox: f32 = bounds.origin.x.into();
                                    if let Some(phase) = load_phase {
                                        let wide = (bw * 0.34).clamp(26.0, 84.0);
                                        paint_diagonal_slash_band(
                                            window,
                                            bounds,
                                            px(0.),
                                            phase,
                                            wide,
                                            load_slash_col.alpha(0.36),
                                        );
                                        paint_diagonal_slash_band(
                                            window,
                                            bounds,
                                            px(0.),
                                            phase,
                                            (wide * 0.32).max(8.0),
                                            gpui_kit::hsla(56.0 / 360.0, 1.0, 0.96, 0.72),
                                        );
                                        // Crisp 2px bottom laser rail gliding inside the pill
                                        let seg_w = (bw * 0.34).clamp(24.0, 90.0);
                                        let raw_x = ox + (-seg_w + phase * (bw + seg_w));
                                        let x0 = raw_x.max(ox + 12.0);
                                        let x1 = (raw_x + seg_w).min(ox + bw - 12.0);
                                        if x1 > x0 + 0.5 {
                                            window.paint_quad(fill(
                                                Bounds::new(
                                                    point(px(x0), bounds.bottom() - px(2.0)),
                                                    size(px(x1 - x0), px(2.0)),
                                                ),
                                                load_arc_col.alpha(0.88),
                                            ));
                                        }
                                    } else {
                                        // Eco static loading underline
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(
                                                    bounds.origin.x + px(16.0),
                                                    bounds.bottom() - px(2.0),
                                                ),
                                                size(
                                                    px((bw - 32.0).max(8.0)),
                                                    px(2.0),
                                                ),
                                            ),
                                            load_arc_col.alpha(0.70),
                                        ));
                                    }
                                },
                            )
                            .size_full(),
                        ),
                )
            })
            // Self-contained 300ms Kinetic Click Shockwave: bright diagonal specular sweep + impact flash (0 FPS idle!)
            .when(pulse_p > 0.0, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(19.0))
                        .overflow_hidden()
                        .child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |_, bounds, window, _| {
                                    let bw: f32 = bounds.size.width.into();
                                    let impact_a = (1.0 - pulse_p).powi(2) * 0.24;
                                    if impact_a > 0.004 {
                                        window.paint_quad(
                                            fill(bounds, slash_col.alpha(impact_a))
                                                .corner_radii(Corners::all(px(19.0))),
                                        );
                                    }
                                    let sheen_env =
                                        (pulse_p * std::f32::consts::PI).sin().max(0.0).powf(0.75);
                                    if sheen_env > 0.01 {
                                        let outer_w = (bw * 0.36).clamp(28.0, 88.0);
                                        let core_w = (bw * 0.13).clamp(10.0, 26.0);
                                        paint_diagonal_slash_band(
                                            window,
                                            bounds,
                                            px(0.),
                                            pulse_p,
                                            outer_w,
                                            slash_col.alpha(0.32 * sheen_env),
                                        );
                                        paint_diagonal_slash_band(
                                            window,
                                            bounds,
                                            px(0.),
                                            pulse_p,
                                            core_w,
                                            slash_col.alpha(0.74 * sheen_env),
                                        );
                                    }
                                },
                            )
                            .size_full(),
                        ),
                )
            })
            // Left crisp 1px horizontal leader line (NO dot blob!)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(22.0))
                    .h(px(1.0))
                    .bg(ink.alpha(line_alpha)),
            )
            // Crisp HarmonyOS Sans Medium 14px label
            .child(
                div()
                    .relative()
                    .font(fonts.sans_font(FontWeight::MEDIUM))
                    .text_size(px(14.0))
                    .text_color(ink)
                    .child(self.label),
            )
            // Far-right 28×28px solid circular glyph disc + click ring bloom + loading tactical arc
            .child(
                div()
                    .relative()
                    .size(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    // Pulsing outer ring bloom around circular icon medallion on click OR rotating tactical arc while loading
                    .when(pulse_p > 0.0 || loading, |holder| {
                        holder.child(
                            div().absolute().inset(px(-6.0)).child(
                                canvas(
                                    |bounds, _, _| bounds,
                                    move |_, bounds, window, _| {
                                        let bx: f32 = bounds.origin.x.into();
                                        let by: f32 = bounds.origin.y.into();
                                        let bw: f32 = bounds.size.width.into();
                                        let bh: f32 = bounds.size.height.into();
                                        if !(bx.is_finite()
                                            && by.is_finite()
                                            && bw.is_finite()
                                            && bh.is_finite())
                                        {
                                            return;
                                        }
                                        let cx = bx + bw * 0.5;
                                        let cy = by + bh * 0.5;

                                        // 300ms expanding circular outline ring bloom around medallion on click (0 paint_path!)
                                        if pulse_p > 0.0 {
                                            let bloom_r = 14.0 + 6.5 * pulse_p;
                                            let bloom_a = (1.0 - pulse_p).powf(1.4) * 0.95;
                                            let bloom_w = (2.2 - 1.2 * pulse_p).max(0.8);
                                            window.paint_quad(quad(
                                                Bounds::new(
                                                    point(px(cx - bloom_r), px(cy - bloom_r)),
                                                    size(px(bloom_r * 2.0), px(bloom_r * 2.0)),
                                                ),
                                                Corners::all(px(999.)),
                                                transparent_black(),
                                                Edges::all(px(bloom_w)),
                                                medallion_bloom_col.alpha(bloom_a),
                                                BorderStyle::Solid,
                                            ));
                                        }

                                        // Circular halo track + orbiting tactical beacon dots while loading (0 paint_path!)
                                        if loading {
                                            let track_r = 15.5_f32;
                                            window.paint_quad(quad(
                                                Bounds::new(
                                                    point(px(cx - track_r), px(cy - track_r)),
                                                    size(px(track_r * 2.0), px(track_r * 2.0)),
                                                ),
                                                Corners::all(px(999.)),
                                                transparent_black(),
                                                Edges::all(px(1.4)),
                                                load_arc_col.alpha(if load_phase.is_some() {
                                                    0.30
                                                } else {
                                                    0.75
                                                }),
                                                BorderStyle::Solid,
                                            ));
                                            if let Some(phase) = load_phase {
                                                let head_rad =
                                                    (phase * 360.0 - 90.0).to_radians();
                                                for k in 0..5 {
                                                    let a = head_rad
                                                        - (k as f32) * 18.0_f32.to_radians();
                                                    let (sa, ca) = a.sin_cos();
                                                    let dot_d = 4.2 - (k as f32) * 0.55;
                                                    let dot_r = dot_d * 0.5;
                                                    let dot_a = (0.96 - (k as f32) * 0.18).max(0.18);
                                                    window.paint_quad(
                                                        fill(
                                                            Bounds::new(
                                                                point(
                                                                    px(cx + track_r * ca - dot_r),
                                                                    px(cy + track_r * sa - dot_r),
                                                                ),
                                                                size(px(dot_d), px(dot_d)),
                                                            ),
                                                            load_arc_col.alpha(dot_a),
                                                        )
                                                        .corner_radii(Corners::all(px(999.))),
                                                    );
                                                }
                                            }
                                        }
                                    },
                                )
                                .size_full(),
                            ),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .size(px(disc_px))
                            .rounded(px(disc_px * 0.5))
                            .bg(disc_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(self.icon, |medallion, icon| {
                                medallion.child(endfield_icon(icon, 14.0, disc_fg))
                            })
                            .when(self.icon.is_none(), |medallion| {
                                medallion
                                    .font(fonts.sans_font(FontWeight::BOLD))
                                    .text_size(px(12.0))
                                    .text_color(disc_fg)
                                    .child(self.badge)
                            }),
                    ),
            );

        // Layer 1 + Layer 2: 1px outer architectural hairline ring + 2px recessed dark moat
        if let Some(ring_col) = illuminated_ring {
            btn.child(
                div()
                    .p(px(2.0))
                    .rounded(px(22.0))
                    .bg(moat_col)
                    .border_1()
                    .border_color(ring_col)
                    .child(inner_pill),
            )
        } else {
            btn.child(inner_pill.border_1().border_color(glass_hover_border))
        }
    }
}

// ============================================================================
// EndfieldHUD Sharp Segmented Toggle (`[ OFF | ON ]` verbatim HUDToggle)
// ============================================================================

/// 1:1 verbatim replica of `EndfieldHUD/Sources/HUDDesignRows.swift::HUDToggle` (lines 138–202):
/// - Sharp `0px` corner radius `#202020` track with crisp `1px #393939` border (`88×26px`, or
///   `104×26px` when labels exceed 3 bytes / CJK)
/// - Left half = `off_label` (default `"OFF"`), right half = `on_label` (default `"ON"`)
/// - Sharp sliding rectangular knob gliding right when checked via `snap_spring`, transitioning
///   from `#8E8F8A` (OFF) to `#FFFA00` Protocol Yellow (ON)
/// - Signature pair of `5×5px` `#111111` L-shaped corner registration marks flanking the top-left
///   and top-right corners of the sliding knob.
#[derive(IntoElement)]
pub struct EndfieldCapsuleToggle {
    id: ElementId,
    checked: bool,
    on_label: SharedString,
    off_label: SharedString,
    on_change: Option<ToggleCallback>,
}

impl EndfieldCapsuleToggle {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            on_label: "ON".into(),
            off_label: "OFF".into(),
            on_change: None,
        }
    }

    pub fn labels(
        mut self,
        on_label: impl Into<SharedString>,
        off_label: impl Into<SharedString>,
    ) -> Self {
        self.on_label = on_label.into();
        self.off_label = off_label.into();
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for EndfieldCapsuleToggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();
        let tier = FxTier::current(cx);
        let next = !self.checked;
        let on_change = self.on_change;

        // 88px default ("OFF" | "ON"), 104px when either label exceeds 3 bytes (e.g. CJK "启用"/"禁用")
        let track_w: f32 = if self.on_label.len() > 3 || self.off_label.len() > 3 {
            104.0
        } else {
            88.0
        };
        let track_h: f32 = 26.0;
        let half_w: f32 = track_w * 0.5;
        let knob_w: f32 = half_w - 2.0;

        let hover_entity = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "hud-toggle-hover".into()),
            cx,
            |_, _| false,
        );
        let is_hovered = *hover_entity.read(cx);
        let hover_t = ef_spring(
            (self.id.clone(), "hud-toggle-hover-t"),
            if is_hovered { 1.0_f32 } else { 0.0_f32 },
            snap_spring(),
            tier,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        // Tactile spring-glide knob travel (stiffness = 480, damping = 32 physics)
        // from LEFT (OFF = 0.0) to RIGHT (ON = 1.0), settling cleanly to 0 FPS.
        let target_t = if self.checked { 1.0_f32 } else { 0.0_f32 };
        let raw_t = ef_spring(
            (self.id.clone(), "hud-toggle-knob"),
            target_t,
            toggle_spring(),
            tier,
            window,
            cx,
        );
        let knob_t = raw_t.clamp(0.0, 1.0);
        // Signed travel distance remaining (0.0 at rest -> 0 trail cost when settled!)
        let travel_delta = target_t - knob_t;
        // Allow subtle micro-overshoot travel while clamping strictly inside the 1px track walls.
        let knob_x: f32 = (2.0 + raw_t * (half_w - 2.0)).clamp(1.5, track_w - knob_w - 1.5);

        // Self-contained 260ms Click Energy Pulse (expanding micro-glow border flash + knob glint -> 0 FPS idle)
        let click_pulse = ef_click_pulse_state(self.id.clone(), window, cx);
        let pulse_p = click_pulse.sample(self.id.clone(), 260, tier, window, cx);
        let recoil_y = ef_click_recoil_px(pulse_p, 1.0);
        let checked = self.checked;

        // sRGB interpolation: #8E8F8A (OFF) -> #FFFA00 Protocol Yellow (ON)
        let knob_col: Hsla = gpui_kit::Rgba {
            r: (0x8E as f32 + (0xFF - 0x8E) as f32 * knob_t) / 255.0,
            g: (0x8F as f32 + (0xFA - 0x8F) as f32 * knob_t) / 255.0,
            b: (0x8A as f32 + (0x00 - 0x8A) as f32 * knob_t) / 255.0,
            a: 1.0,
        }
        .into();

        // Crisp 1px active yellow top specular edge catchlight + subtle hover rim illumination
        let knob_top_catchlight = gpui_kit::hsla(
            58.0 / 360.0,
            1.0,
            0.90,
            (0.18 + 0.62 * knob_t) + 0.14 * hover_t,
        );
        let knob_bottom_lip = gpui_kit::hsla(0.0, 0.0, 0.0, 0.22);

        // High-contrast 10px Bold labels: #111111 under knob, #909090 on uncovered dark half
        let lerp_grey = |t: f32| -> Hsla {
            let v = (0x11 as f32 + (0x90 - 0x11) as f32 * t) / 255.0;
            gpui_kit::Rgba {
                r: v,
                g: v,
                b: v,
                a: 1.0,
            }
            .into()
        };
        let off_text_col = lerp_grey(knob_t);
        let on_text_col = lerp_grey(1.0 - knob_t);

        let track_bg: Hsla = gpui_kit::rgb(0x202020).into();
        let border_r = (0x39 as f32 + (0x76 - 0x39) as f32 * hover_t + 0x55 as f32 * knob_t * hover_t)
            .min(255.0)
            / 255.0;
        let border_g = (0x39 as f32 + (0x76 - 0x39) as f32 * hover_t + 0x50 as f32 * knob_t * hover_t)
            .min(255.0)
            / 255.0;
        let border_b = (0x39 as f32 + (0x70 - 0x39) as f32 * hover_t * (1.0 - knob_t))
            .min(255.0)
            / 255.0;
        let track_border: Hsla = gpui_kit::Rgba {
            r: border_r,
            g: border_g,
            b: border_b,
            a: 1.0,
        }
        .into();
        let near_black: Hsla = gpui_kit::rgb(0x111111).into();
        let yellow_energy: Hsla = gpui_kit::rgb(0xFFFA00).into();
        let hover_ent = hover_entity.clone();
        let pulse_handle = click_pulse.clone();

        BaseButton::new(self.id)
            .relative()
            .top(px(recoil_y))
            .active(|s| s.top(px(1.0)).opacity(0.92))
            .on_hover(move |hovered, _, cx| {
                hover_ent.update(cx, |state, _| *state = *hovered);
            })
            .on_click(move |_, window, cx| {
                pulse_handle.trigger(window, cx);
                if let Some(ref cb) = on_change {
                    cb(next, window, cx);
                }
            })
            .child(
                h_flex()
                    .relative()
                    .w(px(track_w))
                    .h(px(track_h))
                    .cursor(CursorStyle::PointingHand)
                    // Sharp 0px track + luminous knob trail + 260ms click energy pulse + sliding knob + L-marks
                    .child(
                        div().absolute().inset_0().child(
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
                                        || bw < 4.0
                                        || bh < 4.0
                                    {
                                        return;
                                    }

                                    // 0. Expanding micro-glow halo on flip (260ms, settles cleanly to 0 FPS)
                                    if pulse_p > 0.0 {
                                        let glow_a = (1.0 - pulse_p).powf(1.5) * 0.62;
                                        let energy_col = if checked {
                                            yellow_energy
                                        } else {
                                            gpui_kit::hsla(0.0, 0.0, 0.92, 1.0)
                                        };
                                        if glow_a > 0.01 {
                                            window.paint_drop_shadows(
                                                bounds,
                                                Corners::default(),
                                                &[BoxShadow {
                                                    color: energy_col.alpha(glow_a),
                                                    offset: point(px(0.0), px(0.0)),
                                                    blur_radius: px(4.0 + 10.0 * pulse_p),
                                                    spread_radius: px(0.5 + 1.5 * pulse_p),
                                                    inset: false,
                                                }],
                                            );
                                        }
                                    }

                                    // 1. Dark #202020 track fill
                                    window.paint_quad(fill(bounds, track_bg));

                                    let kx = ox + knob_x;
                                    let ky = oy + 2.0;
                                    let kh = (bh - 4.0).max(1.0);

                                    // 1b. Luminous kinetic wake trail behind knob ONLY while mid-travel
                                    let travel_mag = travel_delta.abs();
                                    if travel_mag > 0.015 {
                                        let wake_len = (travel_mag * half_w * 0.95).clamp(4.0, half_w - 2.0);
                                        let wake_a = (travel_mag * 1.15).min(0.68);
                                        if travel_delta > 0.0 {
                                            // Gliding RIGHT (OFF -> ON): warm Protocol Yellow trail to the left of knob
                                            let tx0 = (kx - wake_len).max(ox + 1.0);
                                            let tw = (kx - tx0).max(0.0);
                                            if tw > 1.0 {
                                                window.paint_quad(fill(
                                                    Bounds::new(
                                                        point(px(tx0), px(ky)),
                                                        size(px(tw), px(kh)),
                                                    ),
                                                    linear_gradient(
                                                        90.0,
                                                        linear_color_stop(
                                                            yellow_energy.alpha(0.0),
                                                            0.0,
                                                        ),
                                                        linear_color_stop(
                                                            yellow_energy.alpha(wake_a),
                                                            1.0,
                                                        ),
                                                    ),
                                                ));
                                            }
                                        } else {
                                            // Gliding LEFT (ON -> OFF): crisp ceramic-silver wake to the right of knob
                                            let tx0 = kx + knob_w;
                                            let tx1 = (tx0 + wake_len).min(ox + bw - 1.0);
                                            let tw = (tx1 - tx0).max(0.0);
                                            if tw > 1.0 {
                                                let silver = gpui_kit::hsla(0.0, 0.0, 0.85, 1.0);
                                                window.paint_quad(fill(
                                                    Bounds::new(
                                                        point(px(tx0), px(ky)),
                                                        size(px(tw), px(kh)),
                                                    ),
                                                    linear_gradient(
                                                        90.0,
                                                        linear_color_stop(
                                                            silver.alpha(wake_a * 0.8),
                                                            0.0,
                                                        ),
                                                        linear_color_stop(silver.alpha(0.0), 1.0),
                                                    ),
                                                ));
                                            }
                                        }
                                    }

                                    // 2. Crisp 1px border (illuminates on hover / ON + bright 260ms click energy flash)
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(ox), px(oy)), size(px(bw), px(1.0))),
                                        track_border,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(ox), px(oy + bh - 1.0)),
                                            size(px(bw), px(1.0)),
                                        ),
                                        track_border,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(ox), px(oy)), size(px(1.0), px(bh))),
                                        track_border,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(ox + bw - 1.0), px(oy)),
                                            size(px(1.0), px(bh)),
                                        ),
                                        track_border,
                                    ));

                                    // 3. Sharp 0px sliding rectangular knob (w = track_w/2 - 2, h = 22, y = 2)
                                    let knob_bounds = Bounds::new(
                                        point(px(kx), px(ky)),
                                        size(px(knob_w), px(kh)),
                                    );
                                    window.paint_quad(fill(knob_bounds, knob_col));
                                    // Crisp active yellow 1px top specular catchlight + 1px bottom bevel lip
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(kx), px(ky)), size(px(knob_w), px(1.0))),
                                        knob_top_catchlight,
                                    ));
                                    if kh >= 4.0 {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(px(kx), px(ky + kh - 1.0)),
                                                size(px(knob_w), px(1.0)),
                                            ),
                                            knob_bottom_lip,
                                        ));
                                    }

                                    // 3b. 260ms click glint sweeping across knob + bright perimeter border flash
                                    if pulse_p > 0.0 {
                                        let sheen_env = (pulse_p * std::f32::consts::PI)
                                            .sin()
                                            .max(0.0)
                                            .powf(0.75);
                                        if sheen_env > 0.01 {
                                            paint_diagonal_slash_band(
                                                window,
                                                knob_bounds,
                                                px(0.),
                                                pulse_p,
                                                (knob_w * 0.36).clamp(8.0, 22.0),
                                                gpui_kit::hsla(0.0, 0.0, 1.0, 0.65 * sheen_env),
                                            );
                                        }
                                        let rim_a = (1.0 - pulse_p).powf(1.5) * 0.95;
                                        if rim_a > 0.01 {
                                            let rim_col = if checked {
                                                yellow_energy.alpha(rim_a)
                                            } else {
                                                gpui_kit::hsla(0.0, 0.0, 0.95, rim_a)
                                            };
                                            let sw = 1.0 + 0.8 * (1.0 - pulse_p);
                                            window.paint_quad(fill(
                                                Bounds::new(point(px(ox), px(oy)), size(px(bw), px(sw))),
                                                rim_col,
                                            ));
                                            window.paint_quad(fill(
                                                Bounds::new(
                                                    point(px(ox), px(oy + bh - sw)),
                                                    size(px(bw), px(sw)),
                                                ),
                                                rim_col,
                                            ));
                                            window.paint_quad(fill(
                                                Bounds::new(point(px(ox), px(oy)), size(px(sw), px(bh))),
                                                rim_col,
                                            ));
                                            window.paint_quad(fill(
                                                Bounds::new(
                                                    point(px(ox + bw - sw), px(oy)),
                                                    size(px(sw), px(bh)),
                                                ),
                                                rim_col,
                                            ));
                                        }
                                    }

                                    // 4. Exact HUDToggle two 5x5px #111111 L-shaped corner registration marks
                                    // Hugging inside top-left (kx + 1, ky) and top-right (kx + knob_w - 6, ky)
                                    // of the sliding knob for crisp visibility on both Obsidian and Alabaster.
                                    let tl_x = kx + 1.0;
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(tl_x), px(ky)),
                                            size(px(5.0), px(1.0)),
                                        ),
                                        near_black,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(tl_x), px(ky)),
                                            size(px(1.0), px(5.0)),
                                        ),
                                        near_black,
                                    ));

                                    let tr_x = kx + knob_w - 6.0;
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(tr_x), px(ky)),
                                            size(px(5.0), px(1.0)),
                                        ),
                                        near_black,
                                    ));
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(tr_x + 4.0), px(ky)),
                                            size(px(1.0), px(5.0)),
                                        ),
                                        near_black,
                                    ));
                                },
                            )
                            .size_full(),
                        ),
                    )
                    // LEFT half: OFF label
                    .child(
                        div()
                            .relative()
                            .w(px(half_w))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .font(fonts.sans_font(FontWeight::BOLD))
                            .text_size(px(10.0))
                            .text_color(off_text_col)
                            .child(self.off_label),
                    )
                    // RIGHT half: ON label
                    .child(
                        div()
                            .relative()
                            .w(px(half_w))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .font(fonts.sans_font(FontWeight::BOLD))
                            .text_size(px(10.0))
                            .text_color(on_text_col)
                            .child(self.on_label),
                    ),
            )
    }
}

/// Reusable `RenderOnce` wrapper for painting a full-bleed Endfield 3D Cyclorama background.
#[derive(IntoElement)]
pub struct CycloramaBackdrop {
    style: CycloramaStyle,
}

impl CycloramaBackdrop {
    pub fn new(style: CycloramaStyle) -> Self {
        Self { style }
    }
}

impl RenderOnce for CycloramaBackdrop {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = EndfieldTokens::try_global(cx)
            .copied()
            .unwrap_or_else(EndfieldTokens::alabaster);
        let style = self.style;
        let cache = window
            .use_keyed_state(
                ElementId::Name("ef-cyclorama-path-cache".into()),
                cx,
                |_, _| Rc::new(RefCell::new(CycloramaPathCache::default())),
            )
            .read(cx)
            .clone();
        div()
            .absolute()
            .inset_0()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        paint_cyclorama_stage_with_cache(
                            window,
                            bounds,
                            &tokens,
                            style,
                            Some(cache.as_ref()),
                        );
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera3d_projects_finite_and_preserves_depth_order() {
        let cam = Camera3D::architectural(point(px(400.0), px(300.0)), 60.0);
        let (p_front, d_front) = cam.project(Vec3::new(0.0, 0.0, 1.5));
        let (_p_back, d_back) = cam.project(Vec3::new(0.0, 0.0, -1.5));
        let fx: f32 = p_front.x.into();
        let fy: f32 = p_front.y.into();
        assert!(fx.is_finite() && fy.is_finite());
        assert!(d_front > d_back);
        // Guard against extreme depth approaching perspective plane
        let (p_near, _) = cam.project(Vec3::new(0.0, 0.0, 999.0));
        let nx: f32 = p_near.x.into();
        assert!(nx.is_finite());
    }

    #[test]
    fn cyclorama_path_cache_reuses_tessellated_paths_and_invalidates_on_change() {
        let dark = EndfieldTokens::obsidian();
        let light = EndfieldTokens::alabaster();
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let style = CycloramaStyle::default();
        let mut cache = CycloramaPathCache::default();

        let k1 = CycloramaCacheKey::from_params(bounds, &dark, style);
        let p1 = cache.get_or_build(k1, || build_cyclorama_paths(bounds, &dark, style));
        assert!(!p1.is_empty());

        let mut rebuilt = false;
        let p2 = cache.get_or_build(k1, || {
            rebuilt = true;
            build_cyclorama_paths(bounds, &dark, style)
        });
        assert!(!rebuilt, "identical key must hit cache with 0 tessellation");
        assert!(Arc::ptr_eq(&p1, &p2));

        let k_light = CycloramaCacheKey::from_params(bounds, &light, style);
        assert_ne!(k1, k_light);
        let p3 = cache.get_or_build(k_light, || build_cyclorama_paths(bounds, &light, style));
        assert!(!Arc::ptr_eq(&p1, &p3));
    }
}
