//! `ef::data` (see `design-system/API.md`): stats, numerals, chips, badges, progress, data bands,
//! table pieces, callouts, empty state and key/value rows.

use std::f32::consts::SQRT_2;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, Entity, Hsla, InteractiveElement,
    IntoElement, ParentElement, Path, PathBuilder, Pixels, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, px, relative, size,
};

use super::focus::{self, FocusMark};
use super::motion::{self, dur};
use super::shape::{self, Cut};
use super::surface::EfHatch;
use super::tokens::{Ef, EfHue, EfTone};
use super::typo::{EfText, EfTextExt, ef_text};
use crate::icons::{EndfieldIcon, endfield_icon};

type ClickFn = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type SortFn = Rc<dyn Fn(usize, &mut Window, &mut App) + 'static>;

const ALL_CORNERS: Cut = Cut {
    tl: true,
    tr: true,
    br: true,
    bl: true,
};
const SWEEP_MS: u64 = 1200;
const SWEEP_WIDTH: f32 = 0.3;

fn sub_id(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), SharedString::new_static(name))
}

fn track_hover(el: Stateful<Div>, hover: Entity<bool>) -> Stateful<Div> {
    el.on_hover(move |hovered, _, cx| {
        hover.update(cx, |value, cx| {
            if *value != *hovered {
                *value = *hovered;
                cx.notify();
            }
        });
    })
}

/// The click event `Enter` / `Space` hands the click handler of a focused chip, badge, band or
/// row: a keyboard click, which reads as a standard (not secondary) click with a count of 1.
fn key_click() -> ClickEvent {
    ClickEvent::default()
}

type SharedClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Makes `el` clickable with `handler` and the tab stop kept for `id`: a pointer cursor, the click
/// handler, and `Enter` / `Space` (key down, while focused) calling the same handler with
/// [`key_click`]; its focus mark is placed as `mark` says. Call it after styling `el`, so the
/// focus mark takes its shape.
fn clickable(
    el: Stateful<Div>,
    id: ElementId,
    handler: ClickFn,
    mark: FocusMark,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let handler: SharedClick = Rc::from(handler);
    let on_key = Rc::clone(&handler);
    let el = el
        .cursor_pointer()
        .on_click(move |event, window, cx| handler(event, window, cx));
    focus::focusable_with(
        el,
        id,
        true,
        mark,
        move |window, cx| on_key(&key_click(), window, cx),
        window,
        cx,
    )
}

fn on_right_click(el: Stateful<Div>, handler: ClickFn) -> Stateful<Div> {
    el.on_aux_click(move |event, window, cx| {
        if event.is_right_click() {
            handler(event, window, cx);
        }
    })
}

fn unit_fraction(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn positive_or(value: Option<f32>, default: f32) -> f32 {
    value.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(default)
}

fn paintable(bounds: Bounds<Pixels>) -> bool {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0
}

fn tone_ink(ef: &Ef, tone: EfTone) -> Hsla {
    match tone {
        EfTone::Neutral => ef.ink,
        other => ef.tone(other),
    }
}

fn progress_fill(ef: &Ef, tone: EfTone) -> Hsla {
    match tone {
        EfTone::Danger => ef.danger,
        EfTone::Notice => ef.notice,
        EfTone::Neutral | EfTone::Ok => ef.yellow_bar,
    }
}

fn parse_number(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
}

fn decimals_of(text: &str) -> usize {
    text.trim().split_once('.').map_or(0, |(_, fraction)| {
        fraction.chars().take_while(char::is_ascii_digit).count()
    })
}

fn format_like(value: f32, template: &str) -> String {
    let text = format!("{:.*}", decimals_of(template), value);
    match text.strip_prefix('-') {
        Some(magnitude) if magnitude.chars().all(|c| c == '0' || c == '.') => magnitude.to_owned(),
        _ => text,
    }
}

fn glide_text(
    id: Option<ElementId>,
    text: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> SharedString {
    match (id, parse_number(&text)) {
        (Some(id), Some(target)) => {
            SharedString::from(format_like(motion::glide(id, target, window, cx), &text))
        }
        _ => text,
    }
}

fn grow_bar(grow: f32, color: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .w_full()
        .top(relative(0.5 - grow * 0.5))
        .h(relative(grow))
        .bg(color)
}

fn diamond(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let half = w.min(h) * SQRT_2 * 0.5;
            let cx = f32::from(bounds.origin.x) + w * 0.5;
            let cy = f32::from(bounds.origin.y) + h * 0.5;
            let square = Bounds::new(
                point(px(cx - half), px(cy - half)),
                size(px(half * 2.0), px(half * 2.0)),
            );
            shape::paint_chamfer(window, square, half, ALL_CORNERS, color);
        },
    )
    .absolute()
    .inset_0()
}

/// Labelled stat: a 3 px bar, a `Label` caption, then value, unit and an optional gain chip.
#[derive(IntoElement)]
pub struct EfStat {
    label: SharedString,
    value: SharedString,
    unit: Option<SharedString>,
    tone: EfTone,
    delta: Option<SharedString>,
    glide: Option<ElementId>,
    caption: Option<SharedString>,
}

impl EfStat {
    /// Creates a stat from its caption and value text.
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            unit: None,
            tone: EfTone::Neutral,
            delta: None,
            glide: None,
            caption: None,
        }
    }

    /// Unit shown 4 px after the value.
    pub fn unit(mut self, text: impl Into<SharedString>) -> Self {
        self.unit = Some(text.into());
        self
    }

    /// Tone that recolors the value and the bar.
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }

    /// Delta text shown as a `Gain` chip 8 px after the value.
    pub fn delta(mut self, text: impl Into<SharedString>) -> Self {
        self.delta = Some(text.into());
        self
    }

    /// Glides numeric values under `id`, keeping the input's decimal count.
    pub fn glide(mut self, id: impl Into<ElementId>) -> Self {
        self.glide = Some(id.into());
        self
    }

    /// One `Label` line in `ink_muted` 2 px under the value.
    pub fn caption(mut self, text: impl Into<SharedString>) -> Self {
        self.caption = Some(text.into());
        self
    }
}

