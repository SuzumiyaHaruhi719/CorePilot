//! `ef::chart` (see `design-system/API.md`): sparkline, chart frame, gauge, tick ring and cells.
//!
//! Charts never allocate per frame: paths are rebuilt only when `points`, bounds or `epoch` change
//! (cache in keyed state), and inputs longer than 2 × the pixel width are decimated with
//! `crate::geometry::decimate_min_max`.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, Bounds, ElementId, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Path, PathBuilder, Pixels, Point, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, canvas, div, fill, point, px, relative, size,
};
use smallvec::{SmallVec, smallvec};

use super::focus::{FocusMark, focusable_with};
use super::motion::{self, WipeFrom, dur};
use super::shape;
use super::tokens::{Ef, EfHue, EfTone};
use super::typo::{EfText, EfTextExt, ef_text};
use crate::geometry::decimate_min_max;

const STROKE: f32 = 1.5;
const AREA_ALPHA: f32 = 0.196;
const BAR_ALPHA: f32 = 0.5;
const GRID_LINE: f32 = 1.0;

const SPARK_W: f32 = 120.0;
const SPARK_H: f32 = 24.0;

const PAD_TOP: f32 = 12.0;
const PAD_RIGHT: f32 = 12.0;
const PAD_BOTTOM: f32 = 20.0;
const PAD_LEFT: f32 = 40.0;
const Y_LABEL_GAP: f32 = 8.0;
const LEGEND_GAP: f32 = 12.0;
const LEGEND_BAR_W: f32 = 10.0;
const LEGEND_BAR_H: f32 = 2.0;
const LEGEND_BAR_GAP: f32 = 4.0;

const GAUGE_SIZE: f32 = 120.0;
const GAUGE_START: f32 = 135.0;
const GAUGE_SWEEP: f32 = 270.0;
const GAUGE_WIDTH: f32 = 6.0;
const GAUGE_TEXT_GAP: f32 = 4.0;

const RING_TICKS: usize = 40;
const RING_TICK_LEN: f32 = 5.0;
const RING_TICK_INSET: f32 = 8.0;
const RING_ARC_INSET: f32 = 2.0;
const RING_ARCS: [(f32, f32, f32); 2] = [(-90.0, -30.0, 5.0), (120.0, 165.0, 4.0)];

const CELL_W: f32 = 44.0;
const CELL_H: f32 = 28.0;
const CELL_GAP: f32 = 4.0;
const CELL_TEXT_INSET: f32 = 3.0;
const CELL_LINE: f32 = 2.0;
const CELL_MARK_ARM: f32 = 4.0;
const CELL_MARK_THICK: f32 = 1.5;

type CellClick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

fn sub_id(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

fn wipe_id(epoch: u64) -> ElementId {
    ElementId::NamedInteger(SharedString::new_static("ef-chart-wipe"), epoch)
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn extent(bounds: Bounds<Pixels>) -> Option<(f32, f32)> {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let finite = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
    (finite && w >= 1.0 && h >= 1.0).then_some((w, h))
}

fn grid_y(from_top: f32, height: f32) -> f32 {
    STROKE * 0.5 + from_top * (height - STROKE).max(0.0)
}

fn value_to_y(value: f32, min: f32, max: f32, height: f32) -> f32 {
    let span = max - min;
    let flat = span.abs() <= f32::EPSILON * min.abs().max(max.abs()).max(1.0);
    if !span.is_finite() || !value.is_finite() || flat {
        return height * 0.5;
    }
    grid_y(1.0 - ((value - min) / span).clamp(0.0, 1.0), height)
}

/// Top edge of a 1 px level line at `value`, mapped like a sample; `None` for a non-finite value.
fn reference_top(value: f32, range: (f32, f32), height: f32) -> Option<f32> {
    let (min, max) = range;
    value
        .is_finite()
        .then(|| value_to_y(value, min, max, height) - GRID_LINE * 0.5)
}

fn needs_decimation(len: usize, width_px: usize) -> bool {
    len > width_px.saturating_mul(2)
}

fn label_fraction(index: usize, count: usize) -> f32 {
    if count < 2 {
        0.0
    } else {
        index as f32 / (count - 1) as f32
    }
}

fn data_range<'a>(series: impl IntoIterator<Item = &'a [f32]>) -> Option<(f32, f32)> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &value in series.into_iter().flatten() {
        if value.is_finite() {
            lo = lo.min(value);
            hi = hi.max(value);
        }
    }
    (lo <= hi).then_some((lo, hi))
}

fn resolve_range<'a>(
    explicit: Option<(f32, f32)>,
    series: impl IntoIterator<Item = &'a [f32]>,
) -> (f32, f32) {
    match explicit {
        Some((min, max)) if min.is_finite() && max.is_finite() => (min, max),
        _ => data_range(series).unwrap_or((0.0, 0.0)),
    }
}

