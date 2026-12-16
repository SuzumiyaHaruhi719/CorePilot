//! `ef::shape`: pure Endfield geometry and painters (`design-system/API.md`).

use std::f32::consts::{FRAC_PI_2, SQRT_2, TAU};

use gpui_kit::{
    fill, linear_color_stop, linear_gradient, point, px, size, Bounds, ContentMask, Hsla, Path,
    PathBuilder, Pixels, Point, Window,
};
use smallvec::SmallVec;

use super::tokens::Ef;
use crate::geometry::{arc_stroke_path, perspective_quad_path, triangle_path, PerspectiveQuad};

/// Which corners of a rectangle are cut at 45 degrees.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cut {
    /// Cuts the top-left corner.
    pub tl: bool,
    /// Cuts the top-right corner.
    pub tr: bool,
    /// Cuts the bottom-right corner.
    pub br: bool,
    /// Cuts the bottom-left corner.
    pub bl: bool,
}

impl Cut {
    /// No corner cut.
    pub const NONE: Self = Self {
        tl: false,
        tr: false,
        br: false,
        bl: false,
    };
    /// Only the top-right corner cut.
    pub const TR: Self = Self {
        tl: false,
        tr: true,
        br: false,
        bl: false,
    };
    /// Top-right and bottom-left corners cut.
    pub const TR_BL: Self = Self {
        tl: false,
        tr: true,
        br: false,
        bl: true,
    };
}

/// Chamfer of a row plate, px.
pub const ROW_CUT: f32 = 11.0;
/// Chamfer of a primary or light button, px.
pub const BUTTON_CUT: f32 = 9.0;
/// Right-edge slant of a first-level tab wedge, px.
pub const WEDGE: f32 = 12.0;
/// Perpendicular distance between hatch lines, px.
pub const HATCH_PITCH: f32 = 3.5;

const MIN_ALPHA: f32 = 0.002;
const MIN_EXTENT: f32 = 1.0;
const HATCH_LINE: f32 = 1.0;
const ARC_STEP_DEG: f32 = 6.0;
const AXIS_EPSILON: f32 = 1e-3;
const POINT_EPSILON: f32 = 1e-3;
const MAX_QUADS: usize = 4000;
const MAX_STRIPES: usize = 4000;
const MAX_GRID_DOTS: usize = 4000;
const MAX_GRID_LINES: usize = 600;
const MAX_LINE_DOTS: usize = 2000;
const MAX_FLOOR_DOTS: usize = 4000;
const FLOOR_FALLOFF: f32 = 0.6;
const FLOOR_NEAR_DOT: f32 = 3.0;

#[derive(Clone, Copy)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    fn of(bounds: Bounds<Pixels>) -> Option<Self> {
        let x0: f32 = bounds.origin.x.into();
        let y0: f32 = bounds.origin.y.into();
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        let x1 = x0 + w;
        let y1 = y0 + h;
        let finite = x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite();
        (finite && w >= MIN_EXTENT && h >= MIN_EXTENT).then_some(Self { x0, y0, x1, y1 })
    }

    fn w(self) -> f32 {
        self.x1 - self.x0
    }

    fn h(self) -> f32 {
        self.y1 - self.y0
    }
}

#[derive(Clone, Copy)]
struct Segment {
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
}

impl Segment {
    fn ortho(a: Point<Pixels>, b: Point<Pixels>) -> Option<Self> {
        let seg = Self {
            ax: a.x.into(),
            ay: a.y.into(),
            bx: b.x.into(),
            by: b.y.into(),
        };
        let finite =
            seg.ax.is_finite() && seg.ay.is_finite() && seg.bx.is_finite() && seg.by.is_finite();
        let aligned =
            (seg.ax - seg.bx).abs() <= AXIS_EPSILON || (seg.ay - seg.by).abs() <= AXIS_EPSILON;
        (finite && aligned).then_some(seg)
    }

    fn len(self) -> f32 {
        (self.bx - self.ax).hypot(self.by - self.ay)
    }

    fn head(self, t: f32) -> Self {
        Self {
            bx: self.ax + (self.bx - self.ax) * t,
            by: self.ay + (self.by - self.ay) * t,
            ..self
        }
    }
}

#[inline]
fn visible(color: Hsla) -> bool {
    color.a > MIN_ALPHA
}

#[inline]
fn finite_point(p: Point<Pixels>) -> Option<(f32, f32)> {
    let x: f32 = p.x.into();
    let y: f32 = p.y.into();
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

#[inline]
fn paint_rect(window: &mut Window, x: f32, y: f32, w: f32, h: f32, color: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        color,
    ));
}

fn clamp_cut(cut: f32, rect: Rect) -> f32 {
    if cut.is_finite() {
        cut.clamp(0.0, rect.w().min(rect.h()) * 0.5)
    } else {
        0.0
    }
}

/// True when a chamfer of `cut` px on `corners` of `rect` leaves the plain rectangle (LD8).
fn is_plain(cut: f32, corners: Cut, rect: Rect) -> bool {
    corners == Cut::NONE || clamp_cut(cut, rect) <= 0.0
}

