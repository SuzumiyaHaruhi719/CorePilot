//! What the hub shows on its banner card (core load, clock), set in the card's own perspective.
//!
//! The card is a plate seen at an angle (51-hub-watch.md W9): its edges are neither level nor
//! parallel. Upright rows and level text on it read as pasted on. So nothing here is an element:
//! the content is laid out on the card as if it lay flat, then every bar and every glyph goes
//! through the same projection as the card. Bars are filled polygons. Text is set glyph by glyph
//! from outlines (`card_glyphs.rs`), because GPUI can transform an SVG sprite but not a text run.

use gpui_kit::{
    AnyElement, App, Bounds, Hsla, IntoElement as _, PathBuilder, Pixels, Point, SharedString,
    Styled as _, TransformationMatrix, Window, canvas, point, px, size,
};

use corepilot_theme::ef::{Ef, EfHue, EfText};

use super::card_glyphs::{ASCENT, DESCENT, GLYPHS, HAIR, SPACE};

/// The banner card at rest, design px: top-left, top-right, bottom-right, bottom-left.
const QUAD: [[f32; 2]; 4] = [[1339.0, 54.0], [1744.0, 35.0], [1779.0, 149.0], [1359.0, 169.0]];
/// The card laid flat: width and height in its own plane (the mean length of opposite edges),
/// in px at design scale.
const FLAT: [f32; 2] = [413.0, 118.0];
/// Room kept at the card's left and right edge, and below the content, flat px. Twice `PAD_X`
/// off the width leaves the 385 the hub's `core_block` plans the row with.
const PAD_X: f32 = 14.0;
const PAD_BOTTOM: f32 = 17.0;
/// Bar opacity of a core cell and the height of its bright top line (logical px), as `EfCells`
/// draws them.
const BAR_ALPHA: f32 = 0.5;
const BAR_LINE: f32 = 2.0;
/// `EfMicroTag`: 7 px tall, 4 px of plate either side of the text, a 44 px hatch tail (logical px).
const TAG_H: f32 = 7.0;
const TAG_PAD: f32 = 4.0;
const TAG_TAIL: f32 = 44.0;

/// The dock's content and the hub's layout decisions, lengths in logical px on the stage.
pub(super) struct CardDock {
    /// Load of each core, 0..=1, already eased.
    pub cores: Vec<f32>,
    /// Columns, cell width and block width of the core grid, or `None` for no grid.
    pub grid: Option<(usize, f32, f32)>,
    /// Height of a cell and gap between cells.
    pub cell: (f32, f32),
    /// The tag over the clock, when the row has room for it.
    pub tag: Option<&'static str>,
    pub time: SharedString,
    pub date: SharedString,
    /// Gap between the lines of the clock column, and between it and the grid.
    pub gaps: (f32, f32),
    /// Scale of the clock's text sizes, the stage scale, and the opacity of the whole dock.
    pub text_scale: f32,
    pub stage_scale: f32,
    pub alpha: f32,
    /// How far the card has moved from rest (camera sway), logical px.
    pub shift: [f32; 2],
}

/// The projection of the flat card onto the design plane.
#[derive(Clone, Copy, Debug)]
struct Plane {
    /// `x = (a u + b v + c) / w`, `y = (d u + e v + f) / w`, `w = g u + h v + 1`, for `u`, `v`
    /// in 0..=1 across and down the card.
    k: [f32; 8],
}

impl Plane {
    /// The projection taking the unit square's corners to `quad` (clockwise from top-left).
    fn through(quad: [[f32; 2]; 4]) -> Self {
        let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = quad;
        let (dx1, dx2, sx) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
        let (dy1, dy2, sy) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
        let den = dx1 * dy2 - dx2 * dy1;
        let (g, h) = if den.abs() > f32::EPSILON {
            ((sx * dy2 - dx2 * sy) / den, (dx1 * sy - sx * dy1) / den)
        } else {
            (0.0, 0.0)
        };
        Self {
            k: [
                x1 - x0 + g * x1,
                x3 - x0 + h * x3,
                x0,
                y1 - y0 + g * y1,
                y3 - y0 + h * y3,
                y0,
                g,
                h,
            ],
        }
    }

