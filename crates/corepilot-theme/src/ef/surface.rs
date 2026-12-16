//! `ef::surface` (see `design-system/API.md`): stages, panels, wells, row plates and the small
//! decorative surface pieces.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Bounds, BoxShadow, ClickEvent, ContentMask, Corners, Div, ElementId, Entity,
    Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};

use super::focus::focusable;
use super::motion::{self, dur};
use super::shape::{self, ROW_CUT};
use super::tokens::{Ef, EfTone};
use super::typo::{EfText, ef_text};
use crate::tokens::EndfieldTokens;
use crate::topo::{TopoStyle, TopographicBackdrop};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

const DISABLED_ALPHA: f32 = 0.502;

const GHOST_TOP: f32 = -28.0;
const GHOST_RIGHT: f32 = 16.0;
const FIELD_FLOOR: f32 = 0.46;
const STUDIO_FLOOR: f32 = 0.38;

const BAND_RADIUS: f32 = 2.0;
const BAR_W: f32 = 3.0;
const HERO_H: f32 = 88.0;

/// Background of a full-bleed chamber stage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StageKind {
    /// Canvas fill with a perspective dot floor in the lower 46 %.
    Field,
    /// Light cyclorama: blueprint grid above, stage floor with dot floor below.
    Studio,
    /// Canvas fill with a 24 / 96 px blueprint grid.
    Blueprint,
    /// Canvas fill with topographic isolines.
    Contour,
}

/// Full-bleed chamber background. `.ghost("NEXUS")` draws the Ghost word top-right, clipped.
#[derive(IntoElement)]
pub struct EfStage {
    kind: StageKind,
    ghost: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl EfStage {
    /// Stage with the `kind` backdrop.
    pub fn new(kind: StageKind) -> Self {
        Self {
            kind,
            ghost: None,
            children: Vec::new(),
        }
    }

    /// Ghost word drawn top-right behind the content.
    pub fn ghost(mut self, text: impl Into<SharedString>) -> Self {
        self.ghost = Some(text.into());
        self
    }
}

impl ParentElement for EfStage {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EfStage {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let kind = self.kind;
        let backdrop = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint_stage(window, bounds, kind, ef),
        )
        .absolute()
        .inset_0();
        let contour = (kind == StageKind::Contour).then(|| {
            TopographicBackdrop::new(TopoStyle {
                line_color: ef.ring_line,
                index_color: ef.ink_muted,
                highlight_color: ef.yellow_tint,
                highlight_band: None,
                show_grid_ticks: false,
                show_hatched_zone: false,
                ..TopoStyle::map_stage(EndfieldTokens::global(cx))
            })
        });
        let ghost = self
            .ghost
            .map(|text| EfGhost::new(text).placed(GHOST_TOP, GHOST_RIGHT));
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(backdrop)
            .children(contour)
            .children(ghost)
            .child(div().relative().size_full().children(self.children))
    }
}

/// Titled panel on the canvas.
#[derive(IntoElement)]
pub struct EfPanel {
    title: Option<SharedString>,
    code: Option<SharedString>,
    flush: bool,
    fill: bool,
    children: Vec<AnyElement>,
}

impl EfPanel {
    /// Empty `surface` panel without a title band.
    pub fn new() -> Self {
        Self {
            title: None,
            code: None,
            flush: false,
            fill: false,
            children: Vec::new(),
        }
    }

    /// Title shown in the dark title band.
    pub fn title(mut self, text: impl Into<SharedString>) -> Self {
        self.title = Some(text.into());
        self
    }

    /// Code shown at the right end of the title band.
    pub fn code(mut self, text: impl Into<SharedString>) -> Self {
        self.code = Some(text.into());
        self
    }

    /// Removes the body padding.
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// Takes the remaining height of a flex column; the body fills the panel below the band.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
}