impl RenderOnce for EfStat {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let accent = tone_ink(ef, self.tone);
        let shown = glide_text(self.glide, self.value, window, cx);
        let value_row = div()
            .flex()
            .items_baseline()
            .child(ef_text(EfText::StatValue, shown, accent, cx))
            .when_some(self.unit, |row, unit| {
                row.child(ef_text(EfText::StatUnit, unit, ef.ink_secondary, cx).ml(px(4.0)))
            })
            .when_some(self.delta, |row, delta| {
                row.child(div().ml(px(8.0)).child(EfChip::new(
                    ElementId::Name(SharedString::new_static("ef-stat-delta")),
                    delta,
                    ChipKind::Gain,
                )))
            });
        let value_block = match self.caption {
            Some(caption) => v_flex()
                .child(value_row)
                .child(ef_text(EfText::Label, caption, ef.ink_muted, cx).mt(px(2.0)))
                .into_any_element(),
            None => value_row.into_any_element(),
        };
        div()
            .flex()
            .child(div().w(px(3.0)).flex_shrink_0().bg(accent))
            .child(
                v_flex()
                    .ml(px(10.0))
                    .gap(px(4.0))
                    .child(ef_text(EfText::Label, self.label, ef.ink_secondary, cx))
                    .child(value_block),
            )
    }
}

/// Hero numeral with an optional caption, unit and 56×3 yellow underline.
#[derive(IntoElement)]
pub struct EfNumeral {
    value: SharedString,
    unit: Option<SharedString>,
    label: Option<SharedString>,
    underline: bool,
    tone: EfTone,
}

impl EfNumeral {
    /// Creates a numeral from its value text.
    pub fn new(value_text: impl Into<SharedString>) -> Self {
        Self {
            value: value_text.into(),
            unit: None,
            label: None,
            underline: false,
            tone: EfTone::Neutral,
        }
    }

    /// Unit on the numeral baseline.
    pub fn unit(mut self, text: impl Into<SharedString>) -> Self {
        self.unit = Some(text.into());
        self
    }

    /// Caption above the numeral.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = Some(text.into());
        self
    }

    /// Shows the 56×3 yellow underline 8 px below the numeral.
    pub fn underline(mut self, b: bool) -> Self {
        self.underline = b;
        self
    }

    /// Tone that recolors the value.
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }
}

impl RenderOnce for EfNumeral {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let unit_ink = if ef.dark { ef.yellow } else { ef.ink_secondary };
        let has_label = self.label.is_some();
        let value_row = div()
            .flex()
            .items_baseline()
            .when(has_label, |row| row.mt(px(6.0)))
            .child(ef_text(
                EfText::Numeral,
                self.value,
                tone_ink(ef, self.tone),
                cx,
            ))
            .when_some(self.unit, |row, unit| {
                row.child(ef_text(EfText::NumeralUnit, unit, unit_ink, cx).ml(px(4.0)))
            });
        v_flex()
            .items_start()
            .when_some(self.label, |col, label| {
                col.child(ef_text(EfText::Label, label, ef.ink_secondary, cx))
            })
            .child(value_row)
            .when(self.underline, |col| {
                col.child(div().mt(px(8.0)).w(px(56.0)).h(px(3.0)).bg(ef.yellow))
            })
    }
}

/// Square name/value tag pair for static attributes.
#[derive(IntoElement)]
pub struct EfTagPair {
    key: SharedString,
    value: SharedString,
    emphasis: bool,
}

impl EfTagPair {
    /// Creates a tag pair from its key and value text.
    pub fn new(key: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            emphasis: false,
        }
    }

    /// Fills the value block yellow with `on_yellow` text.
    pub fn emphasis(mut self, b: bool) -> Self {
        self.emphasis = b;
        self
    }
}

impl RenderOnce for EfTagPair {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let (value_fill, value_ink) = if self.emphasis {
            (ef.yellow, ef.on_yellow)
        } else {
            (ef.surface_alt, ef.ink)
        };
        h_flex()
            .flex_shrink_0()
            .h(px(22.0))
            .child(
                h_flex()
                    .h_full()
                    .px(px(8.0))
                    .bg(ef.band)
                    .child(ef_text(EfText::Chip, self.key, ef.on_dark, cx)),
            )
            .child(
                h_flex()
                    .h_full()
                    .px(px(8.0))
                    .bg(value_fill)
                    .child(ef_text(EfText::Counter, self.value, value_ink, cx)),
            )
    }
}

/// Visual kind of an `EfChip`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChipKind {
    /// Outlined filter pill; selected fills with `ink`.
    Filter,
    /// Icon and tabular value on `chip_fill`.
    Resource,
    /// Tone dot followed by a label.
    Status,
    /// `nature` gain pill with `on_yellow` text.
    Gain,
    /// Square `band` code block.
    Code,
}

/// Small 20 px chip.
#[derive(IntoElement)]
pub struct EfChip {
    id: ElementId,
    label: SharedString,
    kind: ChipKind,
    icon: Option<EndfieldIcon>,
    selected: bool,
    tone: EfTone,
    on_click: Option<ClickFn>,
    dark: bool,
}

/// Palette an `EfChip` or `EfCallout` draws with: `Ef::dark()` when pinned, the active one
/// otherwise.
fn pinned_palette(pinned: bool, active: &'static Ef) -> &'static Ef {
    if pinned { Ef::dark() } else { active }
}

/// Fill, ring and label ink of a chip; `hover_t` is the `Filter` hover amount (0..=1).
fn chip_colors(
    ef: &Ef,
    kind: ChipKind,
    selected: bool,
    hover_t: f32,
) -> (Option<Hsla>, Option<Hsla>, Hsla) {
    match kind {
        ChipKind::Filter if selected => (Some(ef.ink), Some(ef.ink), ef.canvas),
        ChipKind::Filter => (None, Some(ef.line), motion::mix(ef.ink_secondary, ef.ink, hover_t)),
        ChipKind::Resource => (Some(ef.chip_fill), None, ef.on_dark),
        ChipKind::Status => (None, None, ef.ink_body),
        ChipKind::Gain => (Some(ef.nature), None, ef.on_yellow),
        ChipKind::Code => (Some(ef.band), None, ef.on_dark),
    }
}

impl EfChip {
    /// Creates a chip of `kind` showing `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ChipKind) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            icon: None,
            selected: false,
            tone: EfTone::Neutral,
            on_click: None,
            dark: false,
        }
    }

    /// 12 px icon before the label.
    pub fn icon(mut self, icon: EndfieldIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Selected state (`Filter` fills with `ink`).
    pub fn selected(mut self, b: bool) -> Self {
        self.selected = b;
        self
    }

    /// Tone of the `Status` dot.
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }

    /// Makes the chip clickable and a tab stop (`Enter` / `Space` call `f` as a click does).
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Takes every colour (fill, ring, dot, label, hover) from `Ef::dark()` instead of the
    /// active mode (for dark-only surfaces).
    pub fn dark(mut self, pinned: bool) -> Self {
        self.dark = pinned;
        self
    }
}

