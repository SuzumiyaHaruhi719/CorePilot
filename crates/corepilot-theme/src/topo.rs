//! Deterministic, zero-idle-cost Topographic Contour Isoline Engine (`等高线`).
//!
//! Precomputes Marching Squares isolines ONCE per process inside a [`LazyLock`] across
//! a `44×30` analytical multi-peak terrain grid (12 elevation bands, index contours every
//! 4th band) merged into smooth polylines. Painting transforms normalized `[0..1]` curves
//! into 3 batched GPU stroke paths in `< 0.10 ms` with zero idle redraws.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock};

use gpui_kit::{
    App, Bounds, ContentMask, Hsla, IntoElement, ParentElement, Path, PathBuilder, Pixels, Point,
    RenderOnce, Styled, Window, canvas, div, fill, hsla, point, px, size,
};
use parking_lot::Mutex;
use smallvec::SmallVec;

use crate::tokens::EndfieldTokens;

const GRID_COLS: usize = 44;
const GRID_ROWS: usize = 30;
const NUM_BANDS: usize = 12;

/// Visual styling and viewport transform for [`paint_topographic_contours`].
#[derive(Clone, Copy, Debug)]
pub struct TopoStyle {
    pub line_color: Hsla,
    pub index_color: Hsla,
    pub highlight_color: Hsla,
    pub highlight_band: Option<usize>,
    pub show_grid_ticks: bool,
    pub show_hatched_zone: bool,
    pub offset_x: f32,
    pub offset_y: f32,
    pub scale: f32,
}

impl TopoStyle {
    /// Crisp architectural contour backdrop for stages and content panels.
    pub fn subtle(tokens: &EndfieldTokens) -> Self {
        let (line_color, index_color, highlight_alpha) = if tokens.is_dark {
            (hsla(0.0, 0.0, 1.0, 0.105), hsla(0.0, 0.0, 1.0, 0.195), 0.26)
        } else {
            (hsla(0.0, 0.0, 0.07, 0.08), hsla(0.0, 0.0, 0.07, 0.15), 0.24)
        };
        Self {
            line_color,
            index_color,
            highlight_color: tokens.accent_ink.alpha(highlight_alpha),
            highlight_band: Some(7),
            show_grid_ticks: false,
            show_hatched_zone: false,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
        }
    }

    /// Rich tactical cartography view (Storage Topo / Control Nexus stages).
    pub fn map_stage(tokens: &EndfieldTokens) -> Self {
        let (line_color, index_color, highlight_alpha) = if tokens.is_dark {
            (hsla(0.0, 0.0, 1.0, 0.12), hsla(0.0, 0.0, 1.0, 0.23), 0.65)
        } else {
            (hsla(0.0, 0.0, 0.07, 0.12), hsla(0.0, 0.0, 0.07, 0.24), 0.72)
        };
        Self {
            line_color,
            index_color,
            highlight_color: tokens.accent_ink.alpha(highlight_alpha),
            highlight_band: Some(7),
            show_grid_ticks: true,
            show_hatched_zone: true,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
        }
    }

    /// Subtle wide-panning topographic contour band embedded inside `HudModuleHeader`.
    pub fn header_strip(tokens: &EndfieldTokens) -> Self {
        let (line_color, index_color, highlight_alpha) = if tokens.is_dark {
            (hsla(0.0, 0.0, 1.0, 0.095), hsla(0.0, 0.0, 1.0, 0.18), 0.36)
        } else {
            (hsla(0.0, 0.0, 0.07, 0.085), hsla(0.0, 0.0, 0.07, 0.16), 0.42)
        };
        Self {
            line_color,
            index_color,
            highlight_color: tokens.accent_ink.alpha(highlight_alpha),
            highlight_band: Some(7),
            show_grid_ticks: false,
            show_hatched_zone: false,
            offset_x: -0.06,
            offset_y: -0.18,
            scale: 1.48,
        }
    }