impl Default for EfPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for EfPanel {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EfPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let code = self.code;
        let band = self.title.map(|title| {
            h_flex()
                .flex_none()
                .h(px(32.0))
                .px(px(12.0))
                .bg(ef.band)
                .child(div().flex_none().w(px(4.0)).h(px(16.0)).bg(ef.yellow_bar))
                .child(ef_text(EfText::Section, title, ef.yellow_bar, cx).ml(px(8.0)))
                .child(div().flex_1())
                .children(code.map(|code| ef_text(EfText::Label, code, ef.on_dark_secondary, cx)))
        });
        let pad = if self.flush { 0.0 } else { 16.0 };
        let body = v_flex().gap(px(12.0)).p(px(pad)).children(self.children);
        let root = v_flex().bg(ef.surface).children(band);
        if self.fill {
            root.flex_1().min_h_0().child(body.flex_1().min_h_0())
        } else {
            root.child(body)
        }
    }
}

/// Recessed well.
#[derive(IntoElement)]
pub struct EfWell {
    children: Vec<AnyElement>,
}

impl EfWell {
    /// Empty `well` block.
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
        }
    }
}

impl Default for EfWell {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for EfWell {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EfWell {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        div()
            .bg(ef.well)
            .p(px(12.0))
            .border_b(px(2.0))
            .border_color(ef.line_strong)
            .children(self.children)
    }
}

/// Row plate height.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlateSize {
    /// 50 px.
    Standard,
    /// 44 px.
    Compact,
    /// 56 px.
    Tall,
}

/// Row plate: a dark band. `.cluster(el)` appends a right-aligned control (repeatable, 8 px gaps).
/// `.nav(handler)` makes the whole plate clickable and a tab stop (`Enter` / `Space` call the same
/// handler) and adds the chevron. `.index(i)` staggers the
/// entrance. `.leading(el)` puts an element before the label. `.tone(EfTone)` shows the left bar
/// at rest in the tone colour.
#[derive(IntoElement)]
pub struct EfPlate {
    id: ElementId,
    label: SharedString,
    sub: Option<SharedString>,
    size: PlateSize,
    cluster: Vec<AnyElement>,
    nav: Option<ClickHandler>,
    index: Option<usize>,
    leading: Option<AnyElement>,
    tone: EfTone,
    disabled: bool,
    micro: Option<SharedString>,
}

impl EfPlate {
    /// Standard row plate keyed by `id` showing `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            sub: None,
            size: PlateSize::Standard,
            cluster: Vec::new(),
            nav: None,
            index: None,
            leading: None,
            tone: EfTone::Neutral,
            disabled: false,
            micro: None,
        }
    }

    /// Sublabel under the label.
    #[expect(
        clippy::should_implement_trait,
        reason = "a builder method of API.md: it takes the sublabel's text, not a right-hand side"
    )]
    pub fn sub(mut self, text: impl Into<SharedString>) -> Self {
        self.sub = Some(text.into());
        self
    }

    /// Plate height.
    pub fn size(mut self, size: PlateSize) -> Self {
        self.size = size;
        self
    }

    /// Appends a right-aligned control.
    pub fn cluster(mut self, el: impl IntoElement) -> Self {
        self.cluster.push(el.into_any_element());
        self
    }

    /// Makes the plate a navigation target with a trailing chevron; while enabled it is a tab stop
    /// and `Enter` / `Space` call `f` as a click does.
    pub fn nav(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.nav = Some(Rc::new(f));
        self
    }

    /// Cascade position of the entrance.
    pub fn index(mut self, i: usize) -> Self {
        self.index = Some(i);
        self
    }

    /// Element placed before the label.
    pub fn leading(mut self, el: impl IntoElement) -> Self {
        self.leading = Some(el.into_any_element());
        self
    }

    /// Resting colour of the left bar.
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }

    /// Dims the plate and removes its interaction.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }

    /// Micro tag at the top-left of the plate.
    pub fn micro(mut self, text: impl Into<SharedString>) -> Self {
        self.micro = Some(text.into());
        self
    }
}