impl RenderOnce for EfChip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = pinned_palette(self.dark, Ef::of(cx));
        let id = self.id;
        let hover = (self.kind == ChipKind::Filter && self.on_click.is_some()).then(|| {
            let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
            let t = motion::toward(sub_id(&id, "hover-t"), hovered, dur::HOVER_COLOR, window, cx);
            (hover, t)
        });
        let t = hover.as_ref().map_or(0.0, |(_, t)| *t);
        let (fill, border, ink) = chip_colors(ef, self.kind, self.selected, t);
        let body = h_flex()
            .flex_shrink_0()
            .h(px(20.0))
            .px(px(9.0))
            .when(self.kind != ChipKind::Code, |chip| chip.rounded_full())
            .when_some(fill, |chip, fill| chip.bg(fill))
            .when_some(border, |chip, border| chip.border_1().border_color(border))
            .when(self.kind == ChipKind::Status, |chip| {
                chip.child(
                    div()
                        .flex_shrink_0()
                        .size(px(6.0))
                        .mr(px(6.0))
                        .bg(ef.tone(self.tone)),
                )
            })
            .when_some(self.icon, |chip, icon| {
                chip.child(div().flex_shrink_0().mr(px(4.0)).child(endfield_icon(icon, 12.0, ink)))
            })
            .child(ef_text(EfText::Chip, self.label, ink, cx));
        let Some(handler) = self.on_click else {
            return body.into_any_element();
        };
        let chip = match hover {
            Some((state, _)) => track_hover(body.id(id.clone()), state),
            None => body.id(id.clone()),
        };
        clickable(chip, id, handler, FocusMark::Outside, window, cx).into_any_element()
    }
}

/// Visual kind of an `EfBadge`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BadgeKind {
    /// 16 px `notice` square with a count.
    Count,
    /// 6 px `notice` square rotated 45°.
    Dot,
    /// 14 px `yellow` tag reading `NEW` (or the label).
    New,
}

/// Badge; `.label(text)` replaces "NEW" for `BadgeKind::New`.
#[derive(IntoElement)]
pub struct EfBadge {
    kind: BadgeKind,
    count: usize,
    label: Option<SharedString>,
    on_click: Option<ClickFn>,
}

impl EfBadge {
    /// Creates a badge of `kind`.
    pub fn new(kind: BadgeKind) -> Self {
        Self {
            kind,
            count: 0,
            label: None,
            on_click: None,
        }
    }

    /// Count shown by `BadgeKind::Count`.
    pub fn count(mut self, n: usize) -> Self {
        self.count = n;
        self
    }

    /// Text that replaces "NEW" for `BadgeKind::New`.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = Some(text.into());
        self
    }

    /// Makes the badge clickable (hover shows the `hover_veil` overlay) and a tab stop (`Enter` /
    /// `Space` call `f` as a click does).
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for EfBadge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.on_click.as_ref().map(|_| {
            ElementId::Name(SharedString::from(format!(
                "ef-badge-{:?}-{}-{}",
                self.kind,
                self.count,
                self.label.as_deref().unwrap_or_default()
            )))
        });
        let body = match self.kind {
            BadgeKind::Count => h_flex()
                .justify_center()
                .h(px(16.0))
                .min_w(px(16.0))
                .px(px(4.0))
                .bg(ef.notice)
                .child(ef_text(EfText::Chip, self.count.to_string(), ef.on_yellow, cx)),
            BadgeKind::Dot => div().size(px(6.0)).child(diamond(ef.notice)),
            BadgeKind::New => h_flex().h(px(14.0)).px(px(5.0)).bg(ef.yellow).child(ef_text(
                EfText::Chip,
                self.label.unwrap_or(SharedString::new_static("NEW")),
                ef.on_yellow,
                cx,
            )),
        }
        .relative()
        .flex_shrink_0();
        let (Some(id), Some(handler)) = (id, self.on_click) else {
            return body.into_any_element();
        };
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let t = motion::toward(sub_id(&id, "hover-t"), hovered, dur::HOVER_COLOR, window, cx);
        let veil = match self.kind {
            BadgeKind::Dot => div().child(diamond(ef.hover_veil)),
            BadgeKind::Count | BadgeKind::New => div().bg(ef.hover_veil),
        }
        .absolute()
        .inset_0()
        .opacity(t);
        let badge = body.when(t > 0.0, |badge| badge.child(veil)).id(id.clone());
        let badge = track_hover(badge, hover);
        clickable(badge, id, handler, FocusMark::Outside, window, cx).into_any_element()
    }
}

/// Visual kind of an `EfProgress`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProgressKind {
    /// Continuous track and fill.
    Bar,
    /// That many 8 px cells.
    Segmented(usize),
    /// Travelling block, mounted only while work runs.
    Indeterminate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Segment {
    Unlit,
    Lit,
    Warn,
    Danger,
}

fn lit_cells(fraction: f32, cells: usize) -> usize {
    ((unit_fraction(fraction) * cells as f32).round() as usize).min(cells)
}

fn threshold_cell(at: f32, cells: usize) -> Option<usize> {
    if !at.is_finite() || cells == 0 {
        return None;
    }
    let first = (at.clamp(0.0, 1.0) * cells as f32 + 1e-4).floor() as usize;
    Some(first.min(cells - 1))
}

fn segment_paint(
    index: usize,
    cells: usize,
    fraction: f32,
    warn_at: Option<f32>,
    danger_at: Option<f32>,
) -> Segment {
    if index >= lit_cells(fraction, cells) {
        return Segment::Unlit;
    }
    let reached = |at: Option<f32>| {
        at.and_then(|at| threshold_cell(at, cells))
            .is_some_and(|first| index >= first)
    };
    if reached(danger_at) {
        Segment::Danger
    } else if reached(warn_at) {
        Segment::Warn
    } else {
        Segment::Lit
    }
}

fn bar_reached(fraction: f32, at: Option<f32>) -> bool {
    at.is_some_and(|at| at.is_finite() && unit_fraction(fraction) >= at.clamp(0.0, 1.0))
}

fn bar_fill(
    ef: &Ef,
    tone: EfTone,
    fraction: f32,
    warn_at: Option<f32>,
    danger_at: Option<f32>,
) -> Hsla {
    if bar_reached(fraction, danger_at) {
        ef.danger
    } else if bar_reached(fraction, warn_at) {
        ef.notice
    } else {
        progress_fill(ef, tone)
    }
}

fn sweep_left(progress: f32) -> f32 {
    -SWEEP_WIDTH + (1.0 + SWEEP_WIDTH) * unit_fraction(progress)
}

fn sweep_position(id: &ElementId, window: &mut Window, cx: &mut App) -> f32 {
    // The sweep stands still, centred, with motion off and in a window that is not in front:
    // it is the only loop a page can leave running behind a game.
    if !motion::motion_on(cx) || !window.is_window_active() {
        return (1.0 - SWEEP_WIDTH) * 0.5;
    }
    let laps = window.use_keyed_state(sub_id(id, "loop-n"), cx, |_, _| 0_u64);
    let lap = *laps.read(cx);
    let total = SWEEP_MS as f32 / 1000.0;
    let seconds = motion::clock(sub_id(id, "loop"), lap, SWEEP_MS, window, cx);
    if seconds + 1e-4 >= total {
        laps.update(cx, |value, _| *value = value.wrapping_add(1));
        window.request_animation_frame();
    }
    sweep_left(seconds / total)
}

