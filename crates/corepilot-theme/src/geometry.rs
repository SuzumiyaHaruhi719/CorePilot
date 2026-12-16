use gpui_kit::{Bounds, Path, PathBuilder, Pixels, Point, point, px};
use smallvec::SmallVec;

/// Per-corner 45° chamfer cut distances for [`chamfered_rect_path_corners`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CornerCuts {
    pub top_left: Pixels,
    pub top_right: Pixels,
    pub bottom_right: Pixels,
    pub bottom_left: Pixels,
}

impl CornerCuts {
    /// Classic Endfield single top-right 45° chamfer.
    #[inline]
    pub const fn top_right(cut: Pixels) -> Self {
        Self {
            top_left: px(0.),
            top_right: cut,
            bottom_right: px(0.),
            bottom_left: px(0.),
        }
    }

    /// Asymmetric top-right + bottom-left diagonal chamfer.
    #[inline]
    pub const fn diagonal(cut: Pixels) -> Self {
        Self {
            top_left: px(0.),
            top_right: cut,
            bottom_right: px(0.),
            bottom_left: cut,
        }
    }

    /// Equal 45° chamfer on all four corners.
    #[inline]
    pub const fn all(cut: Pixels) -> Self {
        Self {
            top_left: cut,
            top_right: cut,
            bottom_right: cut,
            bottom_left: cut,
        }
    }
}

#[inline]
fn is_finite_px(v: Pixels) -> bool {
    let raw: f32 = v.into();
    raw.is_finite()
}

#[inline]
fn is_valid_bounds(bounds: Bounds<Pixels>) -> bool {
    let x: f32 = bounds.origin.x.into();
    let y: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.5 && h > 0.5
}

#[inline]
fn sanitize_cut(cut: Pixels, max_cut: f32) -> f32 {
    let raw: f32 = cut.into();
    if !raw.is_finite() || raw <= 0.0 {
        0.0
    } else {
        raw.min(max_cut)
    }
}