    /// Design px of flat point `p`.
    fn map(&self, p: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d, e, f, g, h] = self.k;
        let (u, v) = (p[0] / FLAT[0], p[1] / FLAT[1]);
        let w = g * u + h * v + 1.0;
        [(a * u + b * v + c) / w, (d * u + e * v + f) / w]
    }

    /// How one flat px at `p` lies on the design plane: `[[dx/dpx, dx/dpy], [dy/dpx, dy/dpy]]`.
    /// A glyph centred at `p` is drawn through this (the card is nearly flat across one glyph).
    fn slope(&self, p: [f32; 2]) -> [[f32; 2]; 2] {
        let [a, b, _, d, e, _, g, h] = self.k;
        let (u, v) = (p[0] / FLAT[0], p[1] / FLAT[1]);
        let w = g * u + h * v + 1.0;
        let [x, y] = self.map(p);
        [
            [(a - g * x) / w / FLAT[0], (b - h * x) / w / FLAT[1]],
            [(d - g * y) / w / FLAT[0], (e - h * y) / w / FLAT[1]],
        ]
    }
}

fn glyph(ch: char) -> Option<(f32, &'static str)> {
    GLYPHS.iter().find(|g| g.0 == ch).map(|g| (g.1, g.2))
}

/// `text` as `EfText` sets it in a spaced style: upper case, a hair space between glyphs.
fn advances(text: &str, spaced: bool) -> Vec<(Option<&'static str>, f32)> {
    let mut out = Vec::with_capacity(text.len() * 2);
    let mut after_glyph = false;
    for ch in text.chars() {
        let ch = if spaced { ch.to_ascii_uppercase() } else { ch };
        match glyph(ch) {
            Some((advance, svg)) => {
                if spaced && after_glyph {
                    out.push((None, HAIR));
                }
                out.push((Some(svg), advance));
                after_glyph = true;
            }
            // A space, or a character the card has no outline for: its room, nothing drawn.
            None => {
                out.push((None, SPACE));
                after_glyph = false;
            }
        }
    }
    out
}