fn trace(points: &[f32], width: f32, height: f32, range: (f32, f32)) -> Vec<(f32, f32)> {
    let (min, max) = range;
    let width_px = width.round().max(1.0) as usize;
    if needs_decimation(points.len(), width_px) {
        let buckets = decimate_min_max(points, width_px);
        let last = buckets.len().saturating_sub(1).max(1) as f32;
        let mut out = Vec::with_capacity(buckets.len() * 2);
        for (index, &(lo, hi, _)) in buckets.iter().enumerate() {
            let x = width * index as f32 / last;
            out.push((x, value_to_y(hi, min, max, height)));
            if hi > lo {
                out.push((x, value_to_y(lo, min, max, height)));
            }
        }
        out
    } else {
        let last = points.len().saturating_sub(1).max(1) as f32;
        points
            .iter()
            .enumerate()
            .filter(|(_, value)| value.is_finite())
            .map(|(index, &value)| {
                (
                    width * index as f32 / last,
                    value_to_y(value, min, max, height),
                )
            })
            .collect()
    }
}

fn line_path(trace: &[(f32, f32)]) -> Option<Path<Pixels>> {
    let (&(x0, y0), rest) = trace.split_first()?;
    if rest.is_empty() {
        return None;
    }
    let mut builder = PathBuilder::stroke(px(STROKE));
    builder.move_to(point(px(x0), px(y0)));
    for &(x, y) in rest {
        builder.line_to(point(px(x), px(y)));
    }
    builder.build().ok()
}

fn area_path(trace: &[(f32, f32)], height: f32) -> Option<Path<Pixels>> {
    if trace.len() < 2 {
        return None;
    }
    let (&(first_x, _), &(last_x, _)) = (trace.first()?, trace.last()?);
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(first_x), px(height)));
    for &(x, y) in trace {
        builder.line_to(point(px(x), px(y)));
    }
    builder.line_to(point(px(last_x), px(height)));
    builder.close();
    builder.build().ok()
}

fn placed(path: &Path<Pixels>, origin: Point<Pixels>) -> Path<Pixels> {
    let mut out = path.clone();
    for vertex in &mut out.vertices {
        vertex.xy_position += origin;
    }
    out.bounds.origin += origin;
    out
}

fn paint_row(window: &mut Window, bounds: Bounds<Pixels>, top: f32, height: f32, color: Hsla) {
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.origin.x, bounds.origin.y + px(top)),
            size(bounds.size.width, px(height)),
        ),
        color,
    ));
}

struct PlotSpec {
    series: SmallVec<[(Arc<[f32]>, Hsla); 2]>,
    area: Option<Hsla>,
    range: Option<(f32, f32)>,
    epoch: u64,
    reference: Option<(f32, Hsla)>,
}

struct PlotKey {
    points: SmallVec<[Arc<[f32]>; 2]>,
    size: (i32, i32),
    range: Option<(u32, u32)>,
    epoch: u64,
    area: bool,
}

fn plot_size(width: f32, height: f32) -> (i32, i32) {
    (width.round() as i32, height.round() as i32)
}

fn range_bits(range: Option<(f32, f32)>) -> Option<(u32, u32)> {
    range.map(|(min, max)| (min.to_bits(), max.to_bits()))
}

impl PlotKey {
    fn of(spec: &PlotSpec, width: f32, height: f32) -> Self {
        Self {
            points: spec.series.iter().map(|(points, _)| points.clone()).collect(),
            size: plot_size(width, height),
            range: range_bits(spec.range),
            epoch: spec.epoch,
            area: spec.area.is_some(),
        }
    }

    /// Compares against the live inputs without building a key, so an unchanged paint allocates nothing.
    fn matches(&self, spec: &PlotSpec, width: f32, height: f32) -> bool {
        self.size == plot_size(width, height)
            && self.range == range_bits(spec.range)
            && self.epoch == spec.epoch
            && self.area == spec.area.is_some()
            && self.points.len() == spec.series.len()
            && self
                .points
                .iter()
                .zip(&spec.series)
                .all(|(a, (b, _))| Arc::ptr_eq(a, b) && a.len() == b.len())
    }
}

#[derive(Default)]
struct PlotCache {
    key: Option<PlotKey>,
    lines: Vec<Option<Path<Pixels>>>,
    area: Option<Path<Pixels>>,
    range: (f32, f32),
}

impl PlotCache {
    fn refresh(&mut self, spec: &PlotSpec, width: f32, height: f32) {
        if self.key.as_ref().is_some_and(|stored| stored.matches(spec, width, height)) {
            return;
        }
        let range = resolve_range(spec.range, spec.series.iter().map(|(points, _)| &points[..]));
        self.range = range;
        self.area = None;
        self.lines.clear();
        for (index, (points, _)) in spec.series.iter().enumerate() {
            let trace = trace(points, width, height, range);
            if index == 0 && spec.area.is_some() {
                self.area = area_path(&trace, height);
            }
            self.lines.push(line_path(&trace));
        }
        self.key = Some(PlotKey::of(spec, width, height));
    }
}