fn chamfer_vertices(
    bounds: Bounds<Pixels>,
    cuts: CornerCuts,
) -> Option<SmallVec<[Point<Pixels>; 8]>> {
    if !is_valid_bounds(bounds) {
        return None;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let x1 = x0 + w;
    let y1 = y0 + h;

    let max_cut = (w.min(h) * 0.5 - 0.25).max(0.0);
    let tl = sanitize_cut(cuts.top_left, max_cut);
    let tr = sanitize_cut(cuts.top_right, max_cut);
    let br = sanitize_cut(cuts.bottom_right, max_cut);
    let bl = sanitize_cut(cuts.bottom_left, max_cut);

    let mut pts: SmallVec<[Point<Pixels>; 8]> = SmallVec::new();
    let mut push_unique = |x: f32, y: f32| {
        let p = point(px(x), px(y));
        if let Some(last) = pts.last() {
            let lx: f32 = last.x.into();
            let ly: f32 = last.y.into();
            if (lx - x).abs() < 1e-3 && (ly - y).abs() < 1e-3 {
                return;
            }
        }
        pts.push(p);
    };

    // Clockwise from top-left
    push_unique(x0 + tl, y0);
    push_unique(x1 - tr, y0);
    if tr > 0.0 {
        push_unique(x1, y0 + tr);
    }
    push_unique(x1, y1 - br);
    if br > 0.0 {
        push_unique(x1 - br, y1);
    }
    push_unique(x0 + bl, y1);
    if bl > 0.0 {
        push_unique(x0, y1 - bl);
    }
    push_unique(x0, y0 + tl);

    if pts.len() < 3 {
        return None;
    }
    Some(pts)
}

/// Filled rectangle with a top-right 45° chamfer cut (`cut`).
pub fn chamfered_rect_path(bounds: Bounds<Pixels>, cut: Pixels) -> Option<Path<Pixels>> {
    chamfered_rect_path_corners(bounds, CornerCuts::top_right(cut))
}

/// Filled rectangle with configurable 45° chamfer cuts per corner.
pub fn chamfered_rect_path_corners(bounds: Bounds<Pixels>, cuts: CornerCuts) -> Option<Path<Pixels>> {
    let pts = chamfer_vertices(bounds, cuts)?;
    let mut builder = PathBuilder::fill();
    builder.move_to(pts[0]);
    for &p in &pts[1..] {
        builder.line_to(p);
    }
    builder.close();
    builder.build().ok()
}

/// Crisp stroked chamfered outline inset by `stroke_w * 0.5` so strokes stay within `bounds`.
pub fn chamfered_stroke_path(
    bounds: Bounds<Pixels>,
    cut: Pixels,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    chamfered_stroke_path_corners(bounds, CornerCuts::top_right(cut), stroke_w)
}

/// Crisp stroked chamfered outline with configurable per-corner cuts.
pub fn chamfered_stroke_path_corners(
    bounds: Bounds<Pixels>,
    cuts: CornerCuts,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let sw: f32 = stroke_w.into();
    if !sw.is_finite() || sw <= 0.0 || !is_valid_bounds(bounds) {
        return None;
    }
    let half = sw * 0.5;
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if w <= sw || h <= sw {
        return None;
    }
    let inset = Bounds::new(
        point(bounds.origin.x + px(half), bounds.origin.y + px(half)),
        gpui_kit::size(px(w - sw), px(h - sw)),
    );
    let pts = chamfer_vertices(inset, cuts)?;
    let mut builder = PathBuilder::stroke(stroke_w);
    builder.move_to(pts[0]);
    for &p in &pts[1..] {
        builder.line_to(p);
    }
    builder.close();
    builder.build().ok()
}

/// Single batched `-45°` diagonal stroke hatch path clipped analytically to `bounds`.
///
/// Emits all hatch segments into one Lyon [`Path<Pixels>`] tessellation (1 GPU draw call
/// instead of up to 256).
pub fn diagonal_hatch_path(
    bounds: Bounds<Pixels>,
    spacing: Pixels,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let sp: f32 = spacing.into();
    let sw: f32 = stroke_w.into();
    if !is_valid_bounds(bounds) || !sp.is_finite() || !sw.is_finite() || sp <= 0.5 || sw <= 0.0 {
        return None;
    }

    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let x1 = x0 + w;
    let y1 = y0 + h;

    // Perpendicular spacing `sp` corresponds to `sp * sqrt(2)` along `c = x + y`.
    let step_c = sp * std::f32::consts::SQRT_2;
    let c_min = x0 + y0;
    let c_max = x1 + y1;

    let mut builder = PathBuilder::stroke(stroke_w);
    let mut c = c_min + step_c * 0.5;
    let mut emitted = 0usize;
    let mut any = false;
    while c < c_max && emitted < 256 {
        let xs = x0.max(c - y1);
        let xe = x1.min(c - y0);
        if xe - xs > 0.25 {
            builder.move_to(point(px(xs), px(c - xs)));
            builder.line_to(point(px(xe), px(c - xe)));
            any = true;
        }
        c += step_c;
        emitted += 1;
    }
    if !any {
        return None;
    }
    builder.build().ok()
}

/// Exact `-45°` diagonal stroke hatch lines clipped analytically to `bounds`.
///
/// Batches all hatch segments into a single [`Path<Pixels>`] inside the returned `Vec`
/// (preserving API compatibility with callers iterating the returned slice while using
/// only 1 GPU draw call).
pub fn diagonal_hatch_paths(
    bounds: Bounds<Pixels>,
    spacing: Pixels,
    stroke_w: Pixels,
) -> Vec<Path<Pixels>> {
    diagonal_hatch_path(bounds, spacing, stroke_w)
        .into_iter()
        .collect()
}

/// Clips a 2D convex polygon against half-plane `eval(x, y) >= 0.0` using a stack buffer.
#[inline]
fn clip_poly_halfplane(
    poly: &[(f32, f32)],
    eval: impl Fn(f32, f32) -> f32,
) -> SmallVec<[(f32, f32); 8]> {
    let mut out: SmallVec<[(f32, f32); 8]> = SmallVec::new();
    if poly.is_empty() {
        return out;
    }
    let mut prev = *poly.last().unwrap();
    let mut prev_d = eval(prev.0, prev.1);
    for &curr in poly {
        let curr_d = eval(curr.0, curr.1);
        let prev_in = prev_d >= 0.0;
        let curr_in = curr_d >= 0.0;
        if prev_in != curr_in {
            let denom = prev_d - curr_d;
            if denom.abs() > 1e-6 {
                let t = (prev_d / denom).clamp(0.0, 1.0);
                out.push((prev.0 + (curr.0 - prev.0) * t, prev.1 + (curr.1 - prev.1) * t));
            }
        }
        if curr_in {
            out.push(curr);
        }
        prev = curr;
        prev_d = curr_d;
    }
    out
}

/// Single batched filled path containing exact clipped `-45°` diagonal stripe polygons.
///
/// Ideal for Endfield industrial hazard banners and header hatch tails — zero bleed
/// outside `bounds` and only a single GPU path tessellation.
pub fn diagonal_hatch_filled_path(
    bounds: Bounds<Pixels>,
    stripe_w: Pixels,
    gap_w: Pixels,
) -> Option<Path<Pixels>> {
    let sw: f32 = stripe_w.into();
    let gw: f32 = gap_w.into();
    if !is_valid_bounds(bounds)
        || !sw.is_finite()
        || !gw.is_finite()
        || sw <= 0.25
        || gw < 0.0
    {
        return None;
    }
    let period = sw + gw;
    if period <= 0.5 {
        return None;
    }

    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let x1 = x0 + w;
    let y1 = y0 + h;

    let rect = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let band_c = sw * std::f32::consts::SQRT_2;
    let step_c = period * std::f32::consts::SQRT_2;
    let c_min = x0 + y0;
    let c_max = x1 + y1;

    let mut builder = PathBuilder::fill();
    let mut any = false;
    let mut c = c_min;
    let mut emitted = 0usize;
    while c < c_max && emitted < 256 {
        let c0 = c;
        let c1 = c + band_c;
        let clipped_lo = clip_poly_halfplane(&rect, |x, y| (x + y) - c0);
        let clipped = clip_poly_halfplane(&clipped_lo, |x, y| c1 - (x + y));
        if clipped.len() >= 3 {
            builder.move_to(point(px(clipped[0].0), px(clipped[0].1)));
            for &(px_x, px_y) in &clipped[1..] {
                builder.line_to(point(px(px_x), px(px_y)));
            }
            builder.close();
            any = true;
        }
        c += step_c;
        emitted += 1;
    }

    if !any {
        return None;
    }
    builder.build().ok()
}

/// Circular arc stroke path for orbital concentric rings and radial telemetry gauges.
///
/// Angles are in degrees (`0°` = right `+X`, `90°` = down `+Y`, `-90°` = up `-Y`).
pub fn arc_stroke_path(
    center: Point<Pixels>,
    radius: Pixels,
    start_deg: f32,
    end_deg: f32,
    stroke_w: Pixels,
    steps: usize,
) -> Option<Path<Pixels>> {
    let cx: f32 = center.x.into();
    let cy: f32 = center.y.into();
    let r: f32 = radius.into();
    let sw: f32 = stroke_w.into();

    if !cx.is_finite()
        || !cy.is_finite()
        || !r.is_finite()
        || !sw.is_finite()
        || !start_deg.is_finite()
        || !end_deg.is_finite()
        || r <= 0.25
        || sw <= 0.0
    {
        return None;
    }

    let sweep = end_deg - start_deg;
    if sweep.abs() < 0.05 {
        return None;
    }

    let full_circle = sweep.abs() >= 359.99;
    let clamped_sweep = if full_circle {
        360.0_f32.copysign(sweep)
    } else {
        sweep
    };
    let n = steps.clamp(4, 256);

    let mut builder = PathBuilder::stroke(stroke_w);
    let start_rad = start_deg.to_radians();
    builder.move_to(point(px(cx + r * start_rad.cos()), px(cy + r * start_rad.sin())));

    let end_i = if full_circle { n - 1 } else { n };
    for i in 1..=end_i {
        let t = i as f32 / n as f32;
        let rad = (start_deg + clamped_sweep * t).to_radians();
        builder.line_to(point(px(cx + r * rad.cos()), px(cy + r * rad.sin())));
    }
    if full_circle {
        builder.close();
    }
    builder.build().ok()
}

/// Filled triangle path guarding against non-finite and collinear degenerate vertices.
pub fn triangle_path(
    p0: Point<Pixels>,
    p1: Point<Pixels>,
    p2: Point<Pixels>,
) -> Option<Path<Pixels>> {
    let (x0, y0): (f32, f32) = (p0.x.into(), p0.y.into());
    let (x1, y1): (f32, f32) = (p1.x.into(), p1.y.into());
    let (x2, y2): (f32, f32) = (p2.x.into(), p2.y.into());

    if !(x0.is_finite()
        && y0.is_finite()
        && x1.is_finite()
        && y1.is_finite()
        && x2.is_finite()
        && y2.is_finite())
    {
        return None;
    }

    let area2 = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
    if area2.abs() < 1e-3 {
        return None;
    }

    let mut builder = PathBuilder::fill();
    builder.move_to(p0);
    builder.line_to(p1);
    builder.line_to(p2);
    builder.close();
    builder.build().ok()
}

fn build_l_polygon(pts: [(f32, f32); 6]) -> Option<Path<Pixels>> {
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(pts[0].0), px(pts[0].1)));
    for &(x, y) in &pts[1..] {
        builder.line_to(point(px(x), px(y)));
    }
    builder.close();
    builder.build().ok()
}

/// Top-left crisp filled L-bracket reticle for [`crate::primitives::HudStatPlate`].
pub fn top_left_l_bracket_path(
    bounds: Bounds<Pixels>,
    len: Pixels,
    thickness: Pixels,
) -> Option<Path<Pixels>> {
    let l: f32 = len.into();
    let t: f32 = thickness.into();
    if !is_valid_bounds(bounds) || !l.is_finite() || !t.is_finite() || l <= 0.5 || t <= 0.25 {
        return None;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let arm = l.min(w).min(h);
    let th = t.min(arm);

    build_l_polygon([
        (x0, y0),
        (x0 + arm, y0),
        (x0 + arm, y0 + th),
        (x0 + th, y0 + th),
        (x0 + th, y0 + arm),
        (x0, y0 + arm),
    ])
}

/// Four crisp corner L-bracket reticle paths: `[top_left, top_right, bottom_right, bottom_left]`.
pub fn l_bracket_paths(
    bounds: Bounds<Pixels>,
    len: Pixels,
    thickness: Pixels,
) -> [Option<Path<Pixels>>; 4] {
    let l: f32 = len.into();
    let t: f32 = thickness.into();
    if !is_valid_bounds(bounds) || !l.is_finite() || !t.is_finite() || l <= 0.5 || t <= 0.25 {
        return [None, None, None, None];
    }

    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let x1 = x0 + w;
    let y1 = y0 + h;

    let arm = l.min(w * 0.5).min(h * 0.5);
    let th = t.min(arm);

    let tl = build_l_polygon([
        (x0, y0),
        (x0 + arm, y0),
        (x0 + arm, y0 + th),
        (x0 + th, y0 + th),
        (x0 + th, y0 + arm),
        (x0, y0 + arm),
    ]);
    let tr = build_l_polygon([
        (x1, y0),
        (x1, y0 + arm),
        (x1 - th, y0 + arm),
        (x1 - th, y0 + th),
        (x1 - arm, y0 + th),
        (x1 - arm, y0),
    ]);
    let br = build_l_polygon([
        (x1, y1),
        (x1 - arm, y1),
        (x1 - arm, y1 - th),
        (x1 - th, y1 - th),
        (x1 - th, y1 - arm),
        (x1, y1 - arm),
    ]);
    let bl = build_l_polygon([
        (x0, y1),
        (x0, y1 - arm),
        (x0 + th, y1 - arm),
        (x0 + th, y1 - th),
        (x0 + arm, y1 - th),
        (x0 + arm, y1),
    ]);
    [tl, tr, br, bl]
}

/// Arbitrary 4-corner projected quad for perspective-tilted Endfield holographic planes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerspectiveQuad {
    pub top_left: Point<Pixels>,
    pub top_right: Point<Pixels>,
    pub bottom_right: Point<Pixels>,
    pub bottom_left: Point<Pixels>,
}