impl RenderOnce for EfPlate {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let enabled = !self.disabled;
        let nav = self.nav;
        let is_nav = nav.is_some();
        let height = plate_height(self.size);

        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let (press, pressed) = motion::press_state(id.clone(), window, cx);
        let hovered = hovered && enabled;
        let pressed = pressed && enabled && is_nav;
        let t = motion::toward(id.clone(), hovered, dur::HOVER_COLOR, window, cx);
        let bar = bar_color(ef, self.tone, t);

        let label = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(10.0))
            .pb(px(8.0))
            .justify_center()
            .child(ef_text(EfText::RowLabel, self.label, ef.row_ink, cx).truncate())
            .children(self.sub.map(|sub| {
                ef_text(EfText::RowSub, sub, ef.row_ink_secondary, cx)
                    .mt(px(1.0))
                    .truncate()
            }));
        let cluster = self.cluster;
        let cluster = (!cluster.is_empty())
            .then(|| h_flex().flex_none().gap(px(8.0)).children(cluster));
        let row = h_flex()
            .relative()
            .size_full()
            .pl(px(18.0))
            .pr(px(12.0))
            .children(self.micro.map(|text| {
                div()
                    .absolute()
                    .left(px(18.0))
                    .top(px(4.0))
                    .child(EfMicroTag::new(text))
            }))
            .children(self.leading.map(|el| div().flex_none().mr(px(8.0)).child(el)))
            .child(label)
            .children(cluster)
            .children(is_nav.then(|| chevron(ef.row_ink)));

        let mut root = div()
            .id(id.clone())
            .relative()
            .w_full()
            .h(px(height))
            .flex_shrink_0()
            .bg(ef.row)
            .border_1()
            .border_color(ef.row_line)
            .rounded(px(BAND_RADIUS))
            .children((bar.a > 0.0).then(|| {
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(BAR_W))
                    .h_full()
                    .bg(bar)
            }))
            .children((t > 0.0).then(|| veil(ef.row_hover).opacity(t)))
            .child(row)
            .children(pressed.then(|| veil(ef.press_veil)));
        if enabled {
            root = root.on_hover(move |h, _, cx| set_flag(&hover, *h, cx));
            if let Some(nav) = nav.clone() {
                let press_down = press.clone();
                let press_up = press.clone();
                root = root
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        set_flag(&press_down, true, cx)
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, cx| set_flag(&press_up, false, cx))
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        set_flag(&press, false, cx)
                    })
                    .on_click(move |event, window, cx| nav(event, window, cx));
            }
        } else {
            root = root.opacity(DISABLED_ALPHA);
        }
        if let Some(nav) = nav {
            root = focusable(
                root,
                id.clone(),
                enabled,
                move |window, cx| nav(&ClickEvent::default(), window, cx),
                window,
                cx,
            );
        }

        match self.index {
            Some(i) => motion::enter_staggered(
                root,
                sub_id(&id, "enter"),
                i,
                (0.0, motion::ENTER_RISE),
                0,
                cx,
            ),
            None => root.into_any_element(),
        }
    }
}

/// Hero row plate with a big value; `.child(el)` adds content below the header.
#[derive(IntoElement)]
pub struct EfHeroPlate {
    id: ElementId,
    name: SharedString,
    value: Option<SharedString>,
    unit: Option<SharedString>,
    tag: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl EfHeroPlate {
    /// Hero plate keyed by `id` showing `name`.
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            value: None,
            unit: None,
            tag: None,
            children: Vec::new(),
        }
    }

    /// Big value on the right.
    pub fn value(mut self, text: impl Into<SharedString>) -> Self {
        self.value = Some(text.into());
        self
    }

    /// Unit after the value.
    pub fn unit(mut self, text: impl Into<SharedString>) -> Self {
        self.unit = Some(text.into());
        self
    }

    /// Micro tag above the name.
    pub fn tag(mut self, text: impl Into<SharedString>) -> Self {
        self.tag = Some(text.into());
        self
    }

    /// Appends an element to the row below the name.
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }
}