fn clip_half(poly: &[(f32, f32)], side: impl Fn(f32, f32) -> f32) -> SmallVec<[(f32, f32); 8]> {
    let mut out = SmallVec::new();
    let Some(&last) = poly.last() else {
        return out;
    };
    let mut prev = last;
    let mut prev_d = side(prev.0, prev.1);
    for &cur in poly {
        let cur_d = side(cur.0, cur.1);
        if (prev_d >= 0.0) != (cur_d >= 0.0) {
            let t = prev_d / (prev_d - cur_d);
            out.push((prev.0 + (cur.0 - prev.0) * t, prev.1 + (cur.1 - prev.1) * t));
        }
        if cur_d >= 0.0 {
            out.push(cur);
        }
        prev = cur;
        prev_d = cur_d;
    }
    out
}

fn same_point(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() <= POINT_EPSILON && (a.1 - b.1).abs() <= POINT_EPSILON
}

fn trace_polygon(builder: &mut PathBuilder, poly: &[(f32, f32)]) {
    let Some((&(x0, y0), rest)) = poly.split_first() else {
        return;
    };
    builder.move_to(point(px(x0), px(y0)));
    for &(x, y) in rest {
        builder.line_to(point(px(x), px(y)));
    }
    builder.close();
}

fn stripe_path(rect: Rect, stripe: f32, period: f32) -> Option<Path<Pixels>> {
    let band = stripe * SQRT_2;
    let step = period * SQRT_2;
    let start = rect.x0 + rect.y0;
    let end = rect.x1 + rect.y1;
    let corners = [
        (rect.x0, rect.y0),
        (rect.x1, rect.y0),
        (rect.x1, rect.y1),
        (rect.x0, rect.y1),
    ];
    let mut builder = PathBuilder::fill();
    let mut any = false;
    for i in 0..MAX_STRIPES {
        let c0 = start + step * i as f32;
        if c0 >= end {
            break;
        }
        let c1 = c0 + band;
        let above = clip_half(&corners, |x, y| x + y - c0);
        let poly = clip_half(&above, |x, y| c1 - (x + y));
        if poly.len() < 3 {
            continue;
        }
        trace_polygon(&mut builder, &poly);
        any = true;
    }
    if any {
        builder.build().ok()
    } else {
        None
    }
}

fn paint_masked(window: &mut Window, bounds: Bounds<Pixels>, path: Path<Pixels>, color: Hsla) {
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        window.paint_path(path, color);
    });
}

fn paint_ortho_segment(window: &mut Window, seg: Segment, width: f32, color: Hsla) {
    let half = width * 0.5;
    let x0 = seg.ax.min(seg.bx) - half;
    let y0 = seg.ay.min(seg.by) - half;
    let x1 = seg.ax.max(seg.bx) + half;
    let y1 = seg.ay.max(seg.by) + half;
    paint_rect(window, x0, y0, x1 - x0, y1 - y0, color);
}

fn grid_lines(rect: Rect, step: f32, color: Hsla) -> Option<(usize, usize)> {
    if !visible(color) || !step.is_finite() || step < MIN_EXTENT {
        return None;
    }
    let count = |span: f32| {
        (((span - 1.0) / step).floor() as usize)
            .saturating_add(1)
            .min(MAX_QUADS)
    };
    Some((count(rect.w()), count(rect.h())))
}

fn paint_grid_lines(
    window: &mut Window,
    rect: Rect,
    step: f32,
    lines: (usize, usize),
    color: Hsla,
) {
    for i in 0..lines.0 {
        paint_rect(
            window,
            rect.x0 + step * i as f32,
            rect.y0,
            1.0,
            rect.h(),
            color,
        );
    }
    for j in 0..lines.1 {
        paint_rect(
            window,
            rect.x0,
            rect.y0 + step * j as f32,
            rect.w(),
            1.0,
            color,
        );
    }
}

/// Closed outline of `bounds` with the listed corners cut at 45 degrees by `cut` px.
pub fn chamfer_path(bounds: Bounds<Pixels>, cut: f32, corners: Cut) -> Option<Path<Pixels>> {
    let rect = Rect::of(bounds)?;
    let cut = clamp_cut(cut, rect);
    let leg = |on: bool| if on { cut } else { 0.0 };
    let (tl, tr, br, bl) = (
        leg(corners.tl),
        leg(corners.tr),
        leg(corners.br),
        leg(corners.bl),
    );
    let mut outline: SmallVec<[(f32, f32); 8]> = SmallVec::new();
    for vertex in [
        (rect.x0 + tl, rect.y0),
        (rect.x1 - tr, rect.y0),
        (rect.x1, rect.y0 + tr),
        (rect.x1, rect.y1 - br),
        (rect.x1 - br, rect.y1),
        (rect.x0 + bl, rect.y1),
        (rect.x0, rect.y1 - bl),
        (rect.x0, rect.y0 + tl),
    ] {
        if !outline.last().is_some_and(|&last| same_point(last, vertex)) {
            outline.push(vertex);
        }
    }
    if outline.len() > 1 && same_point(outline[0], outline[outline.len() - 1]) {
        outline.pop();
    }
    let mut builder = PathBuilder::fill();
    trace_polygon(&mut builder, &outline);
    builder.build().ok()
}