impl PerspectiveQuad {
    #[inline]
    pub const fn new(
        top_left: Point<Pixels>,
        top_right: Point<Pixels>,
        bottom_right: Point<Pixels>,
        bottom_left: Point<Pixels>,
    ) -> Self {
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    /// Flat rectangle represented as a [`PerspectiveQuad`].
    #[inline]
    pub fn from_bounds(bounds: Bounds<Pixels>) -> Self {
        let x0 = bounds.origin.x;
        let y0 = bounds.origin.y;
        let x1 = bounds.right();
        let y1 = bounds.bottom();
        Self {
            top_left: point(x0, y0),
            top_right: point(x1, y0),
            bottom_right: point(x1, y1),
            bottom_left: point(x0, y1),
        }
    }

    /// Projects a flat `bounds` rectangle into a foreshortened 3D holographic wing plane.
    ///
    /// - `tilt_x` (`-0.45..=0.45`): pitch convergence (`> 0` narrows top edge away like a tilted console; `< 0` narrows bottom edge).
    /// - `tilt_y` (`-0.45..=0.45`): yaw wing foreshortening (`> 0` recedes right edge for left-mounted HUD wing; `< 0` recedes left edge for right-mounted HUD wing).
    /// - `depth` (`0.0..=1.0`): perspective foreshortening intensity multiplier.
    pub fn foreshortened(bounds: Bounds<Pixels>, tilt_x: f32, tilt_y: f32, depth: f32) -> Self {
        let x0: f32 = bounds.origin.x.into();
        let y0: f32 = bounds.origin.y.into();
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        if !(x0.is_finite() && y0.is_finite() && w.is_finite() && h.is_finite()) {
            return Self::from_bounds(bounds);
        }

        let tx = if tilt_x.is_finite() {
            tilt_x.clamp(-0.45, 0.45)
        } else {
            0.0
        };
        let ty = if tilt_y.is_finite() {
            tilt_y.clamp(-0.45, 0.45)
        } else {
            0.0
        };
        let d = if depth.is_finite() {
            depth.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let x1 = x0 + w;
        let y1 = y0 + h;

        // Horizontal taper from pitch (tilt_x)
        let top_inset_x = (tx.max(0.0) * d * w * 0.24).min(w * 0.35);
        let bot_inset_x = ((-tx).max(0.0) * d * w * 0.24).min(w * 0.35);

        // Vertical taper from yaw (tilt_y)
        let right_inset_y = (ty.max(0.0) * d * h * 0.22).min(h * 0.35);
        let left_inset_y = ((-ty).max(0.0) * d * h * 0.22).min(h * 0.35);

        // Subtle horizontal foreshortening pull on the receding vertical edge
        let right_pull_x = (ty.max(0.0) * d * w * 0.05).min(w * 0.12);
        let left_pull_x = ((-ty).max(0.0) * d * w * 0.05).min(w * 0.12);

        Self {
            top_left: point(px(x0 + top_inset_x + left_pull_x), px(y0 + left_inset_y)),
            top_right: point(px(x1 - top_inset_x - right_pull_x), px(y0 + right_inset_y)),
            bottom_right: point(
                px(x1 - bot_inset_x - right_pull_x),
                px(y1 - right_inset_y),
            ),
            bottom_left: point(px(x0 + bot_inset_x + left_pull_x), px(y1 - left_inset_y)),
        }
    }

    /// Translates every corner by `(dx, dy)` for offset holographic depth underplates.
    #[inline]
    pub fn shifted(self, dx: Pixels, dy: Pixels) -> Self {
        let shift = |p: Point<Pixels>| point(p.x + dx, p.y + dy);
        Self {
            top_left: shift(self.top_left),
            top_right: shift(self.top_right),
            bottom_right: shift(self.bottom_right),
            bottom_left: shift(self.bottom_left),
        }
    }

    /// Pulls every corner inward toward the quad centroid by `amount` pixels.
    pub fn inset(self, amount: Pixels) -> Self {
        let a: f32 = amount.into();
        if !a.is_finite() || a == 0.0 {
            return self;
        }
        let pts = [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ];
        let mut cx = 0.0_f32;
        let mut cy = 0.0_f32;
        for p in pts {
            let x: f32 = p.x.into();
            let y: f32 = p.y.into();
            if !x.is_finite() || !y.is_finite() {
                return self;
            }
            cx += x;
            cy += y;
        }
        cx *= 0.25;
        cy *= 0.25;

        let pull = |p: Point<Pixels>| -> Point<Pixels> {
            let x: f32 = p.x.into();
            let y: f32 = p.y.into();
            let dx = cx - x;
            let dy = cy - y;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= 1e-4 {
                p
            } else {
                let step = a.min(dist * 0.45);
                point(px(x + dx / dist * step), px(y + dy / dist * step))
            }
        };

        Self {
            top_left: pull(self.top_left),
            top_right: pull(self.top_right),
            bottom_right: pull(self.bottom_right),
            bottom_left: pull(self.bottom_left),
        }
    }

    /// Bilinear interpolation inside the quad for normalized `(u, v) ∈ [0.0, 1.0]²`.
    pub fn lerp_point(self, u: f32, v: f32) -> Point<Pixels> {
        let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let lerp_pt = |a: Point<Pixels>, b: Point<Pixels>, t: f32| -> Point<Pixels> {
            let ax: f32 = a.x.into();
            let ay: f32 = a.y.into();
            let bx: f32 = b.x.into();
            let by: f32 = b.y.into();
            point(px(ax + (bx - ax) * t), px(ay + (by - ay) * t))
        };
        let top = lerp_pt(self.top_left, self.top_right, u);
        let bot = lerp_pt(self.bottom_left, self.bottom_right, u);
        lerp_pt(top, bot, v)
    }

    fn is_valid(self) -> bool {
        let coords = [
            self.top_left.x,
            self.top_left.y,
            self.top_right.x,
            self.top_right.y,
            self.bottom_right.x,
            self.bottom_right.y,
            self.bottom_left.x,
            self.bottom_left.y,
        ];
        if !coords.into_iter().all(is_finite_px) {
            return false;
        }
        // Shoelace area check to reject degenerate zero-area quads
        let pts: [(f32, f32); 4] = [
            (self.top_left.x.into(), self.top_left.y.into()),
            (self.top_right.x.into(), self.top_right.y.into()),
            (self.bottom_right.x.into(), self.bottom_right.y.into()),
            (self.bottom_left.x.into(), self.bottom_left.y.into()),
        ];
        let mut area2 = 0.0_f32;
        for i in 0..4 {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[(i + 1) % 4];
            area2 += x0 * y1 - x1 * y0;
        }
        area2.abs() > 1.0
    }
}

/// Translates `bounds` by `(dx, dy)` for offset floating depth underplates.
#[inline]
pub fn offset_bounds(bounds: Bounds<Pixels>, dx: Pixels, dy: Pixels) -> Bounds<Pixels> {
    Bounds::new(point(bounds.origin.x + dx, bounds.origin.y + dy), bounds.size)
}

/// Filled 4-point arbitrary perspective quad path (NaN/Inf & degenerate-area safe).
pub fn perspective_quad_path(quad: PerspectiveQuad) -> Option<Path<Pixels>> {
    if !quad.is_valid() {
        return None;
    }
    let mut builder = PathBuilder::fill();
    builder.move_to(quad.top_left);
    builder.line_to(quad.top_right);
    builder.line_to(quad.bottom_right);
    builder.line_to(quad.bottom_left);
    builder.close();
    builder.build().ok()
}

/// Crisp stroked 4-point arbitrary perspective quad perimeter.
pub fn perspective_quad_stroke_path(
    quad: PerspectiveQuad,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let sw: f32 = stroke_w.into();
    if !sw.is_finite() || sw <= 0.0 || !quad.is_valid() {
        return None;
    }
    let mut builder = PathBuilder::stroke(stroke_w);
    builder.move_to(quad.top_left);
    builder.line_to(quad.top_right);
    builder.line_to(quad.bottom_right);
    builder.line_to(quad.bottom_left);
    builder.close();
    builder.build().ok()
}

/// Filled perspective quad with an authentic Endfield top-right corner chamfer
/// parameterized by `top_right_cut_px` along the foreshortened top & right edges.
pub fn perspective_chamfered_quad_path(
    quad: PerspectiveQuad,
    top_right_cut_px: Pixels,
) -> Option<Path<Pixels>> {
    if !quad.is_valid() {
        return None;
    }
    let cut: f32 = top_right_cut_px.into();
    if !cut.is_finite() || cut <= 0.25 {
        return perspective_quad_path(quad);
    }

    let edge_pt = |a: Point<Pixels>, b: Point<Pixels>, dist: f32| -> Point<Pixels> {
        let ax: f32 = a.x.into();
        let ay: f32 = a.y.into();
        let bx: f32 = b.x.into();
        let by: f32 = b.y.into();
        let len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        if len <= 1e-4 {
            a
        } else {
            let t = (dist / len).clamp(0.0, 0.42);
            point(px(ax + (bx - ax) * t), px(ay + (by - ay) * t))
        }
    };

    let tr_top = edge_pt(quad.top_right, quad.top_left, cut);
    let tr_right = edge_pt(quad.top_right, quad.bottom_right, cut);

    let mut builder = PathBuilder::fill();
    builder.move_to(quad.top_left);
    builder.line_to(tr_top);
    builder.line_to(tr_right);
    builder.line_to(quad.bottom_right);
    builder.line_to(quad.bottom_left);
    builder.close();
    builder.build().ok()
}

/// Stroked perspective quad perimeter with an authentic Endfield top-right chamfer.
pub fn perspective_chamfered_stroke_path(
    quad: PerspectiveQuad,
    top_right_cut_px: Pixels,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let sw: f32 = stroke_w.into();
    if !sw.is_finite() || sw <= 0.0 || !quad.is_valid() {
        return None;
    }
    let cut: f32 = top_right_cut_px.into();
    if !cut.is_finite() || cut <= 0.25 {
        return perspective_quad_stroke_path(quad, stroke_w);
    }

    let edge_pt = |a: Point<Pixels>, b: Point<Pixels>, dist: f32| -> Point<Pixels> {
        let ax: f32 = a.x.into();
        let ay: f32 = a.y.into();
        let bx: f32 = b.x.into();
        let by: f32 = b.y.into();
        let len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        if len <= 1e-4 {
            a
        } else {
            let t = (dist / len).clamp(0.0, 0.42);
            point(px(ax + (bx - ax) * t), px(ay + (by - ay) * t))
        }
    };

    let tr_top = edge_pt(quad.top_right, quad.top_left, cut);
    let tr_right = edge_pt(quad.top_right, quad.bottom_right, cut);

    let mut builder = PathBuilder::stroke(stroke_w);
    builder.move_to(quad.top_left);
    builder.line_to(tr_top);
    builder.line_to(tr_right);
    builder.line_to(quad.bottom_right);
    builder.line_to(quad.bottom_left);
    builder.close();
    builder.build().ok()
}

/// Analytically rect-clipped diagonal specular highlight band across a glass/hologram plane.
///
/// `offset_ratio` (`0.0..=1.0`) positions the diagonal streak across the panel;
/// `width_ratio` (`0.02..=0.4`) sets its diagonal band thickness.
pub fn diagonal_glass_sheen_path(
    bounds: Bounds<Pixels>,
    offset_ratio: f32,
    width_ratio: f32,
) -> Option<Path<Pixels>> {
    if !is_valid_bounds(bounds) || !offset_ratio.is_finite() || !width_ratio.is_finite() {
        return None;
    }
    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let x1 = x0 + w;
    let y1 = y0 + h;

    let rect = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    let span = w + h;
    let center_c = (x0 + y0) + span * offset_ratio.clamp(0.05, 0.95);
    let half_band = (span * width_ratio.clamp(0.01, 0.35) * 0.5).max(2.0);
    let c0 = center_c - half_band;
    let c1 = center_c + half_band;

    let clipped_lo = clip_poly_halfplane(&rect, |x, y| (x + y) - c0);
    let clipped = clip_poly_halfplane(&clipped_lo, |x, y| c1 - (x + y));
    if clipped.len() < 3 {
        return None;
    }

    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(clipped[0].0), px(clipped[0].1)));
    for &(px_x, px_y) in &clipped[1..] {
        builder.line_to(point(px(px_x), px(px_y)));
    }
    builder.close();
    builder.build().ok()
}