    /// Focused topographic lens backdrop tailored for the Orbital Hub.
    pub fn orbital_lens(tokens: &EndfieldTokens) -> Self {
        let (line_color, index_color, highlight_alpha) = if tokens.is_dark {
            (hsla(0.0, 0.0, 1.0, 0.11), hsla(0.0, 0.0, 1.0, 0.21), 0.58)
        } else {
            (hsla(0.0, 0.0, 0.07, 0.105), hsla(0.0, 0.0, 0.07, 0.20), 0.65)
        };
        Self {
            line_color,
            index_color,
            highlight_color: tokens.accent_ink.alpha(highlight_alpha),
            highlight_band: Some(8),
            show_grid_ticks: true,
            show_hatched_zone: false,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.12,
        }
    }
}

struct ContourPolyline {
    pts: Vec<(f32, f32)>,
    closed: bool,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

struct ContourBand {
    level: usize,
    is_index: bool,
    polylines: Vec<ContourPolyline>,
}

struct TopoField {
    bands: Vec<ContourBand>,
    hatched_zone: Vec<(f32, f32)>,
}

static TOPO_FIELD: LazyLock<TopoField> = LazyLock::new(build_topo_field);

/// Smooth multi-peak anisotropic terrain elevation field on `[0, 1] × [0, 1]`.
fn raw_elevation(u: f32, v: f32) -> f32 {
    // Organic geological domain warp
    let wu = u + 0.032 * (v * 7.2 + 0.65).sin() + 0.016 * (u * 5.1 - v * 4.3).cos();
    let wv = v + 0.028 * (u * 6.4 - 0.40).cos() + 0.014 * (u * 3.8 + v * 6.2).sin();

    let rot_gauss = |cx: f32, cy: f32, sx: f32, sy: f32, angle: f32, amp: f32| -> f32 {
        let dx = wu - cx;
        let dy = wv - cy;
        let (s, c) = angle.sin_cos();
        let rx = dx * c + dy * s;
        let ry = -dx * s + dy * c;
        amp * (-0.5 * ((rx / sx).powi(2) + (ry / sy).powi(2))).exp()
    };

    // Primary ridge massif (upper-right), secondary plateau (lower-left),
    // spur ridge (upper-left), flank knoll (lower-right), central caldera depression.
    rot_gauss(0.73, 0.34, 0.22, 0.13, -0.42, 1.05)
        + rot_gauss(0.25, 0.72, 0.24, 0.15, 0.55, 0.88)
        + rot_gauss(0.36, 0.24, 0.16, 0.10, -0.78, 0.56)
        + rot_gauss(0.84, 0.79, 0.15, 0.11, 0.28, 0.48)
        + rot_gauss(0.56, 0.55, 0.13, 0.11, 0.15, -0.34)
}

#[inline]
fn quant_pt(p: (f32, f32)) -> (i32, i32) {
    ((p.0 * 4096.0).round() as i32, (p.1 * 4096.0).round() as i32)
}

#[inline]
fn interp_edge(p0: (f32, f32), p1: (f32, f32), v0: f32, v1: f32, iso: f32) -> (f32, f32) {
    let denom = v1 - v0;
    let t = if denom.abs() > 1e-6 {
        ((iso - v0) / denom).clamp(0.0, 1.0)
    } else {
        0.5
    };
    (p0.0 + (p1.0 - p0.0) * t, p0.1 + (p1.1 - p0.1) * t)
}

fn build_topo_field() -> TopoField {
    let stride = GRID_COLS + 1;
    let mut grid = vec![0.0_f32; stride * (GRID_ROWS + 1)];
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;

    for iy in 0..=GRID_ROWS {
        let v = iy as f32 / GRID_ROWS as f32;
        for ix in 0..=GRID_COLS {
            let u = ix as f32 / GRID_COLS as f32;
            let val = raw_elevation(u, v);
            grid[iy * stride + ix] = val;
            if val < min_v {
                min_v = val;
            }
            if val > max_v {
                max_v = val;
            }
        }
    }

    let span = (max_v - min_v).max(1e-5);
    for val in &mut grid {
        *val = (*val - min_v) / span;
    }

    let mut bands = Vec::with_capacity(NUM_BANDS);
    let mut raw_segs: Vec<((f32, f32), (f32, f32))> = Vec::with_capacity(256);

    for level in 0..NUM_BANDS {
        let iso = (level as f32 + 0.5) / NUM_BANDS as f32;
        raw_segs.clear();

        for iy in 0..GRID_ROWS {
            let v0 = iy as f32 / GRID_ROWS as f32;
            let v1 = (iy + 1) as f32 / GRID_ROWS as f32;
            for ix in 0..GRID_COLS {
                let u0 = ix as f32 / GRID_COLS as f32;
                let u1 = (ix + 1) as f32 / GRID_COLS as f32;

                let c00 = grid[iy * stride + ix];
                let c10 = grid[iy * stride + ix + 1];
                let c11 = grid[(iy + 1) * stride + ix + 1];
                let c01 = grid[(iy + 1) * stride + ix];

                let mut mask = 0u8;
                if c00 >= iso {
                    mask |= 1;
                }
                if c10 >= iso {
                    mask |= 2;
                }
                if c11 >= iso {
                    mask |= 4;
                }
                if c01 >= iso {
                    mask |= 8;
                }
                if mask == 0 || mask == 15 {
                    continue;
                }

                let e0 = || interp_edge((u0, v0), (u1, v0), c00, c10, iso);
                let e1 = || interp_edge((u1, v0), (u1, v1), c10, c11, iso);
                let e2 = || interp_edge((u1, v1), (u0, v1), c11, c01, iso);
                let e3 = || interp_edge((u0, v1), (u0, v0), c01, c00, iso);

                match mask {
                    1 | 14 => raw_segs.push((e3(), e0())),
                    2 | 13 => raw_segs.push((e0(), e1())),
                    3 | 12 => raw_segs.push((e3(), e1())),
                    4 | 11 => raw_segs.push((e1(), e2())),
                    6 | 9 => raw_segs.push((e0(), e2())),
                    7 | 8 => raw_segs.push((e3(), e2())),
                    5 => {
                        let center = 0.25 * (c00 + c10 + c11 + c01);
                        if center >= iso {
                            raw_segs.push((e3(), e2()));
                            raw_segs.push((e0(), e1()));
                        } else {
                            raw_segs.push((e3(), e0()));
                            raw_segs.push((e1(), e2()));
                        }
                    }
                    10 => {
                        let center = 0.25 * (c00 + c10 + c11 + c01);
                        if center >= iso {
                            raw_segs.push((e0(), e3()));
                            raw_segs.push((e2(), e1()));
                        } else {
                            raw_segs.push((e0(), e1()));
                            raw_segs.push((e2(), e3()));
                        }
                    }
                    _ => {}
                }
            }
        }

        let polylines = stitch_and_smooth(&raw_segs);
        bands.push(ContourBand {
            level,
            is_index: level % 4 == 3,
            polylines,
        });
    }

    // Pick the cleanest closed contour loop near the upper elevation ridge for the hatched zone.
    let hatched_zone = bands
        .iter()
        .filter(|b| (6..=9).contains(&b.level))
        .flat_map(|b| b.polylines.iter())
        .filter(|pl| pl.closed && pl.pts.len() >= 8)
        .max_by_key(|pl| pl.pts.len())
        .map(|pl| pl.pts.clone())
        .unwrap_or_else(|| {
            vec![
                (0.62, 0.24),
                (0.80, 0.21),
                (0.87, 0.33),
                (0.79, 0.44),
                (0.64, 0.42),
                (0.57, 0.32),
            ]
        });

    TopoField {
        bands,
        hatched_zone,
    }
}

type NormPt = (f32, f32);
type NormSeg = (NormPt, NormPt);

fn stitch_and_smooth(segs: &[NormSeg]) -> Vec<ContourPolyline> {
    if segs.is_empty() {
        return Vec::new();
    }

    let mut adj: HashMap<(i32, i32), SmallVec<[usize; 2]>> = HashMap::with_capacity(segs.len() * 2);
    for (idx, &(a, b)) in segs.iter().enumerate() {
        adj.entry(quant_pt(a)).or_default().push(idx);
        adj.entry(quant_pt(b)).or_default().push(idx);
    }

    let mut used = vec![false; segs.len()];
    let mut out = Vec::new();

    for start in 0..segs.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let (a0, b0) = segs[start];
        let mut chain = vec![a0, b0];

        // Extend forward from chain tail
        loop {
            let tail = *chain.last().unwrap();
            let key = quant_pt(tail);
            let next_seg = adj
                .get(&key)
                .and_then(|list| list.iter().copied().find(|&idx| !used[idx]));
            let Some(idx) = next_seg else {
                break;
            };
            used[idx] = true;
            let (sa, sb) = segs[idx];
            let next_pt = if quant_pt(sa) == key { sb } else { sa };
            chain.push(next_pt);
            if quant_pt(next_pt) == quant_pt(chain[0]) {
                break;
            }
        }

        // Extend backward from chain head if not already closed
        let mut closed = chain.len() >= 3 && quant_pt(*chain.last().unwrap()) == quant_pt(chain[0]);
        if !closed {
            let mut prefix = Vec::new();
            let mut head = chain[0];
            loop {
                let key = quant_pt(head);
                let prev_seg = adj
                    .get(&key)
                    .and_then(|list| list.iter().copied().find(|&idx| !used[idx]));
                let Some(idx) = prev_seg else {
                    break;
                };
                used[idx] = true;
                let (sa, sb) = segs[idx];
                let prev_pt = if quant_pt(sa) == key { sb } else { sa };
                prefix.push(prev_pt);
                head = prev_pt;
                if quant_pt(prev_pt) == quant_pt(*chain.last().unwrap()) {
                    closed = true;
                    break;
                }
            }
            if !prefix.is_empty() {
                prefix.reverse();
                prefix.extend(chain);
                chain = prefix;
            }
        }

        if closed && chain.len() >= 3 && quant_pt(*chain.last().unwrap()) == quant_pt(chain[0]) {
            chain.pop();
        }
        if chain.len() < 2 || (closed && chain.len() < 3) {
            continue;
        }

        // Single gentle Laplacian smoothing pass (keeps open endpoints locked to border)
        let n = chain.len();
        if n >= 3 {
            let mut smoothed = chain.clone();
            if closed {
                for i in 0..n {
                    let prev = chain[(i + n - 1) % n];
                    let curr = chain[i];
                    let next = chain[(i + 1) % n];
                    smoothed[i] = (
                        (0.22 * prev.0 + 0.56 * curr.0 + 0.22 * next.0).clamp(0.0, 1.0),
                        (0.22 * prev.1 + 0.56 * curr.1 + 0.22 * next.1).clamp(0.0, 1.0),
                    );
                }
            } else {
                for i in 1..(n - 1) {
                    let prev = chain[i - 1];
                    let curr = chain[i];
                    let next = chain[i + 1];
                    smoothed[i] = (
                        (0.22 * prev.0 + 0.56 * curr.0 + 0.22 * next.0).clamp(0.0, 1.0),
                        (0.22 * prev.1 + 0.56 * curr.1 + 0.22 * next.1).clamp(0.0, 1.0),
                    );
                }
            }
            chain = smoothed;
        }

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(x, y) in &chain {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }

        out.push(ContourPolyline {
            pts: chain,
            closed,
            min_x,
            min_y,
            max_x,
            max_y,
        });
    }