fn paint_plot(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    spec: &PlotSpec,
    cache: &Entity<PlotCache>,
    baseline: Option<Hsla>,
) {
    let Some((width, height)) = extent(bounds) else {
        return;
    };
    cache.update(cx, |state, _| state.refresh(spec, width, height));
    let state = cache.read(cx);
    let origin = bounds.origin;
    if let Some((value, color)) = spec.reference {
        if let Some(top) = reference_top(value, state.range, height) {
            paint_row(window, bounds, top, GRID_LINE, color);
        }
    }
    if let (Some(area), Some(color)) = (&state.area, spec.area) {
        window.paint_path(placed(area, origin), color);
    }
    let mut drawn = false;
    for (line, (_, color)) in state.lines.iter().zip(&spec.series) {
        if let Some(line) = line {
            window.paint_path(placed(line, origin), *color);
            drawn = true;
        }
    }
    if let Some(color) = baseline.filter(|_| !drawn) {
        paint_row(window, bounds, height - GRID_LINE, GRID_LINE, color);
    }
}

fn paint_grid(window: &mut Window, bounds: Bounds<Pixels>, rows: usize, color: Hsla) {
    let Some((_, height)) = extent(bounds) else {
        return;
    };
    for row in 0..rows {
        let y = grid_y(label_fraction(row, rows), height) - GRID_LINE * 0.5;
        paint_row(window, bounds, y, GRID_LINE, color);
    }
}

fn plot_area<E: Styled>(el: E) -> E {
    el.absolute()
        .top(px(PAD_TOP))
        .right(px(PAD_RIGHT))
        .bottom(px(PAD_BOTTOM))
        .left(px(PAD_LEFT))
}

/// Small inline line chart.
#[derive(IntoElement)]
pub struct EfSparkline {
    id: ElementId,
    points: Arc<[f32]>,
    hue: EfHue,
    range: Option<(f32, f32)>,
    w: f32,
    h: f32,
    fill_width: bool,
    area: bool,
    epoch: u64,
    reference: Option<f32>,
    color: Option<Hsla>,
}

impl EfSparkline {
    /// Sparkline of `points` in the identity `hue`, 120×24 with an area fill by default.
    pub fn new(id: impl Into<ElementId>, points: Arc<[f32]>, hue: EfHue) -> Self {
        Self {
            id: id.into(),
            points,
            hue,
            range: None,
            w: SPARK_W,
            h: SPARK_H,
            fill_width: false,
            area: true,
            epoch: 0,
            reference: None,
            color: None,
        }
    }

    /// Stroke and area in this colour instead of the hue's.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Fixed value range mapped to the bottom and top edges (default: the data min and max).
    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.range = Some((min, max));
        self
    }

    /// Fixed size in px.
    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.w = finite_or(w, SPARK_W).max(0.0);
        self.h = finite_or(h, SPARK_H).max(0.0);
        self
    }

    /// Whether the area under the curve is filled.
    pub fn area(mut self, b: bool) -> Self {
        self.area = b;
        self
    }

    /// Replays the wipe and rebuilds the path when it changes.
    pub fn epoch(mut self, epoch: u64) -> Self {
        self.epoch = epoch;
        self
    }

    /// Width is 100 % of the container instead of the `size` width; the height still comes from `size`.
    pub fn fill_width(mut self) -> Self {
        self.fill_width = true;
        self
    }

    /// A 1 px `chart_grid` level line across the plot at `value`, drawn under the series.
    pub fn reference(mut self, value: f32) -> Self {
        self.reference = Some(value);
        self
    }
}

impl RenderOnce for EfSparkline {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let stroke = self.color.unwrap_or_else(|| ef.hue(self.hue));
        let baseline = ef.chart_grid;
        let cache = window.use_keyed_state(sub_id(&self.id, "ef-spark-paths"), cx, |_, _| {
            PlotCache::default()
        });
        let spec = PlotSpec {
            series: smallvec![(self.points, stroke)],
            area: self.area.then(|| stroke.opacity(AREA_ALPHA)),
            range: self.range,
            epoch: self.epoch,
            reference: self.reference.map(|value| (value, baseline)),
        };
        let plot = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                paint_plot(window, cx, bounds, &spec, &cache, Some(baseline));
            },
        )
        .size_full();
        let root = div().id(self.id).flex_none();
        let root = if self.fill_width {
            root.w_full()
        } else {
            root.w(px(self.w))
        };
        root.h(px(self.h))
            .child(motion::wipe(
                plot,
                wipe_id(self.epoch),
                WipeFrom::Left,
                dur::CHART_WIPE,
                0,
                cx,
            ))
    }
}

/// One series of an `EfChartFrame`.
#[derive(Clone, PartialEq, Debug)]
pub struct EfSeries {
    /// Samples, oldest first.
    pub points: Arc<[f32]>,
    /// Identity hue of the stroke and legend bar.
    pub hue: EfHue,
    /// Legend label.
    pub label: SharedString,
}

