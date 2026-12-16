//! `ef::flow` (see `design-system/API.md`): flow nodes, orthogonal links and lanes.

use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    canvas, div, point, px, AnyElement, App, Bounds, ClickEvent, ElementId, Hsla,
    InteractiveElement as _, IntoElement, ParentElement, PathBuilder, Pixels, Point, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};
use smallvec::SmallVec;

use super::header::EfSectionTitle;
use super::motion;
use super::shape;
use super::surface::EfGhost;
use super::tokens::Ef;
use super::typo::{ef_text, EfText};

const NODE_W: f32 = 132.0;
const NODE_H: f32 = 56.0;
const NODE_PAD_X: f32 = 10.0;
const NODE_GAP: f32 = 8.0;
const CODE_BLOCK: f32 = 22.0;
const DOT: f32 = 6.0;
const DOT_INSET: f32 = 8.0;
const SKIPPED_OPACITY: f32 = 0.502;
const RUN_BLINKS: u8 = 2;

const LINK_WIDTH: f32 = 2.0;
const CHEVRON_MIN_SEGMENT: f32 = 48.0;
const CHEVRON_LEN: f32 = 5.0;
const CHEVRON_SPAN: f32 = 8.0;
const AXIS_EPSILON: f32 = 1e-3;
const MIN_EXTENT: f32 = 1.0;

const LANE_GRID_MINOR: f32 = 24.0;
const LANE_GRID_MAJOR: f32 = 96.0;
const LANE_GHOST_TOP: f32 = -40.0;
const LANE_GHOST_LEFT: f32 = 8.0;
const LANE_TITLE_PAD: f32 = 12.0;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

fn sub_id(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), SharedString::new_static(name))
}

/// Execution state of an `EfFlowNode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlowState {
    /// Waiting to run.
    Idle,
    /// Currently running.
    Running,
    /// Finished successfully.
    Done,
    /// Finished with an error.
    Failed,
    /// Not run.
    Skipped,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct NodeColors {
    fill: Hsla,
    label: Hsla,
    detail: Hsla,
    dot: Option<Hsla>,
}

fn node_colors(state: FlowState, ef: &Ef) -> NodeColors {
    let resting = NodeColors {
        fill: ef.plate,
        label: ef.plate_ink,
        detail: ef.plate_ink_secondary,
        dot: None,
    };
    match state {
        FlowState::Idle => NodeColors {
            dot: Some(ef.tick),
            ..resting
        },
        FlowState::Running => NodeColors {
            fill: ef.yellow,
            label: ef.on_yellow,
            detail: ef.on_yellow,
            dot: Some(ef.on_yellow),
        },
        FlowState::Done => NodeColors {
            dot: Some(ef.ok),
            ..resting
        },
        FlowState::Failed => NodeColors {
            detail: ef.danger_deep,
            dot: Some(ef.danger),
            ..resting
        },
        FlowState::Skipped => resting,
    }
}

fn node_width(px: f32) -> f32 {
    if px.is_finite() {
        px.max(0.0)
    } else {
        NODE_W
    }
}

/// Flow-graph node.
#[derive(IntoElement)]
pub struct EfFlowNode {
    id: ElementId,
    code: SharedString,
    label: SharedString,
    state: FlowState,
    detail: Option<SharedString>,
    on_click: Option<ClickHandler>,
    width: f32,
}

impl EfFlowNode {
    /// Creates a node with its station code and label.
    pub fn new(
        id: impl Into<ElementId>,
        code: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            code: code.into(),
            label: label.into(),
            state: FlowState::Idle,
            detail: None,
            on_click: None,
            width: NODE_W,
        }
    }

    /// Sets the execution state.
    pub fn state(mut self, state: FlowState) -> Self {
        self.state = state;
        self
    }

    /// Sets the detail line under the label.
    pub fn detail(mut self, text: impl Into<SharedString>) -> Self {
        self.detail = Some(text.into());
        self
    }

    /// Makes the node clickable.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Sets the node width in px.
    pub fn width(mut self, px: f32) -> Self {
        self.width = node_width(px);
        self
    }
}

impl RenderOnce for EfFlowNode {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let colors = node_colors(self.state, ef);
        let running = self.state == FlowState::Running;
        let skipped = self.state == FlowState::Skipped;
        let clickable = self.on_click.is_some();