impl RenderOnce for EfHeroPlate {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let (face, edge_top, edge_bottom, shadow) =
            (ef.plate, ef.plate_edge_top, ef.plate_edge_bottom, ef.shadow);
        let backdrop = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                paint_cut_shadows(
                    window,
                    bounds,
                    &[
                        BoxShadow::new(px(0.0), px(6.0), shadow)
                            .blur_radius(px(10.0))
                            .spread_radius(px(-2.0)),
                        BoxShadow::new(px(0.0), px(1.5), shadow).blur_radius(px(2.0)),
                    ],
                );
                shape::paint_plate(window, bounds, ROW_CUT, face, edge_top, edge_bottom);
            },
        )
        .absolute()
        .inset_0();

        let children = self.children;
        let extra = (!children.is_empty()).then(|| h_flex().gap(px(8.0)).children(children));
        let left = v_flex()
            .flex_1()
            .min_w_0()
            .child(ef_text(EfText::ModuleTitle, self.name, ef.plate_ink, cx))
            .children(extra);
        let (value, unit) = (self.value, self.unit);
        let right = (value.is_some() || unit.is_some()).then(|| {
            div()
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.0))
                        .children(value.map(|v| ef_text(EfText::Numeral, v, ef.plate_ink, cx)))
                        .children(unit.map(|u| {
                            ef_text(EfText::NumeralUnit, u, ef.plate_ink_secondary, cx)
                        })),
                )
        });

        div()
            .id(self.id)
            .relative()
            .w_full()
            .h(px(HERO_H))
            .flex_shrink_0()
            .child(backdrop)
            .child(h_flex().relative().size_full().px(px(18.0)).child(left).children(right))
            .children(self.tag.map(|tag| {
                div()
                    .absolute()
                    .left(px(18.0))
                    .top(px(6.0))
                    .child(EfMicroTag::new(tag))
            }))
    }
}

/// Thin divider line (`line_soft`), horizontal by default; `.vertical()`; `.length(px)` fixes its long side.
#[derive(IntoElement)]
pub struct EfDivider {
    vertical: bool,
    length: Option<f32>,
}

impl EfDivider {
    /// Full-width horizontal hairline.
    pub fn new() -> Self {
        Self {
            vertical: false,
            length: None,
        }
    }

    /// Turns the hairline vertical (full height).
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// Fixes the long side to `px` instead of filling.
    pub fn length(mut self, px: f32) -> Self {
        self.length = extent(px);
        self
    }
}

impl Default for EfDivider {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for EfDivider {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let line = div().flex_shrink_0().bg(ef.line_soft);
        match (self.vertical, self.length) {
            (false, Some(length)) => line.h(px(1.0)).w(px(length)),
            (false, None) => line.h(px(1.0)).w_full(),
            (true, Some(length)) => line.w(px(1.0)).h(px(length)),
            (true, None) => line.w(px(1.0)).h_full(),
        }
    }
}

/// Hatched block (empty states, disabled wells).
#[derive(IntoElement)]
pub struct EfHatch {
    dark: bool,
    children: Vec<AnyElement>,
}

impl EfHatch {
    /// Light hatched block.
    pub fn new() -> Self {
        Self {
            dark: false,
            children: Vec::new(),
        }
    }

    /// Switches to the dark `control` fill with dark hatch.
    pub fn dark(mut self, b: bool) -> Self {
        self.dark = b;
        self
    }

    /// Appends a centered child.
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }
}

impl Default for EfHatch {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for EfHatch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let (face, hatch) = if self.dark {
            (ef.control, ef.hatch_dark)
        } else {
            (ef.surface_alt, ef.hatch_light)
        };
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(face)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| shape::paint_hatch(window, bounds, hatch),
                )
                .absolute()
                .inset_0(),
            )
            .children(self.children)
    }
}