/// Progress indicator: bar, segmented cells, or indeterminate sweep.
#[derive(IntoElement)]
pub struct EfProgress {
    id: ElementId,
    fraction: f32,
    kind: ProgressKind,
    tone: EfTone,
    warn_at: Option<f32>,
    danger_at: Option<f32>,
    height: Option<f32>,
}

impl EfProgress {
    /// Creates a progress indicator at `fraction` (0..=1).
    pub fn new(id: impl Into<ElementId>, fraction: f32, kind: ProgressKind) -> Self {
        Self {
            id: id.into(),
            fraction,
            kind,
            tone: EfTone::Neutral,
            warn_at: None,
            danger_at: None,
            height: None,
        }
    }

    /// Tone of the fill (`Notice` or `Danger` recolor it).
    pub fn tone(mut self, t: EfTone) -> Self {
        self.tone = t;
        self
    }

    /// Fraction from which lit segments (or the bar fill) turn `notice`.
    pub fn warn_at(mut self, fraction: f32) -> Self {
        self.warn_at = Some(fraction);
        self
    }

    /// Fraction from which lit segments (or the bar fill) turn `danger`.
    pub fn danger_at(mut self, fraction: f32) -> Self {
        self.danger_at = Some(fraction);
        self
    }

    /// Track height in px.
    pub fn height(mut self, px: f32) -> Self {
        self.height = Some(px);
        self
    }
}

impl RenderOnce for EfProgress {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let fill = progress_fill(ef, self.tone);
        let track = ef.surface_muted;
        match self.kind {
            ProgressKind::Bar => {
                let target = unit_fraction(self.fraction);
                let shown = unit_fraction(motion::glide(sub_id(&self.id, "bar"), target, window, cx));
                let fill = bar_fill(ef, self.tone, self.fraction, self.warn_at, self.danger_at);
                div()
                    .relative()
                    .w_full()
                    .h(px(positive_or(self.height, 6.0)))
                    .bg(track)
                    .child(div().absolute().left_0().top_0().h_full().w(relative(shown)).bg(fill))
            }
            ProgressKind::Segmented(cells) => {
                let height = positive_or(self.height, 10.0);
                h_flex().gap(px(2.0)).children((0..cells).map(|index| {
                    let color = match segment_paint(
                        index,
                        cells,
                        self.fraction,
                        self.warn_at,
                        self.danger_at,
                    ) {
                        Segment::Unlit => track,
                        Segment::Lit => fill,
                        Segment::Warn => ef.notice,
                        Segment::Danger => ef.danger,
                    };
                    div().flex_shrink_0().w(px(8.0)).h(px(height)).bg(color)
                }))
            }
            ProgressKind::Indeterminate => {
                let left = sweep_position(&self.id, window, cx);
                div()
                    .relative()
                    .w_full()
                    .h(px(positive_or(self.height, 6.0)))
                    .overflow_hidden()
                    .bg(track)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .h_full()
                            .left(relative(left))
                            .w(relative(SWEEP_WIDTH))
                            .bg(fill),
                    )
            }
        }
    }
}

/// Dark 40 px telemetry/list band with category bar, name, sparkline and values.
#[derive(IntoElement)]
pub struct EfDataBand {
    id: ElementId,
    name: SharedString,
    hue: Option<EfHue>,
    bar: Option<Hsla>,
    status: EfTone,
    value: Option<SharedString>,
    secondary: Option<SharedString>,
    trailing: Option<AnyElement>,
    spark: Option<AnyElement>,
    meter: Option<f32>,
    selected: bool,
    on_click: Option<ClickFn>,
    on_secondary_click: Option<ClickFn>,
    index: Option<usize>,
}

impl EfDataBand {
    /// Creates a band showing `name`.
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            hue: None,
            bar: None,
            status: EfTone::Neutral,
            value: None,
            secondary: None,
            trailing: None,
            spark: None,
            meter: None,
            selected: false,
            on_click: None,
            on_secondary_click: None,
            index: None,
        }
    }

    /// Hardware identity hue of the 4 px category bar.
    pub fn hue(mut self, hue: EfHue) -> Self {
        self.hue = Some(hue);
        self
    }

    /// Overrides the category bar color.
    pub fn bar(mut self, color: Hsla) -> Self {
        self.bar = Some(color);
        self
    }

    /// Tone of the 6 px status dot (none for `Neutral`).
    pub fn status(mut self, t: EfTone) -> Self {
        self.status = t;
        self
    }

    /// Main right-aligned value.
    pub fn value(mut self, text: impl Into<SharedString>) -> Self {
        self.value = Some(text.into());
        self
    }

    /// Secondary caption before the value.
    pub fn secondary(mut self, text: impl Into<SharedString>) -> Self {
        self.secondary = Some(text.into());
        self
    }

    /// Element after the value.
    pub fn trailing(mut self, el: impl IntoElement) -> Self {
        self.trailing = Some(el.into_any_element());
        self
    }

    /// Inline sparkline in a fixed 120×24 slot.
    pub fn spark(mut self, el: impl IntoElement) -> Self {
        self.spark = Some(el.into_any_element());
        self
    }

    /// 2 px `yellow_bar` meter along the bottom edge (0..=1).
    pub fn meter(mut self, fraction: f32) -> Self {
        self.meter = Some(fraction);
        self
    }

    /// Selected state (yellow bar, `band_selected` fill).
    pub fn selected(mut self, b: bool) -> Self {
        self.selected = b;
        self
    }

    /// Makes the band clickable and a tab stop (`Enter` / `Space` call `f` as a click does). The
    /// bands of a list sit 2 px apart, so the focus mark lies on the band's own edge
    /// ([`FocusMark::Inside`]).
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Right-click handler.
    pub fn on_secondary_click(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_secondary_click = Some(Box::new(f));
        self
    }

    /// List position used to stagger the entrance.
    pub fn index(mut self, i: usize) -> Self {
        self.index = Some(i);
        self
    }
}