/// Holographic 2-segment elbow leader-line stroke (`anchor -> elbow -> end`).
pub fn leader_callout_path(
    anchor: Point<Pixels>,
    elbow: Point<Pixels>,
    end: Point<Pixels>,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let sw: f32 = stroke_w.into();
    if !sw.is_finite()
        || sw <= 0.0
        || !is_finite_px(anchor.x)
        || !is_finite_px(anchor.y)
        || !is_finite_px(elbow.x)
        || !is_finite_px(elbow.y)
        || !is_finite_px(end.x)
        || !is_finite_px(end.y)
    {
        return None;
    }
    let mut builder = PathBuilder::stroke(stroke_w);
    builder.move_to(anchor);
    builder.line_to(elbow);
    builder.line_to(end);
    builder.build().ok()
}

const CORNER_QUAD_SAMPLES: usize = 6;

fn push_quad_bezier(
    out: &mut Vec<Point<Pixels>>,
    p0: (f32, f32),
    ctrl: (f32, f32),
    p2: (f32, f32),
    samples: usize,
) {
    let n = samples.max(1);
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let x = u * u * p0.0 + 2.0 * u * t * ctrl.0 + t * t * p2.0;
        let y = u * u * p0.1 + 2.0 * u * t * ctrl.1 + t * t * p2.1;
        out.push(point(px(x), px(y)));
    }
}