/// Rectangle whose right edge slants: top-right at (right, top), bottom-right at (right - slant, bottom).
pub fn wedge_path(bounds: Bounds<Pixels>, slant: f32) -> Option<Path<Pixels>> {
    let rect = Rect::of(bounds)?;
    let slant = if slant.is_finite() {
        slant.clamp(0.0, rect.w())
    } else {
        0.0
    };
    perspective_quad_path(PerspectiveQuad::new(
        point(px(rect.x0), px(rect.y0)),
        point(px(rect.x1), px(rect.y0)),
        point(px(rect.x1 - slant), px(rect.y1)),
        point(px(rect.x0), px(rect.y1)),
    ))
}

/// Right-pointing solid triangle inscribed in `bounds`.
pub fn play_path(bounds: Bounds<Pixels>) -> Option<Path<Pixels>> {
    let rect = Rect::of(bounds)?;
    let mid_y = (rect.y0 + rect.y1) * 0.5;
    triangle_path(
        point(px(rect.x0), px(rect.y0)),
        point(px(rect.x1), px(mid_y)),
        point(px(rect.x0), px(rect.y1)),
    )
}

/// Down-pointing solid triangle inscribed in `bounds` (carets, bubble arrows).
pub fn caret_path(bounds: Bounds<Pixels>) -> Option<Path<Pixels>> {
    let rect = Rect::of(bounds)?;
    let mid_x = (rect.x0 + rect.x1) * 0.5;
    triangle_path(
        point(px(rect.x0), px(rect.y0)),
        point(px(rect.x1), px(rect.y0)),
        point(px(mid_x), px(rect.y1)),
    )
}

/// Stroked circular arc (degrees, 0 = east, clockwise), `width` px thick.
pub fn arc_path(
    center: Point<Pixels>,
    radius: f32,
    start_deg: f32,
    end_deg: f32,
    width: f32,
) -> Option<Path<Pixels>> {
    finite_point(center)?;
    let finite = radius.is_finite() && start_deg.is_finite() && end_deg.is_finite();
    if !finite || !width.is_finite() || radius < MIN_EXTENT || width <= 0.0 {
        return None;
    }
    let sweep = (end_deg - start_deg).abs().min(360.0);
    let steps = (sweep / ARC_STEP_DEG).ceil() as usize;
    arc_stroke_path(center, px(radius), start_deg, end_deg, px(width), steps)
}

/// Every corner of the convex polygon `points` replaced by a quadratic curve of 7 points from
/// `min(r, side / 2)` before the corner to as far after it, in the polygon's order.
pub fn round_poly(points: &[(f32, f32)], r: f32) -> Vec<(f32, f32)> {
    let n = points.len();
    let mut out = Vec::with_capacity(n * 7);
    for i in 0..n {
        let p1 = points[i];
        let toward = |p: (f32, f32)| {
            let (dx, dy) = (p.0 - p1.0, p.1 - p1.1);
            let len = dx.hypot(dy);
            let t = if len > 0.0 { r.min(len / 2.0) / len } else { 0.0 };
            (p1.0 + dx * t, p1.1 + dy * t)
        };
        let a = toward(points[(i + n - 1) % n]);
        let b = toward(points[(i + 1) % n]);
        for step in 0..7 {
            let s = step as f32 / 6.0;
            let (wa, wp, wb) = ((1.0 - s) * (1.0 - s), 2.0 * s * (1.0 - s), s * s);
            out.push((
                wa * a.0 + wp * p1.0 + wb * b.0,
                wa * a.1 + wp * p1.1 + wb * b.1,
            ));
        }
    }
    out
}

/// True when `points` can make a polygon: three or more, all finite.
fn poly_ok(points: &[(f32, f32)]) -> bool {
    points.len() >= 3 && points.iter().all(|p| p.0.is_finite() && p.1.is_finite())
}

/// Traces the closed polygon `points` into `builder`.
fn trace_poly(mut builder: PathBuilder, points: &[(f32, f32)]) -> Option<Path<Pixels>> {
    let at = |(x, y): (f32, f32)| point(px(x), px(y));
    builder.move_to(at(points[0]));
    for &p in &points[1..] {
        builder.line_to(at(p));
    }
    builder.close();
    builder.build().ok()
}

/// The filled polygon `points`; `None` under three points or with a non-finite one.
pub fn poly_path(points: &[(f32, f32)]) -> Option<Path<Pixels>> {
    if !poly_ok(points) {
        return None;
    }
    trace_poly(PathBuilder::fill(), points)
}

/// The closed outline of the polygon `points`, `width` wide; `None` on the inputs `poly_path`
/// refuses.
pub fn poly_stroke(points: &[(f32, f32)], width: f32) -> Option<Path<Pixels>> {
    if !poly_ok(points) {
        return None;
    }
    trace_poly(PathBuilder::stroke(px(width)), points)
}