impl RenderOnce for EfDataBand {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let t = motion::toward(sub_id(&id, "hover-t"), hovered, dur::HOVER_COLOR, window, cx);
        let grow = motion::toward(sub_id(&id, "select-bar"), self.selected, dur::SELECT_BAR, window, cx);
        let meter = self.meter.map(|fraction| {
            unit_fraction(motion::glide(sub_id(&id, "meter"), unit_fraction(fraction), window, cx))
        });
        let fill = if self.selected {
            ef.band_selected
        } else {
            motion::mix(ef.band, ef.band_selected, t)
        };
        let category = self.bar.or(self.hue.map(|hue| ef.hue(hue)));
        let has_dot = self.status != EfTone::Neutral;
        let bar = div()
            .relative()
            .flex_shrink_0()
            .w(px(4.0))
            .h_full()
            .when_some(category, |bar, color| bar.bg(color))
            .when(grow > 0.0, |bar| bar.child(grow_bar(grow, ef.yellow)));
        let row = h_flex()
            .relative()
            .w_full()
            .h(px(40.0))
            .mb(px(2.0))
            .pr(px(12.0))
            .bg(fill)
            .child(bar)
            .when(has_dot, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .ml(px(10.0))
                        .size(px(6.0))
                        .bg(ef.tone(self.status)),
                )
            })
            .child(
                ef_text(EfText::Tab, self.name, ef.on_dark, cx)
                    .ml(px(if has_dot { 8.0 } else { 10.0 }))
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .when_some(self.spark, |row, spark| {
                row.child(div().flex_shrink_0().ml(px(12.0)).w(px(120.0)).h(px(24.0)).child(spark))
            })
            .when_some(self.secondary, |row, text| {
                row.child(
                    ef_text(EfText::Caption, text, ef.on_dark_secondary, cx)
                        .flex_shrink_0()
                        .ml(px(12.0))
                        .text_right(),
                )
            })
            .when_some(self.value, |row, text| {
                row.child(
                    ef_text(EfText::StatValue, text, ef.on_dark, cx)
                        .flex_shrink_0()
                        .ml(px(12.0))
                        .min_w(px(72.0))
                        .text_right(),
                )
            })
            .when_some(self.trailing, |row, el| {
                row.child(div().flex_shrink_0().ml(px(8.0)).child(el))
            })
            .when_some(meter, |row, fraction| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .h(px(2.0))
                        .w(relative(fraction))
                        .bg(ef.yellow_bar),
                )
            });
        let mut band = track_hover(row.id(id.clone()), hover);
        if let Some(handler) = self.on_click {
            band = clickable(band, id.clone(), handler, FocusMark::Inside, window, cx);
        }
        if let Some(handler) = self.on_secondary_click {
            band = on_right_click(band, handler);
        }
        match self.index {
            Some(i) => motion::enter_staggered(band, sub_id(&id, "enter"), i, (0.0, 8.0), 0, cx),
            None => band.into_any_element(),
        }
    }
}

/// Table header row.
#[derive(IntoElement)]
pub struct EfTableHead {
    id: ElementId,
    columns: Vec<EfColumn>,
    sorted: Option<(usize, bool)>,
    on_sort: Option<SortFn>,
}

impl EfTableHead {
    /// Creates a header from its columns.
    pub fn new(columns: Vec<EfColumn>) -> Self {
        Self {
            id: ElementId::Name(SharedString::new_static("ef-table-head")),
            columns,
            sorted: None,
            on_sort: None,
        }
    }

    /// Scopes the per-column hover state (default `"ef-table-head"`).
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    /// Marks column `col` as the sort key, ascending or descending.
    pub fn sorted(mut self, col: usize, ascending: bool) -> Self {
        self.sorted = Some((col, ascending));
        self
    }

    /// Called with the column index when a sortable column is clicked. Each sortable column is
    /// then a tab stop (`Enter` / `Space` sort as a click does); the columns sit edge to edge, so
    /// its focus mark lies on its own edge ([`FocusMark::Inside`]). A column that is not sortable
    /// is not a tab stop.
    pub fn on_sort(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_sort = Some(Rc::new(f));
        self
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ColumnSize {
    Fixed(f32),
    Flex(f32),
}

fn column_size(width: Option<f32>, flex: f32) -> ColumnSize {
    match width {
        Some(w) if w.is_finite() && w >= 0.0 => ColumnSize::Fixed(w),
        _ if flex.is_finite() && flex > 0.0 => ColumnSize::Flex(flex),
        _ => ColumnSize::Flex(1.0),
    }
}

fn up_caret_path(bounds: Bounds<Pixels>) -> Option<Path<Pixels>> {
    if !paintable(bounds) {
        return None;
    }
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(x), px(y + h)));
    builder.line_to(point(px(x + w), px(y + h)));
    builder.line_to(point(px(x + w * 0.5), px(y)));
    builder.close();
    builder.build().ok()
}

fn sort_caret(color: Hsla, ascending: bool) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .ml(px(4.0))
        .w(px(6.0))
        .h(px(4.0))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let path = if ascending {
                        up_caret_path(bounds)
                    } else {
                        shape::caret_path(bounds)
                    };
                    if let Some(path) = path {
                        window.paint_path(path, color);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
}

fn column_id(head: &ElementId, index: usize) -> ElementId {
    ElementId::NamedChild(Arc::new(head.clone()), SharedString::from(index.to_string()))
}

fn head_cell(
    head: &ElementId,
    index: usize,
    column: EfColumn,
    sorted: Option<bool>,
    on_sort: Option<SortFn>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ef = Ef::of(cx);
    let cell = match column_size(column.width, column.flex) {
        ColumnSize::Fixed(w) => h_flex().h_full().flex_none().w(px(w)),
        ColumnSize::Flex(grow) => h_flex()
            .h_full()
            .flex_grow(grow)
            .flex_shrink(1.0)
            .flex_basis(px(0.0))
            .min_w_0(),
    }
    .when(column.right, |cell| cell.justify_end());
    if !column.sortable {
        return cell
            .child(ef_text(EfText::Label, column.label, ef.on_dark_secondary, cx).truncate())
            .into_any_element();
    }
    let id = column_id(head, index);
    let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
    let t = motion::toward(sub_id(&id, "hover-t"), hovered, dur::HOVER_COLOR, window, cx);
    let ink = if sorted.is_some() {
        ef.yellow
    } else {
        motion::mix(ef.on_dark_secondary, ef.on_dark, t)
    };
    let cell = cell
        .child(ef_text(EfText::Label, column.label, ink, cx).truncate())
        .when_some(sorted, |cell, ascending| cell.child(sort_caret(ef.yellow, ascending)))
        .id(id.clone())
        .cursor_pointer();
    let cell = track_hover(cell, hover);
    match on_sort {
        Some(handler) => {
            let on_key = Rc::clone(&handler);
            let cell = cell.on_click(move |_, window, cx| handler(index, window, cx));
            focus::focusable_with(
                cell,
                id,
                true,
                FocusMark::Inside,
                move |window, cx| on_key(index, window, cx),
                window,
                cx,
            )
            .into_any_element()
        }
        None => cell.into_any_element(),
    }
}