fn build_closed_fill(pts: &[Point<Pixels>]) -> Option<Path<Pixels>> {
    if pts.len() < 3 {
        return None;
    }
    let mut builder = PathBuilder::fill();
    builder.move_to(pts[0]);
    for &p in &pts[1..] {
        builder.line_to(p);
    }
    builder.close();
    builder.build().ok()
}

fn build_closed_stroke(pts: &[Point<Pixels>], stroke_w: Pixels) -> Option<Path<Pixels>> {
    let sw: f32 = stroke_w.into();
    if !sw.is_finite() || sw <= 0.0 || pts.len() < 3 {
        return None;
    }
    let mut builder = PathBuilder::stroke(stroke_w);
    builder.move_to(pts[0]);
    for &p in &pts[1..] {
        builder.line_to(p);
    }
    builder.close();
    builder.build().ok()
}

#[allow(clippy::too_many_arguments)]
fn curved_annular_band_points(
    center: Point<Pixels>,
    r_inner: f32,
    r_outer: f32,
    y_top: f32,
    y_bot: f32,
    corner_radius: f32,
    inset_px: f32,
    steps: usize,
) -> Option<Vec<Point<Pixels>>> {
    let cx: f32 = center.x.into();
    let cy: f32 = center.y.into();
    if !(cx.is_finite()
        && cy.is_finite()
        && r_inner.is_finite()
        && r_outer.is_finite()
        && y_top.is_finite()
        && y_bot.is_finite()
        && corner_radius.is_finite()
        && inset_px.is_finite())
    {
        return None;
    }

    let ro = r_outer - inset_px;
    let ri = r_inner + inset_px;
    let yt = y_top + inset_px;
    let yb = y_bot - inset_px;

    if ro <= ri + 4.0 || ri <= 2.0 || yb <= yt + 4.0 {
        return None;
    }
    if (yt - cy).abs() >= ri - 2.0
        || (yb - cy).abs() >= ri - 2.0
        || (yt - cy).abs() >= ro - 2.0
        || (yb - cy).abs() >= ro - 2.0
    {
        return None;
    }

    let x_left = |y: f32| cx - (ro * ro - (y - cy) * (y - cy)).max(0.0).sqrt();
    let x_right = |y: f32| cx - (ri * ri - (y - cy) * (y - cy)).max(0.0).sqrt();

    let tl = (x_left(yt), yt);
    let tr = (x_right(yt), yt);
    let br = (x_right(yb), yb);
    let bl = (x_left(yb), yb);

    let top_len = tr.0 - tl.0;
    let bot_len = br.0 - bl.0;
    if top_len <= 1.0 || bot_len <= 1.0 {
        return None;
    }

    let alpha_in_top = ((yt - cy) / ri).clamp(-1.0, 1.0).asin();
    let alpha_in_bot = ((yb - cy) / ri).clamp(-1.0, 1.0).asin();
    let alpha_out_top = ((yt - cy) / ro).clamp(-1.0, 1.0).asin();
    let alpha_out_bot = ((yb - cy) / ro).clamp(-1.0, 1.0).asin();

    let inner_arc_len = ri * (alpha_in_bot - alpha_in_top);
    let outer_arc_len = ro * (alpha_out_bot - alpha_out_top);
    if inner_arc_len <= 1.0 || outer_arc_len <= 1.0 {
        return None;
    }

    let max_r = (top_len * 0.45)
        .min(bot_len * 0.45)
        .min(inner_arc_len * 0.45)
        .min(outer_arc_len * 0.45)
        .max(0.0);
    let cr = corner_radius.max(0.0).min(max_r);

    let arc_pt = |r: f32, alpha: f32| -> (f32, f32) { (cx - r * alpha.cos(), cy + r * alpha.sin()) };

    let n = steps.clamp(4, 128);
    let mut pts = Vec::with_capacity(n * 2 + CORNER_QUAD_SAMPLES * 4 + 8);

    let d_in = cr / ri;
    let d_out = cr / ro;

    let tl_entry = arc_pt(ro, alpha_out_top + d_out);
    let tl_exit = (tl.0 + cr, yt);
    let tr_entry = (tr.0 - cr, yt);
    let tr_exit = arc_pt(ri, alpha_in_top + d_in);
    let br_entry = arc_pt(ri, alpha_in_bot - d_in);
    let br_exit = (br.0 - cr, yb);
    let bl_entry = (bl.0 + cr, yb);
    let bl_exit = arc_pt(ro, alpha_out_bot - d_out);

    // 1. Top-left rounded corner
    if cr > 1e-3 {
        pts.push(point(px(tl_entry.0), px(tl_entry.1)));
        push_quad_bezier(&mut pts, tl_entry, tl, tl_exit, CORNER_QUAD_SAMPLES);
    } else {
        pts.push(point(px(tl.0), px(tl.1)));
    }

    // 2. Top horizontal edge -> Top-right rounded corner
    if cr > 1e-3 {
        pts.push(point(px(tr_entry.0), px(tr_entry.1)));
        push_quad_bezier(&mut pts, tr_entry, tr, tr_exit, CORNER_QUAD_SAMPLES);
    } else {
        pts.push(point(px(tr.0), px(tr.1)));
    }

    // 3. Inner (right) concentric arc descending
    let a_in_start = alpha_in_top + d_in;
    let a_in_end = alpha_in_bot - d_in;
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let a = a_in_start + (a_in_end - a_in_start) * t;
        let (x, y) = arc_pt(ri, a);
        pts.push(point(px(x), px(y)));
    }

    // 4. Bottom-right rounded corner
    if cr > 1e-3 {
        push_quad_bezier(&mut pts, br_entry, br, br_exit, CORNER_QUAD_SAMPLES);
    }

    // 5. Bottom horizontal edge -> Bottom-left rounded corner
    if cr > 1e-3 {
        pts.push(point(px(bl_entry.0), px(bl_entry.1)));
        push_quad_bezier(&mut pts, bl_entry, bl, bl_exit, CORNER_QUAD_SAMPLES);
    } else {
        pts.push(point(px(bl.0), px(bl.1)));
    }

    // 6. Outer (left) concentric arc ascending back to top-left entry
    let a_out_start = alpha_out_bot - d_out;
    let a_out_end = alpha_out_top + d_out;
    for i in 1..n {
        let t = i as f32 / n as f32;
        let a = a_out_start + (a_out_end - a_out_start) * t;
        let (x, y) = arc_pt(ro, a);
        pts.push(point(px(x), px(y)));
    }

    Some(pts)
}

/// Filled left-side concentric annular band with horizontal `[y_top, y_bot]` cuts and smoothly
/// rounded quadratic Bezier corners (Endfield left orbital HUD button geometry).
///
/// Supports negative `inset_px` to expand outward cleanly for floating outer rims, and positive
/// `inset_px` for inner recessed borders.
#[allow(clippy::too_many_arguments)]
pub fn curved_annular_band_path(
    center: Point<Pixels>,
    r_inner: f32,
    r_outer: f32,
    y_top: f32,
    y_bot: f32,
    corner_radius: f32,
    inset_px: f32,
    steps: usize,
) -> Option<Path<Pixels>> {
    let pts = curved_annular_band_points(
        center,
        r_inner,
        r_outer,
        y_top,
        y_bot,
        corner_radius,
        inset_px,
        steps,
    )?;
    build_closed_fill(&pts)
}