        let (hover, hovered) = motion::hover_state(self.id.clone(), window, cx);
        let t = motion::toward(
            self.id.clone(),
            clickable && hovered && !running,
            motion::dur::HOVER_COLOR,
            window,
            cx,
        );
        let fill = if running {
            colors.fill
        } else {
            motion::mix(colors.fill, ef.plate_hover, t)
        };
        let edge_top = ef.plate_edge_top;
        let edge_bottom = ef.plate_edge_bottom;

        let plate = div()
            .absolute()
            .inset_0()
            .when(skipped, |layer| layer.opacity(SKIPPED_OPACITY))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        shape::paint_plate(
                            window,
                            bounds,
                            shape::BUTTON_CUT,
                            fill,
                            edge_top,
                            edge_bottom,
                        );
                    },
                )
                .size_full(),
            );

        let code = div()
            .flex_none()
            .size(px(CODE_BLOCK))
            .flex()
            .items_center()
            .justify_center()
            .bg(ef.band)
            .child(ef_text(EfText::Counter, self.code, ef.yellow, cx));

        let text = v_flex()
            .flex_1()
            .min_w_0()
            .child(ef_text(EfText::Tab, self.label, colors.label, cx).truncate())
            .when_some(self.detail, |column, detail| {
                column.child(ef_text(EfText::RowSub, detail, colors.detail, cx).truncate())
            });

        let row = h_flex()
            .relative()
            .size_full()
            .px(px(NODE_PAD_X))
            .gap(px(NODE_GAP))
            .child(code)
            .child(text);

        let dot = colors.dot.map(|color| {
            let dot = div()
                .absolute()
                .top(px(DOT_INSET))
                .right(px(DOT_INSET))
                .size(px(DOT))
                .bg(color);
            if running {
                motion::flicker(dot, sub_id(&self.id, "run-dot"), RUN_BLINKS, 0, cx)
            } else {
                dot.into_any_element()
            }
        });

        let node = div()
            .id(self.id)
            .relative()
            .flex_none()
            .w(px(self.width))
            .h(px(NODE_H))
            .child(plate)
            .child(row)
            .when_some(dot, |node, dot| node.child(dot));

        match self.on_click {
            Some(handler) => node
                .cursor_pointer()
                .on_hover(move |h, _, cx| {
                    hover.update(cx, |value, cx| {
                        if *value != *h {
                            *value = *h;
                            cx.notify();
                        }
                    })
                })
                .on_click(move |event, window, cx| handler(event, window, cx)),
            None => node,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Heading {
    Right,
    Left,
    Down,
    Up,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Chevron {
    mid: (f32, f32),
    heading: Heading,
}

fn segment_heading(a: (f32, f32), b: (f32, f32)) -> Option<(Heading, f32)> {
    if !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
        return None;
    }
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    if dy.abs() <= AXIS_EPSILON && dx.abs() > AXIS_EPSILON {
        Some((
            if dx > 0.0 {
                Heading::Right
            } else {
                Heading::Left
            },
            dx.abs(),
        ))
    } else if dx.abs() <= AXIS_EPSILON && dy.abs() > AXIS_EPSILON {
        Some((if dy > 0.0 { Heading::Down } else { Heading::Up }, dy.abs()))
    } else {
        None
    }
}

fn chevrons(points: &[(f32, f32)]) -> Vec<Chevron> {
    points
        .windows(2)
        .filter_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let (heading, len) = segment_heading(a, b)?;
            let mid = ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
            let finite = mid.0.is_finite() && mid.1.is_finite();
            (finite && len > CHEVRON_MIN_SEGMENT).then_some(Chevron { mid, heading })
        })
        .collect()
}

fn chevron_triangle(chevron: Chevron) -> [(f32, f32); 3] {
    let (x, y) = chevron.mid;
    let along = CHEVRON_LEN * 0.5;
    let across = CHEVRON_SPAN * 0.5;
    match chevron.heading {
        Heading::Right => [
            (x - along, y - across),
            (x + along, y),
            (x - along, y + across),
        ],
        Heading::Left => [
            (x + along, y - across),
            (x - along, y),
            (x + along, y + across),
        ],
        Heading::Down => [
            (x - across, y - along),
            (x + across, y - along),
            (x, y + along),
        ],
        Heading::Up => [
            (x - across, y + along),
            (x + across, y + along),
            (x, y - along),
        ],
    }
}