/// 3 px tri-strip, `width` px wide.
#[derive(IntoElement)]
pub struct EfTriStrip {
    width: f32,
}

impl EfTriStrip {
    /// Tri-strip `width` px wide.
    pub fn new(width: f32) -> Self {
        Self {
            width: extent(width).unwrap_or(0.0),
        }
    }
}

impl RenderOnce for EfTriStrip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        div().flex_shrink_0().w(px(self.width)).h(px(3.0)).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| shape::paint_tri_strip(window, bounds, ef),
            )
            .size_full(),
        )
    }
}

/// Micro tag block + 44×7 hatch tail.
#[derive(IntoElement)]
pub struct EfMicroTag {
    text: SharedString,
}

impl EfMicroTag {
    /// Micro tag showing `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl RenderOnce for EfMicroTag {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let hatch = ef.hatch_dark;
        h_flex()
            .flex_none()
            .h(px(7.0))
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .px(px(4.0))
                    .bg(ef.band)
                    .child(ef_text(EfText::Micro, self.text, ef.on_dark, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(44.0))
                    .h_full()
                    .bg(ef.plate_pressed)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| shape::paint_hatch(window, bounds, hatch),
                        )
                        .size_full(),
                    ),
            )
    }
}

/// Absolute, clipped Ghost word.
#[derive(IntoElement)]
pub struct EfGhost {
    text: SharedString,
    place: Option<(f32, f32)>,
}

impl EfGhost {
    /// Ghost word showing `text` in uppercase.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            place: None,
        }
    }

    fn placed(mut self, top: f32, right: f32) -> Self {
        self.place = Some((top, right));
        self
    }
}

impl RenderOnce for EfGhost {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let word = ef_text(EfText::Ghost, self.text.to_uppercase(), ef.ink_ghost, cx)
            .absolute()
            .whitespace_nowrap();
        match self.place {
            Some((top, right)) => word.top(px(top)).right(px(right)),
            None => word,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn of(bounds: Bounds<Pixels>) -> Option<Self> {
        let area = Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            w: f32::from(bounds.size.width),
            h: f32::from(bounds.size.height),
        };
        let finite = area.x.is_finite()
            && area.y.is_finite()
            && area.w.is_finite()
            && area.h.is_finite();
        (finite && area.w >= 1.0 && area.h >= 1.0).then_some(area)
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

fn sub_id(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), SharedString::new_static(name))
}

fn set_flag(state: &Entity<bool>, value: bool, cx: &mut App) {
    state.update(cx, |flag, cx| {
        if *flag != value {
            *flag = value;
            cx.notify();
        }
    });
}

fn extent(value: f32) -> Option<f32> {
    (value.is_finite() && value >= 0.0).then_some(value)
}

const fn plate_height(size: PlateSize) -> f32 {
    match size {
        PlateSize::Standard => 50.0,
        PlateSize::Compact => 44.0,
        PlateSize::Tall => 56.0,
    }
}

/// Left bar of a row band at hover amount `t`: `yellow_line` at opacity `t` without a tone; with a
/// tone, the tone colour mixed toward `yellow_line` by `t` at full opacity.
fn bar_color(ef: &Ef, tone: EfTone, t: f32) -> Hsla {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let rest = match tone {
        EfTone::Neutral => return ef.yellow_line.opacity(t),
        EfTone::Ok => ef.ok,
        EfTone::Notice => ef.notice,
        EfTone::Danger => ef.danger,
    };
    motion::mix(rest, ef.yellow_line, t)
}

/// Absolute layer covering a row band, same corner radius, filled with `color`.
fn veil(color: Hsla) -> Div {
    div().absolute().inset_0().rounded(px(BAND_RADIUS)).bg(color)
}