/// Stroked left-side concentric annular band outline matching [`curved_annular_band_path`].
///
/// Supports negative `inset_px` (e.g. `-3.5`) for floating `navigation.outerBorder` and positive
/// `inset_px` (e.g. `+5.5`) for inner recessed rims.
#[allow(clippy::too_many_arguments)]
pub fn curved_annular_band_stroke_path(
    center: Point<Pixels>,
    r_inner: f32,
    r_outer: f32,
    y_top: f32,
    y_bot: f32,
    corner_radius: f32,
    inset_px: f32,
    stroke_w: Pixels,
    steps: usize,
) -> Option<Path<Pixels>> {
    let pts = curved_annular_band_points(
        center,
        r_inner,
        r_outer,
        y_top,
        y_bot,
        corner_radius,
        inset_px,
        steps,
    )?;
    build_closed_stroke(&pts, stroke_w)
}

fn rounded_slanted_plate_points(
    bounds: Bounds<Pixels>,
    slant: Pixels,
    corner_radius: Pixels,
    inset_px: Pixels,
) -> Option<Vec<Point<Pixels>>> {
    if !is_valid_bounds(bounds)
        || !is_finite_px(slant)
        || !is_finite_px(corner_radius)
        || !is_finite_px(inset_px)
    {
        return None;
    }

    let x0: f32 = bounds.origin.x.into();
    let y0: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let s: f32 = slant.into();
    let r_raw: f32 = corner_radius.into();
    let inset: f32 = inset_px.into();

    // Verbatim port of EndfieldHUD/Sources/HUDNavigation.swift::platePath(size:slant:inset:)
    let margin = inset + 1.5;
    let eff_w = w - 2.0 * margin - s.abs();
    let eff_h = h - 2.0 * margin;
    if eff_w <= 2.0 || eff_h <= 2.0 {
        return None;
    }

    let vertices = [
        (x0 + margin + s.max(0.0), y0 + margin),
        (x0 + w - margin + s.min(0.0), y0 + margin),
        (x0 + w - margin - s.max(0.0), y0 + h - margin),
        (x0 + margin - s.min(0.0), y0 + h - margin),
    ];

    let mut pts = Vec::with_capacity(4 * (CORNER_QUAD_SAMPLES + 1));
    for i in 0..4 {
        let v = vertices[i];
        let prev = vertices[(i + 3) % 4];
        let next = vertices[(i + 1) % 4];

        let d_prev = (prev.0 - v.0).hypot(prev.1 - v.1);
        let d_next = (next.0 - v.0).hypot(next.1 - v.1);
        let r = r_raw.max(0.0).min(d_prev * 0.45).min(d_next * 0.45);

        if r > 1e-3 && d_prev > 1e-3 && d_next > 1e-3 {
            let f_prev = r / d_prev;
            let f_next = r / d_next;
            let entry = (v.0 + (prev.0 - v.0) * f_prev, v.1 + (prev.1 - v.1) * f_prev);
            let exit = (v.0 + (next.0 - v.0) * f_next, v.1 + (next.1 - v.1) * f_next);
            pts.push(point(px(entry.0), px(entry.1)));
            push_quad_bezier(&mut pts, entry, v, exit, CORNER_QUAD_SAMPLES);
        } else {
            pts.push(point(px(v.0), px(v.1)));
        }
    }
    Some(pts)
}

/// Filled rounded slanted orbital plate — verbatim port of `HUDNavigation.swift::platePath`.
///
/// Supports negative `inset_px` to expand cleanly outward for floating borders, with 6-segment
/// quadratic Bezier rounded corners.
pub fn rounded_slanted_plate_path(
    bounds: Bounds<Pixels>,
    slant: Pixels,
    corner_radius: Pixels,
    inset_px: Pixels,
) -> Option<Path<Pixels>> {
    let pts = rounded_slanted_plate_points(bounds, slant, corner_radius, inset_px)?;
    build_closed_fill(&pts)
}

/// Stroked rounded slanted orbital plate outline matching [`rounded_slanted_plate_path`].
pub fn rounded_slanted_plate_stroke_path(
    bounds: Bounds<Pixels>,
    slant: Pixels,
    corner_radius: Pixels,
    inset_px: Pixels,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let pts = rounded_slanted_plate_points(bounds, slant, corner_radius, inset_px)?;
    build_closed_stroke(&pts, stroke_w)
}

fn bottom_sector_blade_points(
    bounds: Bounds<Pixels>,
    mirrored: bool,
    inset_px: f32,
    stripe: bool,
) -> Option<Vec<Point<Pixels>>> {
    if !is_valid_bounds(bounds) || !inset_px.is_finite() {
        return None;
    }

    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let inner_w = w - 2.0 * inset_px;
    let inner_h = h - 2.0 * inset_px;
    if inner_w <= 2.0 || inner_h <= 2.0 {
        return None;
    }

    // Verbatim port of EndfieldHUD/Sources/HUDNavigation.swift::bottomSectorPath (144×65 ref space)
    const REF_W: f32 = 144.0;
    const REF_H: f32 = 65.0;
    const RADIUS: f32 = 208.0;
    const CX: f32 = REF_W + 6.0;
    const CY: f32 = -143.0;
    const ARC_STEPS: usize = 28;

    let outer_angle = (-CX / RADIUS).clamp(-1.0, 1.0).acos();
    let inner_angle = ((REF_W - CX) / RADIUS).clamp(-1.0, 1.0).acos();
    let outer = (0.0_f32, CY + RADIUS * outer_angle.sin());
    let inner = (REF_W, CY + RADIUS * inner_angle.sin());

    let mut raw: Vec<(f32, f32)> = Vec::with_capacity(ARC_STEPS + 12);
    if stripe {
        let top = 44.0_f32;
        let angle = std::f32::consts::PI - ((top - CY) / RADIUS).clamp(-1.0, 1.0).asin();
        let endpoint = (CX + RADIUS * angle.cos(), top);
        raw.push(endpoint);
        raw.push((REF_W, top));
        raw.push(inner);
        for i in 1..ARC_STEPS {
            let t = i as f32 / ARC_STEPS as f32;
            let a = inner_angle + (angle - inner_angle) * t;
            raw.push((CX + RADIUS * a.cos(), CY + RADIUS * a.sin()));
        }
    } else {
        raw.push(outer);
        raw.push((REF_W * 0.62, 3.0));
        let q0 = (REF_W - 2.0, 8.0);
        let qc = (REF_W, 8.0);
        let q2 = (REF_W, 10.0);
        raw.push(q0);
        for i in 1..=CORNER_QUAD_SAMPLES {
            let t = i as f32 / CORNER_QUAD_SAMPLES as f32;
            let u = 1.0 - t;
            raw.push((
                u * u * q0.0 + 2.0 * u * t * qc.0 + t * t * q2.0,
                u * u * q0.1 + 2.0 * u * t * qc.1 + t * t * q2.1,
            ));
        }
        raw.push(inner);
        for i in 1..ARC_STEPS {
            let t = i as f32 / ARC_STEPS as f32;
            let a = inner_angle + (outer_angle - inner_angle) * t;
            raw.push((CX + RADIUS * a.cos(), CY + RADIUS * a.sin()));
        }
    }

    let mut pts: Vec<Point<Pixels>> = raw
        .into_iter()
        .map(|(rx, ry)| {
            let ix = inset_px + (rx / REF_W) * inner_w;
            let iy = inset_px + (ry / REF_H) * inner_h;
            let mx = if mirrored { w - ix } else { ix };
            point(px(ox + mx), px(oy + iy))
        })
        .collect();
    if mirrored {
        pts.reverse();
    }
    Some(pts)
}

/// Filled curved bottom orbital sector blade — verbatim port of `HUDNavigation.swift::bottomSectorPath`
/// scaled from the `144×65` reference space into `bounds`.
pub fn bottom_sector_blade_path(
    bounds: Bounds<Pixels>,
    mirrored: bool,
    inset_px: f32,
    stripe: bool,
) -> Option<Path<Pixels>> {
    let pts = bottom_sector_blade_points(bounds, mirrored, inset_px, stripe)?;
    build_closed_fill(&pts)
}