impl EfSeries {
    /// Series of `points` drawn in `hue`, listed in the legend as `label`.
    pub fn new(points: Arc<[f32]>, hue: EfHue, label: impl Into<SharedString>) -> Self {
        Self {
            points,
            hue,
            label: label.into(),
        }
    }
}

/// Framed multi-series line chart with axis labels.
#[derive(IntoElement)]
pub struct EfChartFrame {
    id: ElementId,
    series: Vec<EfSeries>,
    range: Option<(f32, f32)>,
    y_labels: Vec<SharedString>,
    x_labels: Vec<SharedString>,
    height: Option<f32>,
    epoch: u64,
    overlay: Option<AnyElement>,
}

impl EfChartFrame {
    /// Chart of `series` on a band; the first series also gets the area fill.
    pub fn new(id: impl Into<ElementId>, series: Vec<EfSeries>) -> Self {
        Self {
            id: id.into(),
            series,
            range: None,
            y_labels: Vec::new(),
            x_labels: Vec::new(),
            height: None,
            epoch: 0,
            overlay: None,
        }
    }

    /// Fixed value range shared by all series (default: the min and max of all data).
    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.range = Some((min, max));
        self
    }

    /// Y axis labels from top to bottom; each one gets a grid line.
    pub fn y_labels(mut self, labels: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.y_labels = labels.into_iter().map(Into::into).collect();
        self
    }

    /// X axis labels from left to right along the bottom.
    pub fn x_labels(mut self, labels: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.x_labels = labels.into_iter().map(Into::into).collect();
        self
    }

    /// Total height in px, padding included.
    pub fn height(mut self, px: f32) -> Self {
        self.height = Some(finite_or(px, 0.0).max(0.0));
        self
    }

    /// Replays the wipe and rebuilds the paths when it changes.
    pub fn epoch(mut self, epoch: u64) -> Self {
        self.epoch = epoch;
        self
    }

    /// Element placed absolutely over the plot area.
    pub fn overlay(mut self, el: impl IntoElement) -> Self {
        self.overlay = Some(el.into_any_element());
        self
    }
}

impl RenderOnce for EfChartFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            series,
            range,
            y_labels,
            x_labels,
            height,
            epoch,
            overlay,
        } = self;
        let ef = Ef::of(cx);
        let grid = ef.chart_grid;
        let label_color = ef.on_dark_secondary;
        let cache = window.use_keyed_state(sub_id(&id, "ef-frame-paths"), cx, |_, _| {
            PlotCache::default()
        });
        let cx: &App = cx;

        let spec = PlotSpec {
            series: series
                .iter()
                .map(|s| (s.points.clone(), ef.hue(s.hue)))
                .collect(),
            area: series.first().map(|s| ef.hue(s.hue).opacity(AREA_ALPHA)),
            range,
            epoch,
            reference: None,
        };
        let rows = y_labels.len();
        let grid_layer = plot_area(canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint_grid(window, bounds, rows, grid),
        ));
        let series_layer = plot_area(canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| paint_plot(window, cx, bounds, &spec, &cache, None),
        ));

        let label_half = EfText::Label.size() * EfText::Label.line_height() * 0.5;
        let y_axis = div()
            .absolute()
            .top(px(PAD_TOP + STROKE * 0.5))
            .bottom(px(PAD_BOTTOM + STROKE * 0.5))
            .left_0()
            .w(px(PAD_LEFT - Y_LABEL_GAP))
            .children(y_labels.into_iter().enumerate().map(|(index, text)| {
                ef_text(EfText::Label, text, label_color, cx)
                    .absolute()
                    .right_0()
                    .top(relative(label_fraction(index, rows)))
                    .mt(px(-label_half))
                    .whitespace_nowrap()
            }));
        let x_axis = div()
            .absolute()
            .left(px(PAD_LEFT))
            .right(px(PAD_RIGHT))
            .bottom_0()
            .h(px(PAD_BOTTOM))
            .flex()
            .items_center()
            .justify_between()
            .children(
                x_labels
                    .into_iter()
                    .map(|text| ef_text(EfText::Label, text, label_color, cx).whitespace_nowrap()),
            );
        let legend = div()
            .absolute()
            .top_0()
            .right(px(PAD_RIGHT))
            .h(px(PAD_TOP))
            .flex()
            .items_center()
            .gap(px(LEGEND_GAP))
            .children(series.iter().map(|s| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(LEGEND_BAR_GAP))
                    .child(
                        div()
                            .w(px(LEGEND_BAR_W))
                            .h(px(LEGEND_BAR_H))
                            .bg(ef.hue(s.hue)),
                    )
                    .child(ef_text(EfText::Label, s.label.clone(), label_color, cx))
            }));

        let mut root = div().id(id).relative().w_full().bg(ef.band);
        root = match height {
            Some(h) => root.h(px(h)),
            None => root.h_full(),
        };
        root = root
            .child(grid_layer)
            .child(motion::wipe(
                series_layer,
                wipe_id(epoch),
                WipeFrom::Left,
                dur::CHART_WIPE,
                0,
                cx,
            ))
            .child(y_axis)
            .child(x_axis)
            .child(legend);
        if let Some(overlay) = overlay {
            root = root.child(plot_area(div()).child(overlay));
        }
        root
    }
}