impl RenderOnce for EfTableHead {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let mut cells = Vec::with_capacity(self.columns.len());
        for (index, column) in self.columns.into_iter().enumerate() {
            let sorted = self
                .sorted
                .filter(|(col, _)| *col == index)
                .map(|(_, ascending)| ascending);
            cells.push(head_cell(&self.id, index, column, sorted, self.on_sort.clone(), window, cx));
        }
        h_flex()
            .w_full()
            .h(px(28.0))
            .px(px(12.0))
            .bg(ef.band)
            .children(cells)
    }
}

/// One column of an `EfTableHead`.
#[derive(Clone, PartialEq, Debug)]
pub struct EfColumn {
    /// Header label.
    pub label: SharedString,
    /// Fixed width in px, if any.
    pub width: Option<f32>,
    /// Share of the remaining width when not fixed.
    pub flex: f32,
    /// Right-aligns the label (numeric columns).
    pub right: bool,
    /// Makes the column clickable for sorting.
    pub sortable: bool,
}

impl EfColumn {
    /// Fixed-width column of `px` pixels (`flex` is 0).
    pub fn fixed(label: impl Into<SharedString>, px: f32) -> Self {
        Self {
            label: label.into(),
            width: Some(px),
            flex: 0.0,
            right: false,
            sortable: false,
        }
    }

    /// Flexible column taking `flex` shares of the remaining width.
    pub fn flex(label: impl Into<SharedString>, flex: f32) -> Self {
        Self {
            label: label.into(),
            width: None,
            flex,
            right: false,
            sortable: false,
        }
    }

    /// Right-aligns the column label.
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }

    /// Makes the column sortable.
    pub fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }
}

/// Table row; cells are added with `.child(cell)`.
#[derive(IntoElement)]
pub struct EfTableRow {
    id: ElementId,
    height: f32,
    selected: bool,
    on_click: Option<ClickFn>,
    on_secondary_click: Option<ClickFn>,
    children: Vec<AnyElement>,
}

impl EfTableRow {
    /// Creates an empty 36 px row.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            height: 36.0,
            selected: false,
            on_click: None,
            on_secondary_click: None,
            children: Vec::new(),
        }
    }

    /// Row height in px (44 for two-line rows).
    pub fn height(mut self, px: f32) -> Self {
        self.height = px;
        self
    }

    /// Selected state (yellow bar, corner brackets, `surface_alt` fill).
    pub fn selected(mut self, b: bool) -> Self {
        self.selected = b;
        self
    }

    /// Makes the row clickable and a tab stop (`Enter` / `Space` call `f` as a click does). Rows
    /// sit edge to edge, so the focus mark lies on the row's own edge ([`FocusMark::Inside`]).
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Right-click handler.
    pub fn on_secondary_click(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_secondary_click = Some(Box::new(f));
        self
    }
}

impl ParentElement for EfTableRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for EfTableRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let t = motion::toward(sub_id(&id, "hover-t"), hovered, dur::HOVER_COLOR, window, cx);
        let grow = motion::toward(sub_id(&id, "select-bar"), self.selected, dur::SELECT_BAR, window, cx);
        let fill_t = if self.selected { 1.0 } else { t };
        let row = h_flex()
            .relative()
            .w_full()
            .h(px(positive_or(Some(self.height), 36.0)))
            .px(px(12.0))
            .border_b_1()
            .border_color(ef.line_soft)
            .ef_text(EfText::Body, cx)
            .text_color(ef.ink_body)
            .when(fill_t > 0.0, |row| {
                row.child(div().absolute().inset_0().bg(ef.surface_alt).opacity(fill_t))
            })
            .when(grow > 0.0, |row| {
                row.child(div().absolute().left_0().top_0().bottom_0().w(px(4.0)).child(grow_bar(grow, ef.yellow)))
            })
            .children(self.children)
            .child(EfCornerBrackets::new(sub_id(&id, "brackets"), self.selected));
        let mut row = track_hover(row.id(id.clone()), hover);
        if let Some(handler) = self.on_click {
            row = clickable(row, id, handler, FocusMark::Inside, window, cx);
        }
        if let Some(handler) = self.on_secondary_click {
            row = on_right_click(row, handler);
        }
        row
    }
}

/// Absolute corner-bracket overlay for a selected item.
#[derive(IntoElement)]
pub struct EfCornerBrackets {
    id: ElementId,
    active: bool,
}

impl EfCornerBrackets {
    /// Creates the overlay; brackets travel in when `active` turns true.
    pub fn new(id: impl Into<ElementId>, active: bool) -> Self {
        Self {
            id: id.into(),
            active,
        }
    }
}

impl RenderOnce for EfCornerBrackets {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = Ef::of(cx).yellow_line;
        let travel = motion::toward(self.id, self.active, dur::SELECT, window, cx);
        let overlay = div().absolute().inset_0();
        if !self.active {
            return overlay;
        }
        let outset = 12.0 - 8.0 * travel;
        overlay.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    shape::paint_corner_marks(window, bounds, 8.0, 1.5, outset, color);
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// Absolute dotted leader from an anchor to a label block, in the parent's coordinates.
#[derive(IntoElement)]
pub struct EfCallout {
    label: SharedString,
    value: SharedString,
    hue: Option<EfHue>,
    anchor: (f32, f32),
    at: (f32, f32),
    dark: bool,
}

impl EfCallout {
    /// Creates a callout showing `label` above `value`.
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            hue: None,
            anchor: (0.0, 0.0),
            at: (0.0, 0.0),
            dark: false,
        }
    }

    /// Hue of the anchor square and the block bar.
    pub fn hue(mut self, hue: EfHue) -> Self {
        self.hue = Some(hue);
        self
    }

    /// Anchor point on the model, px from the parent's top-left.
    pub fn anchor(mut self, x: f32, y: f32) -> Self {
        self.anchor = (x, y);
        self
    }

    /// Top-left of the label block, px from the parent's top-left.
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.at = (x, y);
        self
    }

    /// Takes every colour (label, value, leader dots, bar, anchor square, hue) from
    /// `Ef::dark()` instead of the active mode (for dark-only surfaces).
    pub fn dark(mut self, pinned: bool) -> Self {
        self.dark = pinned;
        self
    }
}