/// The four corners of a thin quad along the segment `a → b`, half of `width` to each side; `None`
/// for a segment shorter than 0.01 or non-finite input.
pub fn line_quad(a: (f32, f32), b: (f32, f32), width: f32) -> Option<[(f32, f32); 4]> {
    let finite = [a.0, a.1, b.0, b.1, width].iter().all(|v| v.is_finite());
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if !finite || len < 0.01 {
        return None;
    }
    let half = width * 0.5;
    let (nx, ny) = (-dy / len * half, dx / len * half);
    Some([
        (a.0 - nx, a.1 - ny),
        (b.0 - nx, b.1 - ny),
        (b.0 + nx, b.1 + ny),
        (a.0 + nx, a.1 + ny),
    ])
}

/// Fills `bounds` with the listed corners chamfered by `cut` px. When nothing is cut (no corner,
/// or a cut of 0 once clamped) it paints the plain rectangle as a quad and builds no path.
pub fn paint_chamfer(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    cut: f32,
    corners: Cut,
    fill: Hsla,
) {
    if !visible(fill) {
        return;
    }
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    if is_plain(cut, corners, rect) {
        paint_rect(window, rect.x0, rect.y0, rect.w(), rect.h(), fill);
    } else if let Some(path) = chamfer_path(bounds, cut, corners) {
        window.paint_path(path, fill);
    }
}

/// Plate surface: top-right chamfered fill, 1 px top edge short of the cut, 2 px bottom edge.
/// With a cut of 0 once clamped the face is the plain rectangle, painted as a quad.
pub fn paint_plate(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    cut: f32,
    fill: Hsla,
    edge_top: Hsla,
    edge_bottom: Hsla,
) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    let cut = clamp_cut(cut, rect);
    if visible(fill) {
        if is_plain(cut, Cut::TR, rect) {
            paint_rect(window, rect.x0, rect.y0, rect.w(), rect.h(), fill);
        } else if let Some(path) = chamfer_path(bounds, cut, Cut::TR) {
            window.paint_path(path, fill);
        }
    }
    if visible(edge_top) {
        paint_rect(window, rect.x0, rect.y0, rect.w() - cut, 1.0, edge_top);
    }
    if visible(edge_bottom) {
        paint_rect(window, rect.x0, rect.y1 - 2.0, rect.w(), 2.0, edge_bottom);
    }
}

/// Fills the wedge of `bounds` whose right edge slants by `slant` px.
pub fn paint_wedge(window: &mut Window, bounds: Bounds<Pixels>, slant: f32, fill: Hsla) {
    if !visible(fill) {
        return;
    }
    if let Some(path) = wedge_path(bounds, slant) {
        window.paint_path(path, fill);
    }
}

/// 45 degree hatch, lines running bottom-left to top-right, 1 px thick every `HATCH_PITCH` px, clipped to bounds.
pub fn paint_hatch(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    if !visible(color) {
        return;
    }
    if let Some(path) = stripe_path(rect, HATCH_LINE, HATCH_PITCH) {
        paint_masked(window, bounds, path, color);
    }
}

/// 45 degree two-color hazard stripes, each `stripe` px wide, clipped to bounds.
pub fn paint_hazard(window: &mut Window, bounds: Bounds<Pixels>, a: Hsla, b: Hsla, stripe: f32) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    if visible(a) {
        paint_rect(window, rect.x0, rect.y0, rect.w(), rect.h(), a);
    }
    if !visible(b) || !stripe.is_finite() || stripe < MIN_EXTENT {
        return;
    }
    if let Some(path) = stripe_path(rect, stripe, stripe * 2.0) {
        paint_masked(window, bounds, path, b);
    }
}

/// 1 px vertical ticks every `pitch` px across bounds.
pub fn paint_tick_ladder(window: &mut Window, bounds: Bounds<Pixels>, pitch: f32, color: Hsla) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    if !visible(color) || !pitch.is_finite() || pitch < MIN_EXTENT {
        return;
    }
    for i in 0..MAX_QUADS {
        let x = rect.x0 + pitch * i as f32;
        if x > rect.x1 - 1.0 {
            break;
        }
        paint_rect(window, x, rect.y0, 1.0, rect.h(), color);
    }
}

/// `count` 1 px ticks spread evenly across bounds, both ends included.
pub fn paint_ticks(window: &mut Window, bounds: Bounds<Pixels>, count: usize, color: Hsla) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    if !visible(color) || count < 2 {
        return;
    }
    let count = count.min(MAX_QUADS);
    let step = (rect.w() - 1.0) / (count - 1) as f32;
    for i in 0..count {
        paint_rect(
            window,
            rect.x0 + step * i as f32,
            rect.y0,
            1.0,
            rect.h(),
            color,
        );
    }
}

/// 1 px horizontal and vertical bars of length `size` crossing at `center`.
pub fn paint_crosshair(window: &mut Window, center: Point<Pixels>, size: f32, color: Hsla) {
    let Some((cx, cy)) = finite_point(center) else {
        return;
    };
    if !visible(color) || !size.is_finite() || size < MIN_EXTENT {
        return;
    }
    let half = size * 0.5;
    paint_rect(window, cx - half, cy - 0.5, size, 1.0, color);
    paint_rect(window, cx - 0.5, cy - half, 1.0, size, color);
}