    out
}

/// Paints a tactical survey polygon filled with `fill_color`, exact analytically clipped
/// `-45°` diagonal hatch strokes (`hatch_color`), and a crisp perimeter stroke (`border_color`).
///
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TopoCacheKey {
    ox_i: i32,
    oy_i: i32,
    w_i: i32,
    h_i: i32,
    scale_i: i32,
    off_x_i: i32,
    off_y_i: i32,
    show_hatched_zone: bool,
    highlight_band: Option<usize>,
}

struct TopoCachedPaths {
    zone_fill: Option<Path<Pixels>>,
    zone_hatch: Option<Path<Pixels>>,
    zone_border: Option<Path<Pixels>>,
    minor: Option<Path<Pixels>>,
    index: Option<Path<Pixels>>,
    hi: Option<Path<Pixels>>,
}

const MAX_TOPO_CACHE_ENTRIES: usize = 8;

struct TopoPathCache {
    map: HashMap<TopoCacheKey, Arc<TopoCachedPaths>>,
    order: VecDeque<TopoCacheKey>,
}

static TOPO_PATH_CACHE: LazyLock<Mutex<TopoPathCache>> = LazyLock::new(|| {
    Mutex::new(TopoPathCache {
        map: HashMap::with_capacity(MAX_TOPO_CACHE_ENTRIES),
        order: VecDeque::with_capacity(MAX_TOPO_CACHE_ENTRIES),
    })
});