impl RenderOnce for EfCallout {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = pinned_palette(self.dark, Ef::of(cx));
        let hue = self.hue.map_or(ef.ink_secondary, |hue| ef.hue(hue));
        let leader = ef.ring_line;
        let (ax, ay) = (finite_or_zero(self.anchor.0), finite_or_zero(self.anchor.1));
        let (bx, by) = (finite_or_zero(self.at.0), finite_or_zero(self.at.1));
        div()
            .absolute()
            .inset_0()
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if !paintable(bounds) {
                            return;
                        }
                        let origin = bounds.origin;
                        let anchor = point(origin.x + px(ax), origin.y + px(ay));
                        let at = point(origin.x + px(bx), origin.y + px(by));
                        shape::paint_dotted_line(window, anchor, at, 2.0, 4.0, leader);
                        let square = Bounds::new(
                            point(anchor.x - px(2.5), anchor.y - px(2.5)),
                            size(px(5.0), px(5.0)),
                        );
                        shape::paint_chamfer(window, square, 0.0, Cut::NONE, hue);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(bx))
                    .top(px(by))
                    .flex()
                    .child(div().flex_shrink_0().w(px(2.0)).bg(hue))
                    .child(
                        v_flex()
                            .ml(px(8.0))
                            .gap(px(4.0))
                            .child(ef_text(EfText::Label, self.label, ef.ink_secondary, cx))
                            .child(ef_text(EfText::StatValue, self.value, ef.ink, cx)),
                    ),
            )
    }
}

/// Empty state: centered title, description and action on a hatch.
#[derive(IntoElement)]
pub struct EfEmpty {
    title: SharedString,
    desc: Option<SharedString>,
    action: Option<AnyElement>,
}

impl EfEmpty {
    /// Creates an empty state with a title.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            desc: None,
            action: None,
        }
    }

    /// Description under the title.
    pub fn desc(mut self, text: impl Into<SharedString>) -> Self {
        self.desc = Some(text.into());
        self
    }

    /// Action element under the description.
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.action = Some(el.into_any_element());
        self
    }
}

impl RenderOnce for EfEmpty {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let column = v_flex()
            .items_center()
            .child(ef_text(EfText::Section, self.title, ef.ink, cx).text_center())
            .when_some(self.desc, |column, desc| {
                column.child(
                    ef_text(EfText::Caption, desc, ef.ink_secondary, cx)
                        .mt(px(6.0))
                        .max_w(px(360.0))
                        .text_center(),
                )
            })
            .when_some(self.action, |column, action| {
                column.child(div().mt(px(12.0)).child(action))
            });
        EfHatch::new().child(column)
    }
}

/// One property row: key in `ink_secondary`, value in `ink`, tabular, right-aligned.
#[derive(IntoElement)]
pub struct EfKeyValue {
    key: SharedString,
    value: SharedString,
}

impl EfKeyValue {
    /// Creates a property row.
    pub fn new(key: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }
}

impl RenderOnce for EfKeyValue {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        h_flex()
            .w_full()
            .h(px(28.0))
            .border_b_1()
            .border_color(ef.line_soft)
            .child(ef_text(EfText::Caption, self.key, ef.ink_secondary, cx))
            .child(div().flex_1())
            .child(ef_text(EfText::Body, self.value, ef.ink, cx).text_right())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glide_reformat_keeps_the_input_decimals() {
        assert_eq!(decimals_of("42"), 0);
        assert_eq!(decimals_of("3.14"), 2);
        assert_eq!(decimals_of(" 0.500 "), 3);
        assert_eq!(format_like(3.14159, "2.00"), "3.14");
        assert_eq!(format_like(41.6, "40"), "42");
        assert_eq!(format_like(7.0, "6.5"), "7.0");
        assert_eq!(format_like(-2.26, "1.0"), "-2.3");
        assert_eq!(format_like(-0.01, "1.0"), "0.0");
        assert_eq!(parse_number(" 12.5 "), Some(12.5));
        assert_eq!(parse_number("—"), None);
        assert_eq!(parse_number("NaN"), None);
        assert_eq!(parse_number("inf"), None);
    }

    #[test]
    fn segmented_cells_color_by_warn_and_danger_thresholds() {
        let full: Vec<Segment> = (0..10)
            .map(|i| segment_paint(i, 10, 1.0, Some(0.7), Some(0.9)))
            .collect();
        assert_eq!(&full[..7], &[Segment::Lit; 7]);
        assert_eq!(&full[7..9], &[Segment::Warn; 2]);
        assert_eq!(full[9], Segment::Danger);

        assert_eq!(segment_paint(4, 10, 0.5, Some(0.7), None), Segment::Lit);
        assert_eq!(segment_paint(5, 10, 0.5, Some(0.7), None), Segment::Unlit);
        assert_eq!(segment_paint(7, 10, 0.8, Some(0.7), Some(0.9)), Segment::Warn);
        assert_eq!(segment_paint(8, 10, 0.8, Some(0.7), Some(0.9)), Segment::Unlit);

        assert_eq!(segment_paint(3, 4, 1.0, Some(0.8), None), Segment::Warn);
        assert_eq!(segment_paint(2, 4, 1.0, Some(0.8), None), Segment::Lit);
        assert_eq!(segment_paint(9, 10, 1.0, None, Some(1.0)), Segment::Danger);

        assert_eq!(segment_paint(0, 10, f32::NAN, None, None), Segment::Unlit);
        assert_eq!(segment_paint(9, 10, 1.0, Some(f32::NAN), None), Segment::Lit);
        assert_eq!(lit_cells(0.55, 10), 6);
        assert_eq!(lit_cells(2.0, 10), 10);
        assert_eq!(lit_cells(0.5, 0), 0);
    }

    #[test]
    fn bar_fill_turns_notice_and_danger_at_the_thresholds() {
        for ef in [Ef::dark(), Ef::light()] {
            let fill = |tone, fraction, warn, danger| bar_fill(ef, tone, fraction, warn, danger);
            assert_eq!(fill(EfTone::Neutral, 0.5, None, None), ef.yellow_bar);
            assert_eq!(fill(EfTone::Neutral, 1.0, None, None), ef.yellow_bar);
            assert_eq!(fill(EfTone::Danger, 0.2, None, None), ef.danger);
            assert_eq!(fill(EfTone::Neutral, 0.69, Some(0.7), Some(0.9)), ef.yellow_bar);
            assert_eq!(fill(EfTone::Neutral, 0.7, Some(0.7), Some(0.9)), ef.notice);
            assert_eq!(fill(EfTone::Neutral, 0.89, Some(0.7), Some(0.9)), ef.notice);
            assert_eq!(fill(EfTone::Neutral, 0.9, Some(0.7), Some(0.9)), ef.danger);
            assert_eq!(fill(EfTone::Notice, 0.95, None, Some(0.9)), ef.danger);
            assert_eq!(fill(EfTone::Neutral, 0.95, Some(0.9), None), ef.notice);
            assert_eq!(fill(EfTone::Neutral, 2.0, None, Some(1.5)), ef.danger);
            assert_eq!(fill(EfTone::Neutral, 1.0, Some(f32::NAN), None), ef.yellow_bar);
            assert_eq!(fill(EfTone::Neutral, f32::NAN, Some(0.5), None), ef.yellow_bar);
        }
        assert!(bar_reached(0.0, Some(-1.0)));
        assert!(!bar_reached(0.4, Some(0.5)));
        assert!(!bar_reached(1.0, None));
    }