fn split_floor(area: Area, floor: f32) -> (Area, Area) {
    let floor_h = (area.h * floor).round().clamp(0.0, area.h);
    let sky_h = area.h - floor_h;
    (
        Area { h: sky_h, ..area },
        Area {
            y: area.y + sky_h,
            h: floor_h,
            ..area
        },
    )
}

fn device_split(edge: f32, scale: f32) -> (f32, f32) {
    let pixel = (edge * scale).round();
    ((pixel - 0.5) / scale, (pixel + 0.5) / scale)
}

fn shadow_reach(shadow: &BoxShadow) -> f32 {
    let offset = f32::from(shadow.offset.x)
        .abs()
        .max(f32::from(shadow.offset.y).abs());
    offset + f32::from(shadow.spread_radius).max(0.0) + 3.0 * f32::from(shadow.blur_radius)
}

fn paint_cut_shadows(window: &mut Window, bounds: Bounds<Pixels>, shadows: &[BoxShadow]) {
    let Some(area) = Area::of(bounds) else {
        return;
    };
    let scale = window.scale_factor();
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let cut = ROW_CUT.min(area.w * 0.5).min(area.h * 0.5);
    let reach = shadows.iter().map(shadow_reach).fold(0.0_f32, f32::max);
    let (body_end, corner_start) = device_split(area.x + area.w - cut, scale);
    let x0 = area.x - reach;
    let y0 = area.y - reach;
    let y1 = area.y + area.h + reach;
    let corner_top = area.y + cut;
    for mask in [
        rect(x0, y0, body_end - x0, y1 - y0),
        rect(
            corner_start,
            corner_top,
            area.x + area.w + reach - corner_start,
            y1 - corner_top,
        ),
    ] {
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            window.paint_drop_shadows(bounds, Corners::default(), shadows)
        });
    }
}

fn paint_stage(window: &mut Window, bounds: Bounds<Pixels>, kind: StageKind, ef: &Ef) {
    let Some(area) = Area::of(bounds) else {
        return;
    };
    window.paint_quad(fill(bounds, ef.canvas));
    match kind {
        StageKind::Field => {
            let (_, floor) = split_floor(area, FIELD_FLOOR);
            shape::paint_dot_floor(
                window,
                rect(floor.x, floor.y, floor.w, floor.h),
                12,
                64.0,
                ef.ring_line,
            );
        }
        StageKind::Studio => {
            let (sky, floor) = split_floor(area, STUDIO_FLOOR);
            shape::paint_blueprint_grid(
                window,
                rect(sky.x, sky.y, sky.w, sky.h),
                48.0,
                192.0,
                ef.grid_minor,
                ef.grid_major,
            );
            if floor.h >= 1.0 {
                let floor_bounds = rect(floor.x, floor.y, floor.w, floor.h);
                window.paint_quad(fill(floor_bounds, ef.stage_floor));
                window.paint_quad(fill(rect(floor.x, floor.y, floor.w, 1.0), ef.line_soft));
                shape::paint_dot_floor(window, floor_bounds, 10, 72.0, ef.ring_line);
            }
        }
        StageKind::Blueprint => {
            shape::paint_blueprint_grid(window, bounds, 24.0, 96.0, ef.grid_minor, ef.grid_major);
        }
        StageKind::Contour => {}
    }
}