fn gauge_end(fraction: f32) -> f32 {
    GAUGE_START + GAUGE_SWEEP * unit(fraction)
}

fn gauge_color(ef: &Ef, tone: EfTone) -> Hsla {
    match tone {
        EfTone::Neutral => ef.yellow_bar,
        other => ef.tone(other),
    }
}

fn paint_gauge(window: &mut Window, bounds: Bounds<Pixels>, fraction: f32, track: Hsla, value: Hsla) {
    let Some((w, h)) = extent(bounds) else {
        return;
    };
    let center = bounds.center();
    let radius = w.min(h) * 0.5 - GAUGE_WIDTH * 0.5;
    let full = GAUGE_START + GAUGE_SWEEP;
    if let Some(path) = shape::arc_path(center, radius, GAUGE_START, full, GAUGE_WIDTH) {
        window.paint_path(path, track);
    }
    if fraction > 0.0 {
        if let Some(path) = shape::arc_path(center, radius, GAUGE_START, gauge_end(fraction), GAUGE_WIDTH) {
            window.paint_path(path, value);
        }
    }
}

/// Arc gauge.
#[derive(IntoElement)]
pub struct EfGauge {
    id: ElementId,
    fraction: f32,
    size: f32,
    label: Option<SharedString>,
    value: Option<SharedString>,
    tone: EfTone,
}

impl EfGauge {
    /// 270° gauge filled to `fraction` (0..=1), 120 px square by default.
    pub fn new(id: impl Into<ElementId>, fraction: f32) -> Self {
        Self {
            id: id.into(),
            fraction,
            size: GAUGE_SIZE,
            label: None,
            value: None,
            tone: EfTone::Neutral,
        }
    }

    /// Side of the square in px.
    pub fn size(mut self, px: f32) -> Self {
        self.size = finite_or(px, GAUGE_SIZE).max(0.0);
        self
    }

    /// Caption under the value.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = Some(text.into());
        self
    }

    /// Value text in the center.
    pub fn value(mut self, text: impl Into<SharedString>) -> Self {
        self.value = Some(text.into());
        self
    }

    /// Recolors the value arc (`Neutral` keeps `yellow_bar`).
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }
}

impl RenderOnce for EfGauge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let track = ef.surface_muted;
        let arc = gauge_color(ef, self.tone);
        let fraction = unit(motion::glide(
            sub_id(&self.id, "ef-gauge-value"),
            unit(self.fraction),
            window,
            cx,
        ));
        let mut gauge = div()
            .relative()
            .flex_none()
            .size(px(self.size))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(GAUGE_TEXT_GAP))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| paint_gauge(window, bounds, fraction, track, arc),
                )
                .absolute()
                .inset_0(),
            );
        if let Some(value) = self.value {
            gauge = gauge.child(ef_text(EfText::StatValue, value, ef.on_dark, cx));
        }
        if let Some(label) = self.label {
            gauge = gauge.child(ef_text(EfText::Label, label, ef.on_dark_secondary, cx));
        }
        gauge
    }
}

fn paint_ring(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    let Some((w, h)) = extent(bounds) else {
        return;
    };
    let center = bounds.center();
    let half = w.min(h) * 0.5;
    shape::paint_tick_ring(
        window,
        center,
        half - RING_TICK_INSET,
        RING_TICKS,
        RING_TICK_LEN,
        color,
    );
    for (start, end, width) in RING_ARCS {
        if let Some(path) = shape::arc_path(center, half - RING_ARC_INSET, start, end, width) {
            window.paint_path(path, color);
        }
    }
}

/// Decorative tick ring with a centered element.
#[derive(IntoElement)]
pub struct EfTickRing {
    size: f32,
    center: Option<AnyElement>,
}

impl EfTickRing {
    /// Tick ring `size` px square.
    pub fn new(size: f32) -> Self {
        Self {
            size: finite_or(size, 0.0).max(0.0),
            center: None,
        }
    }

    /// Element centered inside the ring.
    pub fn center(mut self, el: impl IntoElement) -> Self {
        self.center = Some(el.into_any_element());
        self
    }
}

impl RenderOnce for EfTickRing {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = Ef::of(cx).ring_line;
        let mut ring = div()
            .relative()
            .flex_none()
            .size(px(self.size))
            .flex()
            .items_center()
            .justify_center()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| paint_ring(window, bounds, color),
                )
                .absolute()
                .inset_0(),
            );
        if let Some(center) = self.center {
            ring = ring.child(center);
        }
        ring
    }
}

fn bar_extent(fraction: f32, height: f32) -> Option<(f32, f32)> {
    let bar = unit(fraction) * height;
    (bar > 0.0).then_some((height - bar, bar))
}