/// Four L marks of arm `len`, `thick` px, placed `outset` px outside bounds.
pub fn paint_corner_marks(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    len: f32,
    thick: f32,
    outset: f32,
    color: Hsla,
) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    let finite = len.is_finite() && thick.is_finite() && outset.is_finite();
    if !visible(color) || !finite || len <= 0.0 || thick <= 0.0 {
        return;
    }
    let x0 = rect.x0 - outset;
    let y0 = rect.y0 - outset;
    let x1 = rect.x1 + outset;
    let y1 = rect.y1 + outset;
    if x1 - x0 < MIN_EXTENT || y1 - y0 < MIN_EXTENT {
        return;
    }
    for (hx, hy, vx, vy) in [
        (x0, y0, x0, y0),
        (x1 - len, y0, x1 - thick, y0),
        (x1 - len, y1 - thick, x1 - thick, y1 - len),
        (x0, y1 - thick, x0, y1 - len),
    ] {
        paint_rect(window, hx, hy, len, thick, color);
        paint_rect(window, vx, vy, thick, len, color);
    }
}

/// Square dots of `dot` px every `pitch` px, aligned to the bounds origin.
pub fn paint_dot_grid(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    pitch: f32,
    dot: f32,
    color: Hsla,
) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    let finite = pitch.is_finite() && dot.is_finite();
    if !visible(color) || !finite || pitch < MIN_EXTENT || dot <= 0.0 {
        return;
    }
    if dot > rect.w() || dot > rect.h() {
        return;
    }
    let count = |pitch: f32| {
        (
            (((rect.w() - dot) / pitch).floor() as usize).saturating_add(1),
            (((rect.h() - dot) / pitch).floor() as usize).saturating_add(1),
        )
    };
    let mut pitch = pitch;
    let (mut nx, mut ny) = count(pitch);
    while nx.saturating_mul(ny) > MAX_GRID_DOTS {
        pitch *= 2.0;
        (nx, ny) = count(pitch);
    }
    for j in 0..ny {
        let y = rect.y0 + pitch * j as f32;
        for i in 0..nx {
            paint_rect(window, rect.x0 + pitch * i as f32, y, dot, dot, color);
        }
    }
}

/// 1 px lines: minor every `minor` px, major every `major` px.
pub fn paint_blueprint_grid(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    minor: f32,
    major: f32,
    minor_color: Hsla,
    major_color: Hsla,
) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    let minor_lines = grid_lines(rect, minor, minor_color);
    let major_lines = grid_lines(rect, major, major_color);
    let total = [minor_lines, major_lines]
        .into_iter()
        .flatten()
        .fold(0usize, |sum, (nx, ny)| sum + nx + ny);
    if let Some(lines) = minor_lines.filter(|_| total <= MAX_GRID_LINES) {
        paint_grid_lines(window, rect, minor, lines, minor_color);
    }
    if let Some(lines) = major_lines {
        paint_grid_lines(window, rect, major, lines, major_color);
    }
}

/// Three equal hard bands left to right: strip_magenta, strip_green, strip_yellow.
pub fn paint_tri_strip(window: &mut Window, bounds: Bounds<Pixels>, ef: &Ef) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    let third = rect.w() / 3.0;
    let edges = [rect.x0, rect.x0 + third, rect.x0 + third * 2.0, rect.x1];
    for (i, color) in [ef.strip_magenta, ef.strip_green, ef.strip_yellow]
        .into_iter()
        .enumerate()
    {
        if visible(color) {
            paint_rect(
                window,
                edges[i],
                rect.y0,
                edges[i + 1] - edges[i],
                rect.h(),
                color,
            );
        }
    }
}

/// Square dots of `dot` px centered every `dot + gap` px along the segment.
pub fn paint_dotted_line(
    window: &mut Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    dot: f32,
    gap: f32,
    color: Hsla,
) {
    let (Some((fx, fy)), Some((tx, ty))) = (finite_point(from), finite_point(to)) else {
        return;
    };
    let finite = dot.is_finite() && gap.is_finite();
    if !visible(color) || !finite || dot <= 0.0 || gap < 0.0 {
        return;
    }
    let (dx, dy) = (tx - fx, ty - fy);
    let len = dx.hypot(dy);
    if !len.is_finite() {
        return;
    }
    let step = dot + gap;
    let count = ((len / step).floor() as usize)
        .saturating_add(1)
        .min(MAX_LINE_DOTS);
    let (ux, uy) = if len > 0.0 {
        (dx / len, dy / len)
    } else {
        (0.0, 0.0)
    };
    let half = dot * 0.5;
    for i in 0..count {
        let d = step * i as f32;
        paint_rect(
            window,
            fx + ux * d - half,
            fy + uy * d - half,
            dot,
            dot,
            color,
        );
    }
}