/// Width of a run in em.
fn width(run: &[(Option<&'static str>, f32)]) -> f32 {
    run.iter().map(|g| g.1).sum()
}

/// Baseline of text `size` tall-per-em centred in a line box from `top` that is `height` tall.
fn baseline(top: f32, height: f32, size: f32) -> f32 {
    top + (height - (ASCENT + DESCENT) * size) * 0.5 + ASCENT * size
}

/// Everything the painter needs, moved into the canvas.
struct Painter<F> {
    dock: CardDock,
    to_px: F,
    plane: Plane,
}

impl<F: Fn([f32; 2]) -> [f32; 2]> Painter<F> {
    /// Window px of flat point `p`.
    fn at(&self, origin: Point<Pixels>, p: [f32; 2]) -> Point<Pixels> {
        let q = (self.to_px)(self.plane.map(p));
        origin + point(px(q[0] + self.dock.shift[0]), px(q[1] + self.dock.shift[1]))
    }

    /// Flat rectangles (x, y, width, height) as one filled path.
    fn fill(&self, window: &mut Window, origin: Point<Pixels>, rects: &[[f32; 4]], color: Hsla) {
        if rects.is_empty() || color.a <= 0.0 {
            return;
        }
        let mut path = PathBuilder::fill();
        for &[x, y, w, h] in rects {
            path.move_to(self.at(origin, [x, y]));
            path.line_to(self.at(origin, [x + w, y]));
            path.line_to(self.at(origin, [x + w, y + h]));
            path.line_to(self.at(origin, [x, y + h]));
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    /// One run of glyphs with its right end at flat `right`, on `baseline`, `size` flat px per em.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        window: &mut Window,
        cx: &App,
        origin: Point<Pixels>,
        run: &[(Option<&'static str>, f32)],
        right: f32,
        baseline: f32,
        size: f32,
        color: Hsla,
    ) {
        let s = self.dock.stage_scale;
        let dpr = window.scale_factor();
        let (top, height) = (baseline - ASCENT * size, (ASCENT + DESCENT) * size);
        let mut x = right - width(run) * size;
        for &(svg, advance) in run {
            let w = advance * size;
            if let Some(svg) = svg {
                let centre = [x + w * 0.5, top + height * 0.5];
                // Where the glyph's centre lands, device px, and the sprite GPUI rasterises for
                // it: whole device px, so the transform below knows exactly where it sits.
                let target = self.at(origin, centre);
                let (cx_d, cy_d) = (f32::from(target.x) * dpr, f32::from(target.y) * dpr);
                let (w_d, h_d) = (w * s * dpr, height * s * dpr);
                let (sw, sh) = (w_d.ceil().max(1.0), h_d.ceil().max(1.0));
                let (ox, oy) = ((cx_d - sw * 0.5).round(), (cy_d - sh * 0.5).round());
                let (qx, qy) = (ox + sw * 0.5, oy + sh * 0.5);
                // Sprite -> its exact size -> the card's slope at this glyph, about the centre.
                let j = self.plane.slope(centre);
                let (kx, ky) = (w_d / sw, h_d / sh);
                let m = [[j[0][0] * kx, j[0][1] * ky], [j[1][0] * kx, j[1][1] * ky]];
                let transform = TransformationMatrix {
                    rotation_scale: m,
                    translation: [
                        cx_d - (m[0][0] * qx + m[0][1] * qy),
                        cy_d - (m[1][0] * qx + m[1][1] * qy),
                    ],
                };
                let bounds = Bounds::new(
                    point(px(ox / dpr), px(oy / dpr)),
                    size_px(sw / dpr, sh / dpr),
                );
                let _ = window.paint_svg(
                    bounds,
                    SharedString::new_static(svg),
                    Some(svg.as_bytes()),
                    transform,
                    color,
                    cx,
                );
            }
            x += w;
        }
    }

    fn paint(&self, window: &mut Window, cx: &App, origin: Point<Pixels>) {
        let d = &self.dock;
        let (s, a) = (d.stage_scale, d.alpha.clamp(0.0, 1.0));
        if s <= 0.0 || a <= 0.0 {
            return;
        }
        let ef = Ef::dark();
        let flat = |logical: f32| logical / s;
        let ink = |c: Hsla| c.opacity(c.a * a);
        let (right, bottom) = (FLAT[0] - PAD_X, FLAT[1] - PAD_BOTTOM);
        let (line_gap, _) = d.gaps;

        // Clock column, from the bottom up: date, time, tag. Right-aligned.
        let date_size = flat(EfText::Counter.size() * d.text_scale);
        let time_size = flat(EfText::ChamberTitle.size() * d.text_scale);
        let date_top = bottom - date_size;
        let time_top = date_top - flat(line_gap) - time_size;
        self.text(
            window,
            cx,
            origin,
            &advances(&d.date, false),
            right,
            baseline(date_top, date_size, date_size),
            date_size,
            ink(ef.ink_secondary),
        );
        self.text(
            window,
            cx,
            origin,
            &advances(&d.time, false),
            right,
            baseline(time_top, time_size, time_size),
            time_size,
            ink(ef.ink),
        );
        if let Some(tag) = d.tag {
            let (h, size) = (flat(TAG_H), flat(EfText::Micro.size()));
            let top = time_top - flat(line_gap) - h;
            let run = advances(tag, true);
            let (tail, pad) = (flat(TAG_TAIL), flat(TAG_PAD));
            let text_w = width(&run) * size;
            let plate_x = right - tail - 2.0 * pad - text_w;
            self.fill(window, origin, &[[plate_x, top, text_w + 2.0 * pad, h]], ink(ef.band));
            self.fill(window, origin, &[[right - tail, top, tail, h]], ink(ef.plate_pressed));
            // Hatch of the tail: strokes one tag-height wide leaning like the plates' cut.
            let step = flat(5.0);
            let stroke = flat(2.0);
            let mut hatch = PathBuilder::fill();
            let mut x = right - tail;
            while x + h + stroke <= right {
                hatch.move_to(self.at(origin, [x, top + h]));
                hatch.line_to(self.at(origin, [x + stroke, top + h]));
                hatch.line_to(self.at(origin, [x + stroke + h, top]));
                hatch.line_to(self.at(origin, [x + h, top]));
                hatch.close();
                x += step;
            }
            if let Ok(path) = hatch.build() {
                window.paint_path(path, ink(ef.hatch_dark));
            }
            self.text(
                window,
                cx,
                origin,
                &run,
                right - tail - pad,
                baseline(top, h, size),
                size,
                ink(ef.on_dark),
            );
        }

        // Core grid: bottom-aligned at the card's left.
        let Some((columns, cell_w, _)) = d.grid.filter(|g| g.0 > 0 && !d.cores.is_empty()) else {
            return;
        };
        let (cell_w, cell_h, gap) = (flat(cell_w), flat(d.cell.0), flat(d.cell.1));
        let rows = d.cores.len().div_ceil(columns);
        let grid_top = bottom - rows as f32 * cell_h - rows.saturating_sub(1) as f32 * gap;
        let line = flat(BAR_LINE);
        let (mut tracks, mut bars, mut lines) = (Vec::new(), Vec::new(), Vec::new());
        for (i, load) in d.cores.iter().enumerate() {
            let x = PAD_X + (i % columns) as f32 * (cell_w + gap);
            let y = grid_top + (i / columns) as f32 * (cell_h + gap);
            tracks.push([x, y, cell_w, cell_h]);
            let filled = cell_h * load.clamp(0.0, 1.0);
            if filled > 0.0 {
                bars.push([x, y + cell_h - filled, cell_w, filled]);
                lines.push([x, y + cell_h - filled, cell_w, filled.min(line)]);
            }
        }
        let hue = ef.hue(EfHue::Cpu);
        self.fill(window, origin, &tracks, ink(ef.band));
        self.fill(window, origin, &bars, ink(hue.opacity(BAR_ALPHA)));
        self.fill(window, origin, &lines, ink(hue));
    }
}

fn size_px(w: f32, h: f32) -> gpui_kit::Size<Pixels> {
    size(px(w), px(h))
}

/// The dock as one canvas over the stage; `to_px` maps design px to stage-local logical px.
pub(super) fn card_canvas(
    dock: CardDock,
    to_px: impl Fn([f32; 2]) -> [f32; 2] + 'static,
) -> AnyElement {
    let painter = Painter {
        dock,
        to_px,
        plane: Plane::through(QUAD),
    };
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| painter.paint(window, cx, bounds.origin),
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01
    }

    // The flat card's corners land on the card's corners, so content at its edges meets the plate.
    #[test]
    fn the_flat_card_projects_onto_the_drawn_card() {
        let plane = Plane::through(QUAD);
        let [w, h] = FLAT;
        for (flat, drawn) in [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]].into_iter().zip(QUAD) {
            assert!(close(plane.map(flat), drawn), "{flat:?} -> {:?}", plane.map(flat));
        }
        // A row that is level on the card rises to the right on the screen, like the card's edges.
        let (left, right) = (plane.map([20.0, 60.0]), plane.map([390.0, 60.0]));
        assert!(right[1] < left[1] - 10.0);
    }

    // `slope` is the local direction of `map`: a small step along the card moves the screen
    // point by it. This is what tilts each glyph.
    #[test]
    fn slope_is_the_local_direction_of_the_projection() {
        let plane = Plane::through(QUAD);
        for p in [[30.0, 30.0], [200.0, 60.0], [380.0, 100.0]] {
            let j = plane.slope(p);
            let (o, dx, dy) = (plane.map(p), plane.map([p[0] + 1.0, p[1]]), plane.map([p[0], p[1] + 1.0]));
            assert!((dx[0] - o[0] - j[0][0]).abs() < 0.01 && (dx[1] - o[1] - j[1][0]).abs() < 0.01);
            assert!((dy[0] - o[0] - j[0][1]).abs() < 0.01 && (dy[1] - o[1] - j[1][1]).abs() < 0.01);
        }
    }

    #[test]
    fn a_spaced_run_is_upper_case_with_hair_spaces_between_glyphs() {
        let run = advances("ab c", true);
        let drawn: Vec<bool> = run.iter().map(|g| g.0.is_some()).collect();
        // A, hair, B, space, C
        assert_eq!(drawn, [true, false, true, false, true]);
        assert!((run[1].1 - HAIR).abs() < 1e-6 && (run[3].1 - SPACE).abs() < 1e-6);
        // Digits are tabular: the clock does not jitter as it counts.
        let digits = advances("0123456789", false);
        assert!(digits.iter().all(|g| (g.1 - digits[0].1).abs() < 1e-6));
    }
}