fn link_origin(bounds: Bounds<Pixels>) -> Option<(f32, f32)> {
    let x: f32 = bounds.origin.x.into();
    let y: f32 = bounds.origin.y.into();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let finite = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
    (finite && w >= MIN_EXTENT && h >= MIN_EXTENT).then_some((x, y))
}

fn paint_chevrons(
    window: &mut Window,
    origin: (f32, f32),
    triangles: &[[(f32, f32); 3]],
    color: Hsla,
) {
    let at = |(x, y): (f32, f32)| {
        let (x, y) = (origin.0 + x, origin.1 + y);
        (x.is_finite() && y.is_finite()).then(|| point(px(x), px(y)))
    };
    let mut builder = PathBuilder::fill();
    let mut any = false;
    for &[a, b, c] in triangles {
        let (Some(a), Some(b), Some(c)) = (at(a), at(b), at(c)) else {
            continue;
        };
        builder.move_to(a);
        builder.line_to(b);
        builder.line_to(c);
        builder.close();
        any = true;
    }
    if !any {
        return;
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Orthogonal link drawn in the parent's coordinate space between absolute points.
#[derive(IntoElement)]
pub struct EfFlowLink {
    id: ElementId,
    points: Vec<(f32, f32)>,
    progress: f32,
    active: bool,
    chevrons: bool,
}

impl EfFlowLink {
    /// Creates a link through `points`, offsets from the parent's origin.
    pub fn new(id: impl Into<ElementId>, points: Vec<(f32, f32)>) -> Self {
        Self {
            id: id.into(),
            points,
            progress: 0.0,
            active: false,
            chevrons: false,
        }
    }

    /// Sets the filled fraction of the path shown while active.
    pub fn progress(mut self, fraction: f32) -> Self {
        self.progress = fraction;
        self
    }

    /// Shows the progress fill.
    pub fn active(mut self, b: bool) -> Self {
        self.active = b;
        self
    }

    /// Shows the direction chevrons.
    pub fn chevrons(mut self, b: bool) -> Self {
        self.chevrons = b;
        self
    }
}

impl RenderOnce for EfFlowLink {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let line = ef.ring_line;
        let arrow = ef.yellow_arrow;
        let bar = ef.yellow_bar;
        let active = self.active;
        let progress = self.progress;
        let triangles: Vec<[(f32, f32); 3]> = if self.chevrons {
            chevrons(&self.points)
                .into_iter()
                .map(chevron_triangle)
                .collect()
        } else {
            Vec::new()
        };
        let points = self.points;

        div().id(self.id).absolute().inset_0().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let Some(origin) = link_origin(bounds) else {
                        return;
                    };
                    let path: SmallVec<[Point<Pixels>; 8]> = points
                        .iter()
                        .map(|&(x, y)| point(px(origin.0 + x), px(origin.1 + y)))
                        .collect();
                    shape::paint_ortho_line(window, &path, LINK_WIDTH, line);
                    paint_chevrons(window, origin, &triangles, arrow);
                    if active {
                        shape::paint_ortho_progress(window, &path, LINK_WIDTH, progress, bar);
                    }
                },
            )
            .size_full(),
        )
    }
}

/// Lane on a blueprint grid with a ghost index number.
#[derive(IntoElement)]
pub struct EfFlowLane {
    index_text: SharedString,
    title: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl EfFlowLane {
    /// Creates a lane whose ghost number is `index_text`.
    pub fn new(index_text: impl Into<SharedString>) -> Self {
        Self {
            index_text: index_text.into(),
            title: None,
            children: Vec::new(),
        }
    }

    /// Sets the section title row.
    pub fn title(mut self, text: impl Into<SharedString>) -> Self {
        self.title = Some(text.into());
        self
    }
}

impl ParentElement for EfFlowLane {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EfFlowLane {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let minor = ef.grid_minor;
        let major = ef.grid_major;