/// Axis-aligned polyline through `points` (consecutive points must share x or y), `width` px.
pub fn paint_ortho_line(window: &mut Window, points: &[Point<Pixels>], width: f32, color: Hsla) {
    if !visible(color) || !width.is_finite() || width <= 0.0 {
        return;
    }
    for pair in points.windows(2) {
        if let Some(seg) = Segment::ortho(pair[0], pair[1]) {
            paint_ortho_segment(window, seg, width, color);
        }
    }
}

/// The first `fraction` (0..=1) of that polyline's length.
pub fn paint_ortho_progress(
    window: &mut Window,
    points: &[Point<Pixels>],
    width: f32,
    fraction: f32,
    color: Hsla,
) {
    if !visible(color) || !width.is_finite() || width <= 0.0 || !fraction.is_finite() {
        return;
    }
    let total: f32 = points
        .windows(2)
        .filter_map(|pair| Segment::ortho(pair[0], pair[1]))
        .map(Segment::len)
        .sum();
    let mut remaining = total * fraction.clamp(0.0, 1.0);
    for pair in points.windows(2) {
        if remaining <= 0.0 {
            break;
        }
        let Some(seg) = Segment::ortho(pair[0], pair[1]) else {
            continue;
        };
        let len = seg.len();
        if remaining >= len {
            paint_ortho_segment(window, seg, width, color);
            remaining -= len;
        } else {
            paint_ortho_segment(window, seg.head(remaining / len), width, color);
            break;
        }
    }
}