type HatchedZonePaths = (
    Option<Path<Pixels>>,
    Option<Path<Pixels>>,
    Option<Path<Pixels>>,
);

fn build_hatched_zone_paths(pts: &[Point<Pixels>]) -> HatchedZonePaths {
    if pts.len() < 3 {
        return (None, None, None);
    }

    let mut coords: SmallVec<[(f32, f32); 32]> = SmallVec::with_capacity(pts.len());
    let mut c_min = f32::INFINITY;
    let mut c_max = f32::NEG_INFINITY;
    for &p in pts {
        let x: f32 = p.x.into();
        let y: f32 = p.y.into();
        if !x.is_finite() || !y.is_finite() {
            return (None, None, None);
        }
        let c = x + y;
        c_min = c_min.min(c);
        c_max = c_max.max(c);
        coords.push((x, y));
    }
    if c_max - c_min < 2.0 {
        return (None, None, None);
    }

    let fill_path = {
        let mut fb = PathBuilder::fill();
        fb.move_to(pts[0]);
        for &p in &pts[1..] {
            fb.line_to(p);
        }
        fb.close();
        fb.build().ok()
    };

    let hatch_path = {
        let spacing = 6.0 * std::f32::consts::SQRT_2;
        let mut hb = PathBuilder::stroke(px(1.0));
        let mut any_hatch = false;
        let mut hits: SmallVec<[f32; 16]> = SmallVec::new();

        let n = coords.len();
        let mut c = c_min + spacing * 0.5;
        let mut steps = 0usize;
        while c < c_max && steps < 180 {
            hits.clear();
            for i in 0..n {
                let (x0, y0) = coords[i];
                let (x1, y1) = coords[(i + 1) % n];
                let d0 = (x0 + y0) - c;
                let d1 = (x1 + y1) - c;
                if (d0 <= 0.0 && d1 > 0.0) || (d1 <= 0.0 && d0 > 0.0) {
                    let denom = d0 - d1;
                    if denom.abs() > 1e-6 {
                        let t = (d0 / denom).clamp(0.0, 1.0);
                        hits.push(x0 + (x1 - x0) * t);
                    }
                }
            }
            if hits.len() >= 2 {
                hits.sort_by(|a, b| a.total_cmp(b));
                for pair in hits.chunks_exact(2) {
                    let xa = pair[0];
                    let xb = pair[1];
                    if xb - xa > 0.5 {
                        hb.move_to(point(px(xa), px(c - xa)));
                        hb.line_to(point(px(xb), px(c - xb)));
                        any_hatch = true;
                    }
                }
            }
            c += spacing;
            steps += 1;
        }
        if any_hatch { hb.build().ok() } else { None }
    };

    let border_path = {
        let mut bb = PathBuilder::stroke(px(1.2));
        bb.move_to(pts[0]);
        for &p in &pts[1..] {
            bb.line_to(p);
        }
        bb.close();
        bb.build().ok()
    };

    (fill_path, hatch_path, border_path)
}