fn chevron(color: Hsla) -> impl IntoElement {
    div().flex_none().ml(px(10.0)).w(px(6.0)).h(px(10.0)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if let Some(path) = shape::play_path(bounds) {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plate_height_follows_size() {
        assert_eq!(plate_height(PlateSize::Standard), 50.0);
        assert_eq!(plate_height(PlateSize::Compact), 44.0);
        assert_eq!(plate_height(PlateSize::Tall), 56.0);
    }

    #[test]
    fn neutral_bar_is_yellow_line_at_the_hover_amount() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(bar_color(ef, EfTone::Neutral, 0.0).a, 0.0);
            assert_eq!(bar_color(ef, EfTone::Neutral, 1.0), ef.yellow_line);
            let half = bar_color(ef, EfTone::Neutral, 0.5);
            assert_eq!(half, ef.yellow_line.opacity(0.5));
            assert_eq!(bar_color(ef, EfTone::Neutral, f32::NAN).a, 0.0);
            assert_eq!(bar_color(ef, EfTone::Neutral, 7.0), ef.yellow_line);
        }
    }

    #[test]
    fn toned_bar_runs_from_tone_to_yellow_line_at_full_opacity() {
        for ef in [Ef::dark(), Ef::light()] {
            for (tone, rest) in [
                (EfTone::Ok, ef.ok),
                (EfTone::Notice, ef.notice),
                (EfTone::Danger, ef.danger),
            ] {
                assert_eq!(bar_color(ef, tone, 0.0), rest);
                assert_eq!(bar_color(ef, tone, 1.0), ef.yellow_line);
                assert_eq!(bar_color(ef, tone, 0.5), motion::mix(rest, ef.yellow_line, 0.5));
                assert_eq!(bar_color(ef, tone, 0.5).a, 1.0);
                assert_eq!(bar_color(ef, tone, f32::NAN), rest);
            }
        }
    }

    #[test]
    fn floor_split_rounds_and_covers_the_stage() {
        let area = Area {
            x: 0.0,
            y: 40.0,
            w: 300.0,
            h: 100.0,
        };
        let (sky, floor) = split_floor(area, STUDIO_FLOOR);
        assert_eq!((sky.y, sky.h), (40.0, 62.0));
        assert_eq!((floor.y, floor.h), (102.0, 38.0));
        let (sky, floor) = split_floor(area, FIELD_FLOOR);
        assert_eq!(sky.h + floor.h, 100.0);
        assert_eq!(floor.h, 46.0);
    }

    #[test]
    fn device_split_meets_on_one_pixel_edge() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let (end, start) = device_split(123.3, scale);
            assert_eq!((end * scale).ceil(), (start * scale).floor());
        }
    }

    #[test]
    fn area_skips_non_finite_and_sub_pixel_bounds() {
        assert_eq!(
            Area::of(rect(4.0, 8.0, 120.0, 50.0)),
            Some(Area {
                x: 4.0,
                y: 8.0,
                w: 120.0,
                h: 50.0,
            })
        );
        assert_eq!(Area::of(rect(0.0, 0.0, 1.0, 1.0)).map(|a| (a.w, a.h)), Some((1.0, 1.0)));
        assert_eq!(Area::of(rect(0.0, 0.0, 0.5, 50.0)), None);
        assert_eq!(Area::of(rect(0.0, 0.0, 120.0, 0.0)), None);
        assert_eq!(Area::of(rect(0.0, 0.0, -10.0, 50.0)), None);
        assert_eq!(Area::of(rect(f32::NAN, 0.0, 120.0, 50.0)), None);
        assert_eq!(Area::of(rect(0.0, f32::INFINITY, 120.0, 50.0)), None);
        assert_eq!(Area::of(rect(0.0, 0.0, f32::NAN, 50.0)), None);
    }

    #[test]
    fn shadow_reach_covers_offset_spread_and_blur() {
        let color = Ef::dark().shadow;
        let contact = BoxShadow::new(px(0.0), px(1.5), color).blur_radius(px(2.0));
        assert_eq!(shadow_reach(&contact), 7.5);
        let lift = BoxShadow::new(px(0.0), px(6.0), color)
            .blur_radius(px(10.0))
            .spread_radius(px(-2.0));
        assert_eq!(shadow_reach(&lift), 36.0);
    }

    #[test]
    fn extent_rejects_negative_and_non_finite() {
        assert_eq!(extent(12.0), Some(12.0));
        assert_eq!(extent(0.0), Some(0.0));
        assert_eq!(extent(-1.0), None);
        assert_eq!(extent(f32::NAN), None);
        assert_eq!(extent(f32::INFINITY), None);
    }
}