// A label without a second readout gets its own text band. A full load
// must never draw the bright cap across the digits of a core number.
const CELL_LABEL_H: f32 = 2.0 * CELL_TEXT_INSET + EfText::Chip.size() * EfText::Chip.line_height();

fn meter_extent(fraction: f32, height: f32, label_only: bool) -> Option<(f32, f32)> {
    let inset = if label_only { CELL_LABEL_H } else { 0.0 };
    let (top, bar) = bar_extent(fraction, (height - inset).max(0.0))?;
    Some((inset + top, bar))
}

fn paint_cell(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    fraction: f32,
    bar: Hsla,
    line: Hsla,
    mark: Option<Hsla>,
    label_only: bool,
) {
    let Some((_, height)) = extent(bounds) else {
        return;
    };
    if let Some((top, bar_height)) = meter_extent(fraction, height, label_only) {
        paint_row(window, bounds, top, bar_height, bar);
        paint_row(window, bounds, top, bar_height.min(CELL_LINE), line);
    }
    if let Some(color) = mark {
        shape::paint_corner_marks(window, bounds, CELL_MARK_ARM, CELL_MARK_THICK, 0.0, color);
    }
}

/// Grid of fill cells (per-core load and similar).
#[derive(IntoElement)]
pub struct EfCells {
    id: ElementId,
    fractions: Arc<[f32]>,
    hue: EfHue,
    columns: Option<usize>,
    cell: (f32, f32),
    labels: Arc<[SharedString]>,
    values: Arc<[SharedString]>,
    selected: Arc<[bool]>,
    on_click: Option<CellClick>,
}

impl EfCells {
    /// One cell per entry of `fractions` (0..=1), each a bar in `hue`.
    pub fn new(id: impl Into<ElementId>, fractions: Arc<[f32]>, hue: EfHue) -> Self {
        Self {
            id: id.into(),
            fractions,
            hue,
            columns: None,
            cell: (CELL_W, CELL_H),
            labels: Arc::from([]),
            values: Arc::from([]),
            selected: Arc::from([]),
            on_click: None,
        }
    }

    /// Cells per row (default: all cells in one row).
    pub fn columns(mut self, n: usize) -> Self {
        self.columns = Some(n.max(1));
        self
    }

    /// Cell size in px (default 44×28).
    pub fn cell(mut self, w: f32, h: f32) -> Self {
        self.cell = (finite_or(w, CELL_W).max(0.0), finite_or(h, CELL_H).max(0.0));
        self
    }

    /// Top-left label of each cell, by index.
    pub fn labels(mut self, labels: Arc<[SharedString]>) -> Self {
        self.labels = labels;
        self
    }

    /// Bottom-right value text of each cell, by index.
    pub fn values(mut self, values: Arc<[SharedString]>) -> Self {
        self.values = values;
        self
    }

    /// Selection flag of each cell, by index.
    pub fn selected(mut self, selected: Arc<[bool]>) -> Self {
        self.selected = selected;
        self
    }