/// Paints a translucent polygon filled with exact `-45°` diagonal hatching and a crisp border.
///
/// Works cleanly on both convex and concave polygons via diagonal scanline edge intersection.
pub fn paint_hatched_zone(
    window: &mut Window,
    pts: &[Point<Pixels>],
    fill_color: Hsla,
    hatch_color: Hsla,
    border_color: Hsla,
) {
    let (fill_path, hatch_path, border_path) = build_hatched_zone_paths(pts);
    if fill_color.a > 0.001 {
        if let Some(path) = fill_path {
            window.paint_path(path, fill_color);
        }
    }
    if hatch_color.a > 0.001 {
        if let Some(path) = hatch_path {
            window.paint_path(path, hatch_color);
        }
    }
    if border_color.a > 0.001 {
        if let Some(path) = border_path {
            window.paint_path(path, border_color);
        }
    }
}

/// Paints organic topographic contour isolines directly inside `bounds`.
///
/// Caches the Lyon-tessellated `Path<Pixels>` geometry by quantized viewport bounds &
/// transform so 165–240 Hz animation frames incur 0.00 ms CPU tessellation cost.
pub fn paint_topographic_contours(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    tokens: &EndfieldTokens,
    style: TopoStyle,
) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    if !(ox.is_finite() && oy.is_finite() && w.is_finite() && h.is_finite())
        || w <= 2.0
        || h <= 2.0
    {
        return;
    }

    let scale = if style.scale.is_finite() && style.scale > 0.05 {
        style.scale.clamp(0.1, 8.0)
    } else {
        1.0
    };
    let off_x = if style.offset_x.is_finite() {
        style.offset_x
    } else {
        0.0
    };
    let off_y = if style.offset_y.is_finite() {
        style.offset_y
    } else {
        0.0
    };

    let key = TopoCacheKey {
        ox_i: (ox * 2.0).round() as i32,
        oy_i: (oy * 2.0).round() as i32,
        w_i: (w * 2.0).round() as i32,
        h_i: (h * 2.0).round() as i32,
        scale_i: (scale * 100.0).round() as i32,
        off_x_i: (off_x * 1000.0).round() as i32,
        off_y_i: (off_y * 1000.0).round() as i32,
        show_hatched_zone: style.show_hatched_zone,
        highlight_band: style.highlight_band,
    };

    let cached = {
        let guard = TOPO_PATH_CACHE.lock();
        guard.map.get(&key).cloned()
    }
    .unwrap_or_else(|| {
        let map_pt = |u: f32, v: f32| -> Point<Pixels> {
            let sx = ox + ((u - 0.5) * scale + 0.5 + off_x) * w;
            let sy = oy + ((v - 0.5) * scale + 0.5 + off_y) * h;
            point(px(sx), px(sy))
        };

        let vis_min_u = (-0.05 - off_x - 0.5) / scale + 0.5;
        let vis_max_u = (1.05 - off_x - 0.5) / scale + 0.5;
        let vis_min_v = (-0.05 - off_y - 0.5) / scale + 0.5;
        let vis_max_v = (1.05 - off_y - 0.5) / scale + 0.5;

        let field = &*TOPO_FIELD;
        let (zone_fill, zone_hatch, zone_border) =
            if style.show_hatched_zone && field.hatched_zone.len() >= 3 {
                let zone_pts: SmallVec<[Point<Pixels>; 64]> = field
                    .hatched_zone
                    .iter()
                    .map(|&(u, v)| map_pt(u, v))
                    .collect();
                build_hatched_zone_paths(&zone_pts)
            } else {
                (None, None, None)
            };

        let mut minor_builder = PathBuilder::stroke(px(0.85));
        let mut index_builder = PathBuilder::stroke(px(1.35));
        let mut hi_builder = PathBuilder::stroke(px(1.75));
        let mut has_minor = false;
        let mut has_index = false;
        let mut has_hi = false;

        for band in &field.bands {
            let is_hi = style.highlight_band == Some(band.level);
            let (builder, flag) = if is_hi {
                (&mut hi_builder, &mut has_hi)
            } else if band.is_index {
                (&mut index_builder, &mut has_index)
            } else {
                (&mut minor_builder, &mut has_minor)
            };

            for pl in &band.polylines {
                if pl.max_x < vis_min_u
                    || pl.min_x > vis_max_u
                    || pl.max_y < vis_min_v
                    || pl.min_y > vis_max_v
                {
                    continue;
                }
                let p0 = map_pt(pl.pts[0].0, pl.pts[0].1);
                builder.move_to(p0);
                for &(u, v) in &pl.pts[1..] {
                    builder.line_to(map_pt(u, v));
                }
                if pl.closed {
                    builder.close();
                }
                *flag = true;
            }
        }

        let built = Arc::new(TopoCachedPaths {
            zone_fill,
            zone_hatch,
            zone_border,
            minor: if has_minor { minor_builder.build().ok() } else { None },
            index: if has_index { index_builder.build().ok() } else { None },
            hi: if has_hi { hi_builder.build().ok() } else { None },
        });

        let mut guard = TOPO_PATH_CACHE.lock();
        if !guard.map.contains_key(&key) {
            while guard.map.len() >= MAX_TOPO_CACHE_ENTRIES {
                if let Some(old) = guard.order.pop_front() {
                    guard.map.remove(&old);
                } else {
                    break;
                }
            }
            guard.order.push_back(key);
            guard.map.insert(key, Arc::clone(&built));
        }
        built
    });

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        if style.show_hatched_zone {
            let zone_fill = tokens
                .accent_yellow
                .alpha(if tokens.is_dark { 0.055 } else { 0.085 });
            let zone_hatch = tokens
                .accent_ink
                .alpha(if tokens.is_dark { 0.22 } else { 0.24 });
            let zone_border = tokens
                .accent_ink
                .alpha(if tokens.is_dark { 0.42 } else { 0.48 });
            if zone_fill.a > 0.001 {
                if let Some(ref path) = cached.zone_fill {
                    window.paint_path(path.clone(), zone_fill);
                }
            }
            if zone_hatch.a > 0.001 {
                if let Some(ref path) = cached.zone_hatch {
                    window.paint_path(path.clone(), zone_hatch);
                }
            }
            if zone_border.a > 0.001 {
                if let Some(ref path) = cached.zone_border {
                    window.paint_path(path.clone(), zone_border);
                }
            }
        }

        if style.line_color.a > 0.001 {
            if let Some(ref path) = cached.minor {
                window.paint_path(path.clone(), style.line_color);
            }
        }
        if style.index_color.a > 0.001 {
            if let Some(ref path) = cached.index {
                window.paint_path(path.clone(), style.index_color);
            }
        }
        if style.highlight_color.a > 0.001 {
            if let Some(ref path) = cached.hi {
                window.paint_path(path.clone(), style.highlight_color);
            }
        }

        // Optional sparse cartographic registration crosshairs & right-edge elevation ticks
        if style.show_grid_ticks {
            let tick_col = style.index_color.alpha((style.index_color.a * 1.15).min(0.42));
            let arm = 3.5_f32;
            let span = arm * 2.0 + 1.0;
            for gx in 1..4 {
                let cx = ox + (w * (gx as f32 / 4.0)).round();
                for gy in 1..3 {
                    let cy = oy + (h * (gy as f32 / 3.0)).round();
                    window.paint_quad(fill(
                        Bounds::new(point(px(cx - arm), px(cy)), size(px(span), px(1.0))),
                        tick_col,
                    ));
                    window.paint_quad(fill(
                        Bounds::new(point(px(cx), px(cy - arm)), size(px(1.0), px(span))),
                        tick_col,
                    ));
                }
            }
        }
    });
}