/// Stroked curved bottom orbital sector blade outline matching [`bottom_sector_blade_path`].
pub fn bottom_sector_blade_stroke_path(
    bounds: Bounds<Pixels>,
    mirrored: bool,
    inset_px: f32,
    stroke_w: Pixels,
) -> Option<Path<Pixels>> {
    let pts = bottom_sector_blade_points(bounds, mirrored, inset_px, false)?;
    build_closed_stroke(&pts, stroke_w)
}

/// Fast O(N) min/max/avg bucket decimation for large time-series (e.g. 36,000 perf samples
/// down to `<= 2 × viewport_width_px`).
///
/// Preserves exact peak spikes (`max`) and 1% low dips (`min`) while filtering NaN/Inf values.
/// Returns `Vec<(min, max, avg)>`.
pub fn decimate_min_max(samples: &[f32], max_buckets: usize) -> Vec<(f32, f32, f32)> {
    let n = samples.len();
    if n == 0 || max_buckets == 0 {
        return Vec::new();
    }

    if n <= max_buckets {
        return samples
            .iter()
            .map(|&v| if v.is_finite() { (v, v, v) } else { (0.0, 0.0, 0.0) })
            .collect();
    }

    let mut out = Vec::with_capacity(max_buckets);
    for bucket in 0..max_buckets {
        let start = bucket * n / max_buckets;
        let end = ((bucket + 1) * n / max_buckets).max(start + 1).min(n);

        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        let mut sum = 0.0_f64;
        let mut count = 0usize;

        for &v in &samples[start..end] {
            if v.is_finite() {
                if v < lo {
                    lo = v;
                }
                if v > hi {
                    hi = v;
                }
                sum += f64::from(v);
                count += 1;
            }
        }

        if count == 0 {
            out.push((0.0, 0.0, 0.0));
        } else {
            out.push((lo, hi, (sum / count as f64) as f32));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::size;

    #[test]
    fn decimate_min_max_handles_36000_samples_and_preserves_spikes() {
        let mut samples = vec![60.0_f32; 36_000];
        samples[12_345] = 4.5; // sharp 1% low dip
        samples[24_680] = 240.0; // sharp peak
        samples[100] = f32::NAN;
        samples[101] = f32::INFINITY;

        let buckets = decimate_min_max(&samples, 600);
        assert_eq!(buckets.len(), 600);

        let global_min = buckets
            .iter()
            .map(|b| b.0)
            .fold(f32::INFINITY, f32::min);
        let global_max = buckets
            .iter()
            .map(|b| b.1)
            .fold(f32::NEG_INFINITY, f32::max);

        assert!((global_min - 4.5).abs() < 1e-4);
        assert!((global_max - 240.0).abs() < 1e-4);
        assert!(buckets.iter().all(|(lo, hi, avg)| lo.is_finite() && hi.is_finite() && avg.is_finite() && lo <= avg && avg <= hi));
    }

    #[test]
    fn decimate_min_max_handles_edge_cases() {
        assert!(decimate_min_max(&[], 100).is_empty());
        assert!(decimate_min_max(&[1.0, 2.0], 0).is_empty());
        assert_eq!(
            decimate_min_max(&[10.0, f32::NAN, 20.0], 10),
            vec![(10.0, 10.0, 10.0), (0.0, 0.0, 0.0), (20.0, 20.0, 20.0)]
        );
    }

    #[test]
    fn path_builders_guard_nan_inf_and_zero_geometry() {
        let nan_bounds = Bounds::new(point(px(f32::NAN), px(0.)), size(px(100.), px(40.)));
        let zero_bounds = Bounds::new(point(px(0.), px(0.)), size(px(0.), px(40.)));
        let valid_bounds = Bounds::new(point(px(10.), px(10.)), size(px(120.), px(40.)));

        assert!(chamfered_rect_path(nan_bounds, px(9.)).is_none());
        assert!(chamfered_rect_path(zero_bounds, px(9.)).is_none());
        assert!(chamfered_rect_path(valid_bounds, px(9.)).is_some());
        assert!(chamfered_rect_path(valid_bounds, px(f32::NAN)).is_some());
        assert!(chamfered_stroke_path(valid_bounds, px(9.), px(1.5)).is_some());
        assert!(chamfered_stroke_path(valid_bounds, px(9.), px(f32::NAN)).is_none());

        assert!(diagonal_hatch_path(nan_bounds, px(6.), px(1.5)).is_none());
        assert!(diagonal_hatch_path(valid_bounds, px(6.), px(1.5)).is_some());
        assert!(diagonal_hatch_paths(nan_bounds, px(6.), px(1.5)).is_empty());
        assert_eq!(diagonal_hatch_paths(valid_bounds, px(6.), px(1.5)).len(), 1);
        assert!(diagonal_hatch_filled_path(valid_bounds, px(5.), px(5.)).is_some());

        assert!(
            arc_stroke_path(point(px(f32::NAN), px(50.)), px(30.), 0.0, 180.0, px(2.), 32)
                .is_none()
        );
        assert!(
            arc_stroke_path(point(px(50.), px(50.)), px(30.), -90.0, 180.0, px(2.), 32).is_some()
        );
        assert!(
            arc_stroke_path(point(px(50.), px(50.)), px(30.), 0.0, 360.0, px(2.), 48).is_some()
        );

        // Collinear & NaN triangles rejected; valid triangle accepted
        assert!(triangle_path(point(px(0.), px(0.)), point(px(10.), px(0.)), point(px(20.), px(0.))).is_none());
        assert!(triangle_path(point(px(f32::NAN), px(0.)), point(px(10.), px(0.)), point(px(5.), px(10.))).is_none());
        assert!(triangle_path(point(px(0.), px(10.)), point(px(5.), px(0.)), point(px(10.), px(10.))).is_some());

        let brackets = l_bracket_paths(valid_bounds, px(8.), px(2.));
        assert!(brackets.iter().all(Option::is_some));
        assert!(top_left_l_bracket_path(valid_bounds, px(8.), px(2.)).is_some());

        // PerspectiveQuad & holographic callout helpers
        let flat = PerspectiveQuad::from_bounds(valid_bounds);
        let tilted = PerspectiveQuad::foreshortened(valid_bounds, 0.25, 0.20, 0.85);
        assert!(tilted.top_left.x > flat.top_left.x);
        assert!(tilted.top_right.y > flat.top_right.y);
        assert!(tilted.bottom_right.y < flat.bottom_right.y);
        assert!(perspective_quad_path(tilted).is_some());
        assert!(perspective_quad_stroke_path(tilted, px(1.5)).is_some());
        assert!(perspective_chamfered_quad_path(tilted, px(10.)).is_some());
        assert!(perspective_chamfered_stroke_path(tilted, px(10.), px(1.0)).is_some());
        assert!(perspective_quad_path(tilted.shifted(px(4.), px(5.)).inset(px(2.))).is_some());

        let nan_quad = PerspectiveQuad::new(
            point(px(f32::NAN), px(0.)),
            point(px(100.), px(0.)),
            point(px(100.), px(50.)),
            point(px(0.), px(50.)),
        );
        assert!(perspective_quad_path(nan_quad).is_none());
        assert!(perspective_chamfered_quad_path(nan_quad, px(8.)).is_none());

        assert!(diagonal_glass_sheen_path(valid_bounds, 0.35, 0.14).is_some());
        assert!(diagonal_glass_sheen_path(nan_bounds, 0.35, 0.14).is_none());
        assert!(
            leader_callout_path(
                point(px(10.), px(10.)),
                point(px(24.), px(24.)),
                point(px(90.), px(24.)),
                px(1.5),
            )
            .is_some()
        );
        assert!(
            leader_callout_path(
                point(px(f32::NAN), px(10.)),
                point(px(24.), px(24.)),
                point(px(90.), px(24.)),
                px(1.5),
            )
            .is_none()
        );
    }

    #[test]
    fn curved_annular_band_supports_positive_zero_and_negative_insets() {
        let center = point(px(500.0), px(320.0));
        let r_inner = 230.0;
        let r_outer = 370.0;
        let y_top = 200.0;
        let y_bot = 285.0;

        // Zero, positive (recessed inner rim), and negative (expanded floating outer border)
        for inset in [-3.5_f32, 0.0, 5.5] {
            assert!(
                curved_annular_band_path(center, r_inner, r_outer, y_top, y_bot, 6.0, inset, 16)
                    .is_some(),
                "fill path failed for inset={inset}"
            );
            assert!(
                curved_annular_band_stroke_path(
                    center,
                    r_inner,
                    r_outer,
                    y_top,
                    y_bot,
                    6.0,
                    inset,
                    px(1.0),
                    16,
                )
                .is_some(),
                "stroke path failed for inset={inset}"
            );
        }

        // Verify negative inset strictly expands bounding box outward, positive shrinks inward
        let pts_neg = curved_annular_band_points(center, r_inner, r_outer, y_top, y_bot, 6.0, -3.5, 16)
            .unwrap();
        let pts_zero = curved_annular_band_points(center, r_inner, r_outer, y_top, y_bot, 6.0, 0.0, 16)
            .unwrap();
        let pts_pos = curved_annular_band_points(center, r_inner, r_outer, y_top, y_bot, 6.0, 5.5, 16)
            .unwrap();

        let bbox = |pts: &[Point<Pixels>]| -> (f32, f32, f32, f32) {
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for p in pts {
                let x: f32 = p.x.into();
                let y: f32 = p.y.into();
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
            (min_x, max_x, min_y, max_y)
        };
        let b_neg = bbox(&pts_neg);
        let b_zero = bbox(&pts_zero);
        let b_pos = bbox(&pts_pos);
        assert!(b_neg.0 < b_zero.0 && b_zero.0 < b_pos.0);
        assert!(b_neg.1 > b_zero.1 && b_zero.1 > b_pos.1);
        assert!(b_neg.2 < b_zero.2 && b_zero.2 < b_pos.2);
        assert!(b_neg.3 > b_zero.3 && b_zero.3 > b_pos.3);

        // Sharp corners (corner_radius = 0) and oversized corner_radius safely clamped
        assert!(
            curved_annular_band_path(center, r_inner, r_outer, y_top, y_bot, 0.0, 0.0, 12).is_some()
        );
        assert!(
            curved_annular_band_path(center, r_inner, r_outer, y_top, y_bot, 999.0, 0.0, 12)
                .is_some()
        );

        // Guards: NaN, inverted radii, y outside inner circle, non-positive stroke
        assert!(
            curved_annular_band_path(center, f32::NAN, r_outer, y_top, y_bot, 4.0, 0.0, 12)
                .is_none()
        );
        assert!(
            curved_annular_band_path(center, 370.0, 230.0, y_top, y_bot, 4.0, 0.0, 12).is_none()
        );
        assert!(
            curved_annular_band_path(center, r_inner, r_outer, 20.0, 285.0, 4.0, 0.0, 12).is_none()
        );
        assert!(
            curved_annular_band_path(center, r_inner, r_outer, 285.0, 200.0, 4.0, 0.0, 12)
                .is_none()
        );
        assert!(
            curved_annular_band_stroke_path(
                center,
                r_inner,
                r_outer,
                y_top,
                y_bot,
                4.0,
                0.0,
                px(0.0),
                12,
            )
            .is_none()
        );
    }

    #[test]
    fn rounded_slanted_plate_supports_positive_zero_and_negative_insets() {
        let bounds = Bounds::new(point(px(20.0), px(30.0)), size(px(140.0), px(72.0)));
        for slant in [-8.0_f32, 0.0, 9.0] {
            for inset in [-3.0_f32, 0.0, 4.0] {
                assert!(
                    rounded_slanted_plate_path(bounds, px(slant), px(4.0), px(inset)).is_some(),
                    "fill failed for slant={slant} inset={inset}"
                );
                assert!(
                    rounded_slanted_plate_stroke_path(
                        bounds,
                        px(slant),
                        px(4.0),
                        px(inset),
                        px(0.65),
                    )
                    .is_some(),
                    "stroke failed for slant={slant} inset={inset}"
                );
            }
        }

        // Negative inset expands outward compared to zero inset
        let p_neg = rounded_slanted_plate_points(bounds, px(9.0), px(4.0), px(-3.0)).unwrap();
        let p_zero = rounded_slanted_plate_points(bounds, px(9.0), px(4.0), px(0.0)).unwrap();
        let min_y_neg = p_neg
            .iter()
            .map(|p| f32::from(p.y))
            .fold(f32::INFINITY, f32::min);
        let min_y_zero = p_zero
            .iter()
            .map(|p| f32::from(p.y))
            .fold(f32::INFINITY, f32::min);
        assert!(min_y_neg < min_y_zero);

        // Degenerate / NaN guards
        assert!(rounded_slanted_plate_path(bounds, px(f32::NAN), px(4.0), px(0.0)).is_none());
        assert!(rounded_slanted_plate_path(bounds, px(9.0), px(4.0), px(40.0)).is_none());
        assert!(
            rounded_slanted_plate_stroke_path(bounds, px(9.0), px(4.0), px(0.0), px(-1.0))
                .is_none()
        );
    }

    #[test]
    fn bottom_sector_blade_supports_positive_zero_negative_insets_mirrored_and_stripe() {
        let bounds = Bounds::new(point(px(100.0), px(400.0)), size(px(144.0), px(65.0)));
        for mirrored in [false, true] {
            for inset in [-2.5_f32, 0.0, 2.5] {
                assert!(
                    bottom_sector_blade_path(bounds, mirrored, inset, false).is_some(),
                    "blade fill failed mirrored={mirrored} inset={inset}"
                );
                assert!(
                    bottom_sector_blade_path(bounds, mirrored, inset, true).is_some(),
                    "stripe fill failed mirrored={mirrored} inset={inset}"
                );
                assert!(
                    bottom_sector_blade_stroke_path(bounds, mirrored, inset, px(1.0)).is_some(),
                    "blade stroke failed mirrored={mirrored} inset={inset}"
                );
            }
        }

        // Verify reflection symmetry across bounds horizontal midpoint
        let left_pts = bottom_sector_blade_points(bounds, false, 0.0, false).unwrap();
        let right_pts = bottom_sector_blade_points(bounds, true, 0.0, false).unwrap();
        let left_min_x = left_pts
            .iter()
            .map(|p| f32::from(p.x))
            .fold(f32::INFINITY, f32::min);
        let right_max_x = right_pts
            .iter()
            .map(|p| f32::from(p.x))
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((left_min_x - 100.0).abs() < 0.5);
        assert!((right_max_x - 244.0).abs() < 0.5);

        // Guards
        assert!(bottom_sector_blade_path(bounds, false, f32::NAN, false).is_none());
        assert!(bottom_sector_blade_path(bounds, false, 40.0, false).is_none());
        assert!(bottom_sector_blade_stroke_path(bounds, false, 0.0, px(0.0)).is_none());
    }
}