    /// Makes every cell clickable and a tab stop (`Enter` / `Space` act as a click); receives the
    /// cell index. The cells sit 4 px apart, so a cell's focus mark lies on its own edge
    /// ([`FocusMark::Inside`]).
    pub fn on_click(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for EfCells {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Scope the keyed animation and focus states once per grid. A small
        // integer is then unique without formatting a new string per cell.
        window.with_id(self.id.clone(), |window| self.render_grid(window, cx))
    }
}

impl EfCells {
    fn render_grid(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let hue = ef.hue(self.hue);
        let bar = hue.opacity(BAR_ALPHA);
        let mark = ef.yellow_line;
        let (band, band_hover) = (ef.band, ef.band_selected);
        let (label_rest, label_on, value_color) = (ef.on_dark_secondary, ef.on_dark, ef.on_dark);
        let (cell_w, cell_h) = self.cell;
        let count = self.fractions.len();
        let columns = self.columns.unwrap_or(count).max(1);

        let mut grid = div()
            .id(self.id.clone())
            .flex()
            .flex_col()
            .gap(px(CELL_GAP));
        for start in (0..count).step_by(columns) {
            let mut row = div().flex().gap(px(CELL_GAP));
            for index in start..(start + columns).min(count) {
                let cell_id = ElementId::Integer(index as u64);
                let label_only = index < self.labels.len() && index >= self.values.len();
                let (hover, hovered) = motion::hover_state(cell_id.clone(), window, cx);
                let t = motion::toward(cell_id.clone(), hovered, dur::HOVER_COLOR, window, cx);
                let fraction = unit(motion::glide(
                    cell_id.clone(),
                    unit(self.fractions[index]),
                    window,
                    cx,
                ));
                let selected = self.selected.get(index).copied().unwrap_or(false);
                let mark = selected.then_some(mark);
                let mut cell = div()
                    .id(cell_id.clone())
                    .relative()
                    .flex_none()
                    .w(px(cell_w))
                    .h(px(cell_h))
                    .bg(motion::mix(band, band_hover, t))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                paint_cell(window, bounds, fraction, bar, hue, mark, label_only);
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .on_hover(move |h, _, cx| {
                        hover.update(cx, |v, cx| {
                            if *v != *h {
                                *v = *h;
                                cx.notify();
                            }
                        });
                    });
                if let Some(label) = self.labels.get(index) {
                    let color = if selected { label_on } else { label_rest };
                    let text = if label_only && label.bytes().all(|b| b.is_ascii_digit()) {
                        // Tabular core IDs already arrive as shared strings. Avoid
                        // allocating a second spaced string on every frame.
                        div()
                            .ef_text(EfText::Chip, cx)
                            .text_color(color)
                            .text_center()
                            .left(px(0.0))
                            .w(px(cell_w))
                            .child(label.clone())
                    } else {
                        ef_text(EfText::Chip, label.clone(), color, cx).left(px(CELL_TEXT_INSET))
                    };
                    cell = cell.child(text.absolute().top(px(CELL_TEXT_INSET)));
                }
                if let Some(value) = self.values.get(index) {
                    cell = cell.child(
                        ef_text(EfText::Counter, value.clone(), value_color, cx)
                            .absolute()
                            .bottom(px(CELL_TEXT_INSET))
                            .right(px(CELL_TEXT_INSET)),
                    );
                }
                if let Some(handler) = self.on_click.clone() {
                    let activate = Rc::clone(&handler);
                    cell = focusable_with(
                        cell.cursor_pointer()
                            .on_click(move |_, window, cx| handler(index, window, cx)),
                        cell_id,
                        true,
                        FocusMark::Inside,
                        move |window, cx| activate(index, window, cx),
                        window,
                        cx,
                    );
                }
                row = row.child(cell);
            }
            grid = grid.child(row);
        }
        grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_maps_into_the_plot_with_the_stroke_inside() {
        let h = 24.0;
        assert_eq!(value_to_y(0.0, 0.0, 100.0, h), h - STROKE * 0.5);
        assert_eq!(value_to_y(100.0, 0.0, 100.0, h), STROKE * 0.5);
        assert!((value_to_y(50.0, 0.0, 100.0, h) - h * 0.5).abs() < 1e-4);
        assert_eq!(value_to_y(-20.0, 0.0, 100.0, h), value_to_y(0.0, 0.0, 100.0, h));
        assert_eq!(value_to_y(140.0, 0.0, 100.0, h), value_to_y(100.0, 0.0, 100.0, h));
        assert_eq!(grid_y(0.0, h), value_to_y(100.0, 0.0, 100.0, h));
        assert_eq!(grid_y(1.0, h), value_to_y(0.0, 0.0, 100.0, h));
    }

    #[test]
    fn flat_data_maps_to_the_vertical_center() {
        assert_eq!(value_to_y(42.0, 42.0, 42.0, 24.0), 12.0);
        assert_eq!(value_to_y(f32::NAN, 0.0, 1.0, 24.0), 12.0);
        let flat = [7.0_f32; 10];
        let range = resolve_range(None, [&flat[..]]);
        let points = trace(&flat, 120.0, 24.0, range);
        assert_eq!(points.len(), 10);
        assert!(points.iter().all(|&(_, y)| y == 12.0));
    }

    #[test]
    fn decimation_starts_above_twice_the_pixel_width() {
        assert!(!needs_decimation(240, 120));
        assert!(needs_decimation(241, 120));
        let sparse: Vec<f32> = (0..240).map(|i| i as f32).collect();
        assert_eq!(trace(&sparse, 120.0, 24.0, (0.0, 239.0)).len(), 240);
        let dense: Vec<f32> = (0..36_000).map(|i| (i % 97) as f32).collect();
        let points = trace(&dense, 120.0, 24.0, (0.0, 96.0));
        assert!(!points.is_empty() && points.len() <= 240);
        assert!(points.iter().all(|&(x, y)| (0.0..=120.0).contains(&x) && (0.0..=24.0).contains(&y)));
    }

    #[test]
    fn range_prefers_explicit_bounds_and_skips_non_finite_samples() {
        let samples = [3.0, f32::NAN, -2.0, f32::INFINITY];
        assert_eq!(resolve_range(Some((0.0, 100.0)), [&samples[..]]), (0.0, 100.0));
        assert_eq!(resolve_range(Some((f32::NAN, 1.0)), [&samples[..]]), (-2.0, 3.0));
        assert_eq!(resolve_range(None, [&[][..]]), (0.0, 0.0));
    }

    #[test]
    fn lines_need_two_points() {
        assert!(line_path(&[]).is_none());
        assert!(line_path(&[(0.0, 4.0)]).is_none());
        assert!(line_path(&[(0.0, 4.0), (10.0, 8.0)]).is_some());
        assert!(area_path(&[(0.0, 4.0)], 24.0).is_none());
        assert!(area_path(&[(0.0, 4.0), (10.0, 8.0)], 24.0).is_some());
    }

    #[test]
    fn cache_key_follows_the_points_allocation_size_and_epoch() {
        let a: Arc<[f32]> = Arc::from(vec![1.0, 2.0]);
        let b: Arc<[f32]> = Arc::from(vec![1.0, 2.0]);
        let spec = |points: &Arc<[f32]>, epoch: u64| PlotSpec {
            series: smallvec![(points.clone(), Ef::dark().data)],
            area: None,
            range: None,
            epoch,
            reference: None,
        };
        let key = PlotKey::of(&spec(&a, 0), 120.2, 24.0);
        assert!(key.matches(&spec(&a, 0), 119.8, 24.0));
        assert!(!key.matches(&spec(&b, 0), 120.0, 24.0));
        assert!(!key.matches(&spec(&a, 1), 120.0, 24.0));
        assert!(!key.matches(&spec(&a, 0), 121.0, 24.0));
        let mut ranged = spec(&a, 0);
        ranged.range = Some((0.0, 100.0));
        assert!(!key.matches(&ranged, 120.0, 24.0));

        let three = PlotSpec {
            series: smallvec![
                (a.clone(), Ef::dark().data),
                (a.clone(), Ef::dark().ice),
                (b.clone(), Ef::dark().fire),
            ],
            area: None,
            range: None,
            epoch: 0,
            reference: None,
        };
        let key = PlotKey::of(&three, 200.0, 80.0);
        assert!(key.matches(&three, 200.0, 80.0));
        assert!(!key.matches(&spec(&a, 0), 200.0, 80.0));
    }

    #[test]
    fn reference_line_sits_where_a_sample_of_its_value_would() {
        let h = 24.0;
        let range = (0.0, 100.0);
        let half = GRID_LINE * 0.5;
        assert_eq!(reference_top(50.0, range, h), Some(value_to_y(50.0, 0.0, 100.0, h) - half));
        assert_eq!(reference_top(100.0, range, h), Some(STROKE * 0.5 - half));
        assert_eq!(reference_top(0.0, range, h), Some(h - STROKE * 0.5 - half));
        assert_eq!(reference_top(250.0, range, h), reference_top(100.0, range, h));
        assert_eq!(reference_top(7.0, (7.0, 7.0), h), Some(h * 0.5 - half));
        assert_eq!(reference_top(f32::NAN, range, h), None);
        assert_eq!(reference_top(f32::INFINITY, range, h), None);
        let top = reference_top(-5.0, range, h).unwrap_or(-1.0);
        assert!(top >= 0.0 && top + GRID_LINE <= h);
    }

    #[test]
    fn cache_keeps_the_resolved_range_for_the_reference_line() {
        let points: Arc<[f32]> = Arc::from(vec![2.0, f32::NAN, 8.0]);
        let mut spec = PlotSpec {
            series: smallvec![(points, Ef::dark().data)],
            area: None,
            range: None,
            epoch: 0,
            reference: Some((5.0, Ef::dark().chart_grid)),
        };
        let mut cache = PlotCache::default();
        cache.refresh(&spec, 120.0, 24.0);
        assert_eq!(cache.range, (2.0, 8.0));
        spec.range = Some((0.0, 100.0));
        cache.refresh(&spec, 120.0, 24.0);
        assert_eq!(cache.range, (0.0, 100.0));
    }

    #[test]
    fn y_labels_spread_top_to_bottom() {
        assert_eq!(label_fraction(0, 3), 0.0);
        assert_eq!(label_fraction(1, 3), 0.5);
        assert_eq!(label_fraction(2, 3), 1.0);
        assert_eq!(label_fraction(0, 1), 0.0);
    }

    #[test]
    fn gauge_sweeps_270_degrees_from_135() {
        assert_eq!(gauge_end(0.0), 135.0);
        assert_eq!(gauge_end(0.5), 270.0);
        assert_eq!(gauge_end(1.0), 405.0);
        assert_eq!(gauge_end(f32::NAN), 135.0);
        assert_eq!(gauge_end(3.0), 405.0);
    }

    #[test]
    fn core_meters_leave_the_label_clear_at_full_load() {
        for height in [24.0, 28.0, 36.0] {
            for load in [0.05, 0.5, 1.0, 1.5] {
                let (top, bar) = meter_extent(load, height, true).unwrap();
                assert!(top >= CELL_LABEL_H);
                assert!((top + bar - height).abs() < 1e-4);
                assert_eq!(meter_extent(load, height, false), bar_extent(load, height));
            }
        }
        assert!(meter_extent(1.0, 12.0, true).is_none());
    }

    #[test]
    fn cell_bar_rises_from_the_bottom() {
        assert_eq!(bar_extent(0.5, 28.0), Some((14.0, 14.0)));
        assert_eq!(bar_extent(1.0, 28.0), Some((0.0, 28.0)));
        assert_eq!(bar_extent(2.0, 28.0), Some((0.0, 28.0)));
        assert_eq!(bar_extent(0.0, 28.0), None);
        assert_eq!(bar_extent(f32::NAN, 28.0), None);
    }
}