/// Ring with `ticks` radial ticks of `tick_len` px, plus a 1 px circle at `radius`.
pub fn paint_tick_ring(
    window: &mut Window,
    center: Point<Pixels>,
    radius: f32,
    ticks: usize,
    tick_len: f32,
    color: Hsla,
) {
    let Some((cx, cy)) = finite_point(center) else {
        return;
    };
    if !visible(color) {
        return;
    }
    let Some(circle) = arc_path(center, radius, 0.0, 360.0, 1.0) else {
        return;
    };
    window.paint_path(circle, color);
    if ticks == 0 || !tick_len.is_finite() || tick_len <= 0.0 {
        return;
    }
    let ticks = ticks.min(MAX_QUADS);
    let step = TAU / ticks as f32;
    let outer = radius + tick_len;
    let mut builder = PathBuilder::stroke(px(1.0));
    for i in 0..ticks {
        let (sin, cos) = (step * i as f32 - FRAC_PI_2).sin_cos();
        builder.move_to(point(px(cx + cos * radius), px(cy + sin * radius)));
        builder.line_to(point(px(cx + cos * outer), px(cy + sin * outer)));
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Perspective dot floor: `rows` rows of square dots receding toward the top center of bounds.
pub fn paint_dot_floor(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    rows: usize,
    near_pitch: f32,
    color: Hsla,
) {
    let Some(rect) = Rect::of(bounds) else {
        return;
    };
    if !visible(color) || rows == 0 || !near_pitch.is_finite() || near_pitch < MIN_EXTENT {
        return;
    }
    let center_x = (rect.x0 + rect.x1) * 0.5;
    let half_w = rect.w() * 0.5;
    let mut y = rect.y1;
    let mut painted = 0usize;
    for row in 0..rows {
        let s = if rows > 1 {
            1.0 - FLOOR_FALLOFF * row as f32 / (rows - 1) as f32
        } else {
            1.0
        };
        let dot = (FLOOR_NEAR_DOT * s).max(1.0);
        if y - dot < rect.y0 {
            break;
        }
        let pitch = near_pitch * s;
        let side = ((half_w - dot * 0.5) / pitch).floor().max(0.0) as usize;
        let count = side.saturating_mul(2).saturating_add(1);
        if painted.saturating_add(count) > MAX_FLOOR_DOTS {
            break;
        }
        let tint = color.alpha(color.a * s);
        for k in 0..count {
            let x = center_x + pitch * (k as f32 - side as f32) - dot * 0.5;
            paint_rect(window, x, y - dot, dot, dot, tint);
        }
        painted += count;
        y -= pitch;
    }
}

/// Colours of a floating ceramic plate (00-global-shell.md S4 Revision C) on a palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ceramic {
    /// Top of the face's gradient.
    pub face_top: Hsla,
    /// Bottom of the face's gradient.
    pub face_bottom: Hsla,
    /// Outline of the face.
    pub rim: Hsla,
    /// Fill and outline of the backing.
    pub back: Hsla,
    /// Text on the face.
    pub ink: Hsla,
    /// Secondary text on the face.
    pub ink_secondary: Hsla,
    /// Icons on the face.
    pub icon: Hsla,
}

impl Ceramic {
    /// The plate on `ef`: the white key of S4 Revision C on the dark palette; on the light one the
    /// plate turns dark, the one plate of the opposite polarity.
    pub fn of(ef: &Ef) -> Self {
        if ef.dark {
            Self {
                face_top: ef.plate.opacity(0.961),
                face_bottom: ef.plate.opacity(0.784),
                rim: ef.capsule_hover.opacity(0.784),
                back: ef.capsule_hover.opacity(0.392),
                ink: ef.plate_ink,
                ink_secondary: ef.plate_ink_secondary,
                icon: ef.plate_icon,
            }
        } else {
            Self {
                face_top: ef.control.opacity(0.961),
                face_bottom: ef.control.opacity(0.882),
                rim: ef.ink.opacity(0.784),
                back: ef.ink.opacity(0.196),
                ink: ef.on_dark,
                ink_secondary: ef.on_dark_secondary,
                icon: ef.on_dark,
            }
        }
    }
}

/// The backing of a ceramic plate: `points` moved by `offset`, rounded by `radius + 2`, filled
/// `c.back` with an outline 1.0 wide in `c.back`.
pub fn paint_ceramic_backing(
    window: &mut Window,
    points: &[(f32, f32)],
    radius: f32,
    offset: (f32, f32),
    c: &Ceramic,
) {
    let moved: SmallVec<[(f32, f32); 8]> = points
        .iter()
        .map(|p| (p.0 + offset.0, p.1 + offset.1))
        .collect();
    let back = round_poly(&moved, radius + 2.0);
    let Some(path) = poly_path(&back) else {
        return;
    };
    window.paint_path(path, c.back);
    if let Some(outline) = poly_stroke(&back, 1.0) {
        window.paint_path(outline, c.back);
    }
}

/// The face of a ceramic plate: `points` rounded by `radius`, filled with the gradient
/// `linear_gradient(180., linear_color_stop(c.face_top, 0.), linear_color_stop(c.face_bottom, 1.))`,
/// then its outline 1.3 wide in `c.rim`.
pub fn paint_ceramic_face(window: &mut Window, points: &[(f32, f32)], radius: f32, c: &Ceramic) {
    let face = round_poly(points, radius);
    let Some(path) = poly_path(&face) else {
        return;
    };
    window.paint_path(
        path,
        linear_gradient(
            180.,
            linear_color_stop(c.face_top, 0.),
            linear_color_stop(c.face_bottom, 1.),
        ),
    );
    if let Some(outline) = poly_stroke(&face, 1.3) {
        window.paint_path(outline, c.rim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceramic_follows_the_palette_table() {
        let dk = Ef::dark();
        assert_eq!(
            Ceramic::of(dk),
            Ceramic {
                face_top: dk.plate.opacity(0.961),
                face_bottom: dk.plate.opacity(0.784),
                rim: dk.capsule_hover.opacity(0.784),
                back: dk.capsule_hover.opacity(0.392),
                ink: dk.plate_ink,
                ink_secondary: dk.plate_ink_secondary,
                icon: dk.plate_icon,
            }
        );
        let lt = Ef::light();
        assert_eq!(
            Ceramic::of(lt),
            Ceramic {
                face_top: lt.control.opacity(0.961),
                face_bottom: lt.control.opacity(0.882),
                rim: lt.ink.opacity(0.784),
                back: lt.ink.opacity(0.196),
                ink: lt.on_dark,
                ink_secondary: lt.on_dark_secondary,
                icon: lt.on_dark,
            }
        );
        // The selected plate is the one of the opposite polarity: light on dark, dark on light.
        assert!(Ceramic::of(dk).face_top.l > 0.5 && Ceramic::of(lt).face_top.l < 0.5);
    }

    fn rect_bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn invalid_bounds() -> [Bounds<Pixels>; 5] {
        [
            rect_bounds(0.0, 0.0, 0.0, 0.0),
            rect_bounds(0.0, 0.0, -100.0, -40.0),
            rect_bounds(f32::NAN, 0.0, 100.0, 40.0),
            rect_bounds(0.0, 0.0, 100.0, f32::NAN),
            rect_bounds(0.0, f32::INFINITY, 100.0, 40.0),
        ]
    }

    #[test]
    fn rect_paths_reject_invalid_bounds_and_build_for_a_plate() {
        for bounds in invalid_bounds() {
            assert!(chamfer_path(bounds, ROW_CUT, Cut::TR).is_none());
            assert!(wedge_path(bounds, WEDGE).is_none());
            assert!(play_path(bounds).is_none());
            assert!(caret_path(bounds).is_none());
        }
        let plate = rect_bounds(0.0, 0.0, 100.0, 40.0);
        assert!(chamfer_path(plate, ROW_CUT, Cut::TR).is_some());
        assert!(chamfer_path(plate, BUTTON_CUT, Cut::TR_BL).is_some());
        assert!(chamfer_path(plate, ROW_CUT, Cut::NONE).is_some());
        assert!(wedge_path(plate, WEDGE).is_some());
        assert!(play_path(plate).is_some());
        assert!(caret_path(plate).is_some());
    }

    #[test]
    fn arc_path_rejects_invalid_geometry_and_builds_inside_a_plate() {
        let center = point(px(50.0), px(20.0));
        assert!(arc_path(center, 0.0, 0.0, 90.0, 2.0).is_none());
        assert!(arc_path(center, -20.0, 0.0, 90.0, 2.0).is_none());
        assert!(arc_path(center, f32::NAN, 0.0, 90.0, 2.0).is_none());
        assert!(arc_path(point(px(f32::NAN), px(20.0)), 20.0, 0.0, 90.0, 2.0).is_none());
        assert!(arc_path(center, 20.0, f32::NAN, 90.0, 2.0).is_none());
        assert!(arc_path(center, 20.0, 0.0, 90.0, 0.0).is_none());
        assert!(arc_path(center, 20.0, 0.0, 360.0, 1.0).is_some());
        assert!(arc_path(center, 20.0, -90.0, 45.0, 4.0).is_some());
    }

    #[test]
    fn cut_presets_select_the_documented_corners() {
        assert_eq!(
            Cut::TR,
            Cut {
                tl: false,
                tr: true,
                br: false,
                bl: false
            }
        );
        assert_eq!(
            Cut::TR_BL,
            Cut {
                tl: false,
                tr: true,
                br: false,
                bl: true
            }
        );
        assert_eq!(Cut::NONE, Cut::default());
    }

    #[test]
    fn oversized_or_invalid_cut_does_not_panic() {
        let plate = rect_bounds(0.0, 0.0, 100.0, 40.0);
        let all = Cut {
            tl: true,
            tr: true,
            br: true,
            bl: true,
        };
        assert!(chamfer_path(plate, 500.0, Cut::TR).is_some());
        assert!(chamfer_path(plate, 21.0, all).is_some());
        assert!(chamfer_path(rect_bounds(0.0, 0.0, 40.0, 40.0), 20.0, all).is_some());
        assert!(chamfer_path(rect_bounds(0.0, 0.0, 1.0, 1.0), 500.0, all).is_some());
        assert!(chamfer_path(plate, f32::NAN, Cut::TR).is_some());
        assert!(chamfer_path(plate, -5.0, Cut::TR_BL).is_some());
        assert!(wedge_path(plate, 500.0).is_some());
        assert!(wedge_path(plate, f32::NAN).is_some());
    }

    #[test]
    fn plain_when_no_corner_or_no_cut_is_left() {
        let rect = Rect::of(rect_bounds(0.0, 0.0, 10.0, 6.0)).expect("a 10 x 6 rect");
        assert!(is_plain(0.0, Cut::TR, rect));
        assert!(is_plain(4.0, Cut::NONE, rect));
        assert!(is_plain(f32::NAN, Cut::TR, rect));
        assert!(is_plain(-2.0, Cut::TR_BL, rect));
        assert!(!is_plain(4.0, Cut::TR, rect));
    }

    #[test]
    fn stripe_path_covers_small_and_large_bounds() {
        let small = Rect::of(rect_bounds(0.0, 0.0, 100.0, 40.0));
        let large = Rect::of(rect_bounds(0.0, 0.0, 2400.0, 1400.0));
        assert!(small
            .and_then(|r| stripe_path(r, HATCH_LINE, HATCH_PITCH))
            .is_some());
        assert!(large
            .and_then(|r| stripe_path(r, HATCH_LINE, HATCH_PITCH))
            .is_some());
        assert!(small.and_then(|r| stripe_path(r, 6.0, 12.0)).is_some());
    }

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() <= 1e-3 && (a.1 - b.1).abs() <= 1e-3
    }

    #[test]
    fn round_poly_bends_every_corner() {
        let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let round = round_poly(&square, 2.0);
        assert_eq!(round.len(), 28);
        let inside = |v: f32| (-1e-4..=10.0 + 1e-4).contains(&v);
        assert!(round.iter().all(|p| inside(p.0) && inside(p.1)));
        assert!(near(round[0], (0.0, 2.0)));
        assert!(near(round[6], (2.0, 0.0)));
        let sharp = round_poly(&square, 0.0);
        assert_eq!(sharp.len(), 28);
        assert!(sharp.iter().all(|p| square.iter().any(|c| near(*p, *c))));
    }

    #[test]
    fn line_quad_straddles_its_segment() {
        let quad = line_quad((0.0, 0.0), (10.0, 0.0), 2.0).expect("a real segment");
        let want = [(0.0, -1.0), (10.0, -1.0), (10.0, 1.0), (0.0, 1.0)];
        let rotated = (0..4).any(|shift| (0..4).all(|i| near(quad[(i + shift) % 4], want[i])));
        assert!(rotated);
        assert!(line_quad((3.0, 4.0), (3.0, 4.0), 2.0).is_none());
        assert!(line_quad((0.0, 0.0), (f32::NAN, 1.0), 2.0).is_none());
    }

    #[test]
    fn poly_paths_need_a_finite_polygon() {
        let two = [(0.0, 0.0), (10.0, 0.0)];
        assert!(poly_path(&two).is_none());
        assert!(poly_stroke(&two, 1.0).is_none());
        let bad = [(0.0, 0.0), (10.0, 0.0), (f32::INFINITY, 10.0)];
        assert!(poly_path(&bad).is_none());
        assert!(poly_stroke(&bad, 1.0).is_none());
        let triangle = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        assert!(poly_path(&triangle).is_some());
        assert!(poly_stroke(&triangle, 1.0).is_some());
    }
}