        div()
            .relative()
            .overflow_hidden()
            .bg(ef.canvas)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        shape::paint_blueprint_grid(
                            window,
                            bounds,
                            LANE_GRID_MINOR,
                            LANE_GRID_MAJOR,
                            minor,
                            major,
                        );
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(LANE_GHOST_TOP))
                    .left(px(LANE_GHOST_LEFT))
                    .child(EfGhost::new(self.index_text)),
            )
            .when_some(self.title, |lane, title| {
                lane.child(
                    div()
                        .p(px(LANE_TITLE_PAD))
                        .child(EfSectionTitle::new(title)),
                )
            })
            .children(self.children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chevrons_only_on_segments_longer_than_48_px_at_their_midpoint() {
        let points = [
            (0.0, 0.0),
            (100.0, 0.0),
            (100.0, 48.0),
            (100.0, 120.0),
            (40.0, 120.0),
            (40.0, 20.0),
            (90.0, 70.0),
        ];
        let found = chevrons(&points);
        assert_eq!(
            found,
            vec![
                Chevron {
                    mid: (50.0, 0.0),
                    heading: Heading::Right
                },
                Chevron {
                    mid: (100.0, 84.0),
                    heading: Heading::Down
                },
                Chevron {
                    mid: (70.0, 120.0),
                    heading: Heading::Left
                },
                Chevron {
                    mid: (40.0, 70.0),
                    heading: Heading::Up
                },
            ]
        );
        assert!(chevrons(&[(0.0, 0.0), (48.0, 0.0)]).is_empty());
        assert_eq!(chevrons(&[(0.0, 0.0), (48.5, 0.0)]).len(), 1);
        assert!(chevrons(&[(0.0, 0.0)]).is_empty());
        assert!(chevrons(&[(f32::NAN, 0.0), (200.0, 0.0)]).is_empty());
        assert!(chevrons(&[(3.0e38, 0.0), (3.4e38, 0.0)]).is_empty());
    }

    #[test]
    fn link_options_are_off_until_set() {
        let link = EfFlowLink::new("link", vec![(0.0, 0.0), (100.0, 0.0)]);
        assert_eq!((link.progress, link.active, link.chevrons), (0.0, false, false));
        let link = link.progress(0.25).active(true).chevrons(true);
        assert_eq!((link.progress, link.active, link.chevrons), (0.25, true, true));
    }

    #[test]
    fn chevron_triangles_point_along_the_segment() {
        let at = |heading| {
            chevron_triangle(Chevron {
                mid: (50.0, 20.0),
                heading,
            })
        };
        assert_eq!(
            at(Heading::Right),
            [(47.5, 16.0), (52.5, 20.0), (47.5, 24.0)]
        );
        assert_eq!(
            at(Heading::Left),
            [(52.5, 16.0), (47.5, 20.0), (52.5, 24.0)]
        );
        assert_eq!(
            at(Heading::Down),
            [(46.0, 17.5), (54.0, 17.5), (50.0, 22.5)]
        );
        assert_eq!(at(Heading::Up), [(46.0, 22.5), (54.0, 22.5), (50.0, 17.5)]);
    }

    #[test]
    fn state_maps_to_documented_dot_color() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(node_colors(FlowState::Idle, ef).dot, Some(ef.tick));
            assert_eq!(node_colors(FlowState::Running, ef).dot, Some(ef.on_yellow));
            assert_eq!(node_colors(FlowState::Done, ef).dot, Some(ef.ok));
            assert_eq!(node_colors(FlowState::Failed, ef).dot, Some(ef.danger));
            assert_eq!(node_colors(FlowState::Skipped, ef).dot, None);
        }
    }

    #[test]
    fn state_maps_to_documented_plate_and_ink() {
        let ef = Ef::dark();
        let running = node_colors(FlowState::Running, ef);
        assert_eq!(
            (running.fill, running.label, running.detail),
            (ef.yellow, ef.on_yellow, ef.on_yellow)
        );
        let failed = node_colors(FlowState::Failed, ef);
        assert_eq!(
            (failed.fill, failed.label, failed.detail),
            (ef.plate, ef.plate_ink, ef.danger_deep)
        );
        for state in [FlowState::Idle, FlowState::Done, FlowState::Skipped] {
            let colors = node_colors(state, ef);
            assert_eq!(
                (colors.fill, colors.label, colors.detail),
                (ef.plate, ef.plate_ink, ef.plate_ink_secondary)
            );
        }
    }

    #[test]
    fn node_width_rejects_non_finite_and_negative() {
        assert_eq!(node_width(96.0), 96.0);
        assert_eq!(node_width(f32::NAN), NODE_W);
        assert_eq!(node_width(-5.0), 0.0);
    }
}