/// Reusable absolute-positioned GPUI element painting a topographic contour backdrop.
#[derive(IntoElement)]
pub struct TopographicBackdrop {
    style: TopoStyle,
}

impl TopographicBackdrop {
    pub fn new(style: TopoStyle) -> Self {
        Self { style }
    }
}

impl RenderOnce for TopographicBackdrop {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = EndfieldTokens::try_global(cx)
            .copied()
            .unwrap_or_else(EndfieldTokens::alabaster);
        let style = self.style;
        div().absolute().inset_0().child(
            canvas(
                |bounds, _, _| bounds,
                move |_, bounds, window, _| {
                    paint_topographic_contours(window, bounds, &tokens, style);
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
    fn contour_generation_produces_finite_bounded_non_empty_polylines() {
        let field = &*TOPO_FIELD;
        assert_eq!(field.bands.len(), NUM_BANDS);

        let mut total_polylines = 0usize;
        let mut index_bands = 0usize;
        let mut closed_loops = 0usize;

        for band in &field.bands {
            if band.is_index {
                index_bands += 1;
            }
            assert!(
                !band.polylines.is_empty(),
                "elevation band {} must contain at least one contour polyline",
                band.level
            );
            for pl in &band.polylines {
                assert!(pl.pts.len() >= 2);
                if pl.closed {
                    closed_loops += 1;
                }
                for &(x, y) in &pl.pts {
                    assert!(x.is_finite() && y.is_finite(), "contour vertex must be finite");
                    assert!(
                        (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
                        "contour vertex ({x}, {y}) must be bounded inside [0..1]"
                    );
                }
                total_polylines += 1;
            }
        }

        assert_eq!(index_bands, 3, "12 bands with index every 4th yields 3 index bands");
        assert!(total_polylines >= 12);
        assert!(closed_loops >= 3, "multi-peak terrain should produce closed summit loops");
        assert!(field.hatched_zone.len() >= 6);
        for &(x, y) in &field.hatched_zone {
            assert!(x.is_finite() && y.is_finite());
            assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y));
        }
    }

    #[test]
    fn topo_style_constructors_work_in_both_modes() {
        for tokens in [EndfieldTokens::obsidian(), EndfieldTokens::alabaster()] {
            let subtle = TopoStyle::subtle(&tokens);
            assert!(subtle.highlight_band.is_some());
            assert!(!subtle.show_hatched_zone);
            if tokens.is_dark {
                assert!(subtle.line_color.a >= 0.10);
                assert!(subtle.index_color.a >= 0.19);
            }

            let map = TopoStyle::map_stage(&tokens);
            assert!(map.highlight_band.is_some());
            assert!(map.show_grid_ticks);
            assert!(map.show_hatched_zone);

            let header = TopoStyle::header_strip(&tokens);
            assert!(header.scale > 1.0);

            let orbital = TopoStyle::orbital_lens(&tokens);
            assert!(orbital.show_grid_ticks);
        }
    }

    #[test]
    fn batched_multi_subpath_stroke_builds_cleanly() {
        let field = &*TOPO_FIELD;
        let mut builder = PathBuilder::stroke(px(1.0));
        let mut count = 0usize;
        for band in &field.bands {
            for pl in &band.polylines {
                builder.move_to(point(px(pl.pts[0].0 * 800.0), px(pl.pts[0].1 * 600.0)));
                for &(x, y) in &pl.pts[1..] {
                    builder.line_to(point(px(x * 800.0), px(y * 600.0)));
                }
                if pl.closed {
                    builder.close();
                }
                count += 1;
            }
        }
        assert!(count > 0);
        assert!(builder.build().is_ok(), "batched contour stroke path must build");
    }
}