    #[test]
    fn table_head_column_ids_are_scoped_by_head_id() {
        let processes = ElementId::Name("processes".into());
        let services = ElementId::Name("services".into());
        assert_eq!(column_id(&processes, 2), column_id(&processes, 2));
        assert_ne!(column_id(&processes, 2), column_id(&processes, 3));
        assert_ne!(column_id(&processes, 2), column_id(&services, 2));
        let head = EfTableHead::new(Vec::new());
        assert_eq!(head.id, ElementId::Name("ef-table-head".into()));
        assert_eq!(head.id("services").id, services);
    }

    #[test]
    fn stat_caption_defaults_to_none() {
        assert_eq!(EfStat::new("CPU", "42").caption, None);
        assert_eq!(
            EfStat::new("CPU", "42").caption("avg 5 min").caption,
            Some(SharedString::from("avg 5 min"))
        );
    }

    #[test]
    fn column_width_is_fixed_px_or_flex_share() {
        assert_eq!(column_size(Some(80.0), 0.0), ColumnSize::Fixed(80.0));
        assert_eq!(column_size(None, 2.0), ColumnSize::Flex(2.0));
        assert_eq!(column_size(Some(f32::NAN), 3.0), ColumnSize::Flex(3.0));
        assert_eq!(column_size(Some(-4.0), 0.0), ColumnSize::Flex(1.0));
        assert_eq!(column_size(None, f32::INFINITY), ColumnSize::Flex(1.0));
        let pid = EfColumn::fixed("PID", 64.0).right().sortable();
        assert_eq!(column_size(pid.width, pid.flex), ColumnSize::Fixed(64.0));
        assert!(pid.right && pid.sortable);
        let name = EfColumn::flex("NAME", 1.6);
        assert_eq!(column_size(name.width, name.flex), ColumnSize::Flex(1.6));
    }

    #[test]
    fn ascending_caret_skips_degenerate_bounds() {
        let caret = |x: f32, y: f32, w: f32, h: f32| {
            Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        };
        assert!(paintable(caret(10.0, 20.0, 6.0, 4.0)));
        assert!(up_caret_path(caret(10.0, 20.0, 6.0, 4.0)).is_some());
        for bounds in [
            caret(0.0, 0.0, 0.0, 4.0),
            caret(0.0, 0.0, 6.0, 0.0),
            caret(0.0, 0.0, 0.5, 4.0),
            caret(0.0, 0.0, -6.0, 4.0),
            caret(f32::NAN, 0.0, 6.0, 4.0),
            caret(0.0, 0.0, f32::INFINITY, 4.0),
        ] {
            assert!(!paintable(bounds));
            assert!(up_caret_path(bounds).is_none());
        }
    }

    #[test]
    fn tones_map_to_documented_tokens() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(tone_ink(ef, EfTone::Neutral), ef.ink);
            assert_eq!(tone_ink(ef, EfTone::Ok), ef.ok);
            assert_eq!(tone_ink(ef, EfTone::Notice), ef.notice);
            assert_eq!(tone_ink(ef, EfTone::Danger), ef.danger);
            assert_eq!(progress_fill(ef, EfTone::Neutral), ef.yellow_bar);
            assert_eq!(progress_fill(ef, EfTone::Ok), ef.yellow_bar);
            assert_eq!(progress_fill(ef, EfTone::Notice), ef.notice);
            assert_eq!(progress_fill(ef, EfTone::Danger), ef.danger);
        }
    }

    #[test]
    fn pinned_chip_takes_every_colour_from_the_dark_palette() {
        assert!(!EfChip::new("chip", "OK", ChipKind::Status).dark);
        assert!(EfChip::new("chip", "OK", ChipKind::Status).dark(true).dark);
        for active in [Ef::dark(), Ef::light()] {
            assert!(std::ptr::eq(pinned_palette(false, active), active));
            assert!(std::ptr::eq(pinned_palette(true, active), Ef::dark()));
        }
        let kinds = [
            ChipKind::Filter,
            ChipKind::Resource,
            ChipKind::Status,
            ChipKind::Gain,
            ChipKind::Code,
        ];
        for kind in kinds {
            for selected in [false, true] {
                for t in [0.0, 0.5, 1.0] {
                    assert_eq!(
                        chip_colors(pinned_palette(true, Ef::light()), kind, selected, t),
                        chip_colors(Ef::dark(), kind, selected, t)
                    );
                }
            }
        }
        for ef in [Ef::dark(), Ef::light()] {
            let colors = |kind, selected, t| chip_colors(ef, kind, selected, t);
            assert_eq!(colors(ChipKind::Filter, true, 1.0), (Some(ef.ink), Some(ef.ink), ef.canvas));
            assert_eq!(colors(ChipKind::Filter, false, 0.0), (None, Some(ef.line), ef.ink_secondary));
            assert_eq!(colors(ChipKind::Filter, false, 1.0), (None, Some(ef.line), ef.ink));
            assert_eq!(colors(ChipKind::Resource, false, 0.0), (Some(ef.chip_fill), None, ef.on_dark));
            assert_eq!(colors(ChipKind::Status, false, 0.0), (None, None, ef.ink_body));
            assert_eq!(colors(ChipKind::Gain, false, 0.0), (Some(ef.nature), None, ef.on_yellow));
            assert_eq!(colors(ChipKind::Code, true, 0.0), (Some(ef.band), None, ef.on_dark));
        }
    }

    #[test]
    fn callout_pins_the_dark_palette_only_when_asked() {
        assert!(!EfCallout::new("FAN", "1200").dark);
        assert!(EfCallout::new("FAN", "1200").dark(true).dark);
        assert!(!EfCallout::new("FAN", "1200").dark(true).dark(false).dark);
    }

    #[test]
    fn key_activation_reads_as_a_single_standard_click() {
        let event = key_click();
        assert!(event.is_keyboard());
        assert!(event.standard_click());
        assert!(!event.is_right_click());
        assert!(!event.is_secondary());
        assert_eq!(event.click_count(), 1);
        assert!(!event.modifiers().modified());
    }

    #[test]
    fn indeterminate_block_travels_from_minus_thirty_percent_to_full_width() {
        assert!((sweep_left(0.0) + 0.3).abs() < 1e-6);
        assert!((sweep_left(1.0) - 1.0).abs() < 1e-6);
        assert!((sweep_left(0.5) - 0.35).abs() < 1e-6);
        assert!((sweep_left(f32::NAN) + 0.3).abs() < 1e-6);
    }
}
