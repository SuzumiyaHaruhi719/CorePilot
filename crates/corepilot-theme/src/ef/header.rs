//! `ef::header` (see `design-system/API.md`): chamber header and section titles.

use std::sync::Arc;

use gpui_kit::base::h_flex;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, Hsla, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, Styled as _, Window, canvas, div, fill, point, px, size,
};

use super::button::{EfIconButton, IconButtonKind};
use super::motion::{self, WipeFrom, dur};
use super::shape;
use super::tokens::Ef;
use super::typo::{EfText, ef_text};
use crate::icons::EndfieldIcon;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

const HEADER_H: f32 = 81.0;

const CRUMB_ROW_H: f32 = 14.0;
const CRUMB_GAP: f32 = 6.0;
const TAIL_W: f32 = 34.0;
const TAIL_H: f32 = 7.0;

const TITLE_ROW_GAP: f32 = 6.0;
const TITLE_ROW_H: f32 = 30.0;
const BACK_GAP: f32 = 10.0;
const SUBTITLE_GAP: f32 = 12.0;
const SUBTITLE_LIFT: f32 = 4.0;
const ACTION_GAP: f32 = 8.0;

const RULE_ROW_GAP: f32 = 10.0;
const RULE_ROW_H: f32 = 9.0;
const RULE_Y: f32 = 4.0;
const LEAD_W: f32 = 56.0;
const LEAD_H: f32 = 3.0;
const LEAD_Y: f32 = 3.0;
const LADDER_W: f32 = 90.0;
const LADDER_RIGHT: f32 = 46.0;
const LADDER_PITCH: f32 = 9.0;
const COUNTER_H: f32 = 12.0;
const COUNTER_PAD_X: f32 = 3.0;
const COUNTER_TOP: f32 = -2.0;

const CRUMBS_INDEX: usize = 0;
const CODE_INDEX: usize = 1;
const FIRST_ACTION_INDEX: usize = 2;

const SECTION_H: f32 = 24.0;
const SECTION_BAR_W: f32 = 4.0;
const SECTION_BAR_H: f32 = 18.0;
const SECTION_GAP: f32 = 8.0;
const SECTION_RULE_MARGIN: f32 = 12.0;

const BRACKET_GAP: f32 = 6.0;

fn sub_id(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CrumbRole {
    Mark,
    Part,
    Current,
}

fn crumb_segments(parts: &[SharedString]) -> Vec<(SharedString, CrumbRole)> {
    let last = parts.len().checked_sub(1);
    let mut segments = Vec::with_capacity(parts.len() * 2 + 1);
    segments.push((SharedString::new_static("//"), CrumbRole::Mark));
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            segments.push((SharedString::new_static("/"), CrumbRole::Mark));
        }
        let role = if Some(i) == last { CrumbRole::Current } else { CrumbRole::Part };
        segments.push((part.clone(), role));
    }
    segments
}

fn crumb_color(role: CrumbRole, ef: &Ef) -> Hsla {
    match role {
        CrumbRole::Current => ef.ink,
        CrumbRole::Mark | CrumbRole::Part => ef.ink_secondary,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct RuleGeometry {
    rule: Bounds<Pixels>,
    lead: Bounds<Pixels>,
    ladder: Option<Bounds<Pixels>>,
}

fn rule_geometry(bounds: Bounds<Pixels>) -> Option<RuleGeometry> {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
        return None;
    }
    let rect = |rx: f32, ry: f32, rw: f32, rh: f32| {
        Bounds::new(point(px(rx), px(ry)), size(px(rw), px(rh)))
    };
    let ladder_x = w - LADDER_RIGHT - LADDER_W;
    Some(RuleGeometry {
        rule: rect(x, y + RULE_Y, w, 1.0),
        lead: rect(x, y + LEAD_Y, LEAD_W.min(w), LEAD_H),
        ladder: (ladder_x >= 0.0).then(|| rect(x + ladder_x, y, LADDER_W, RULE_ROW_H)),
    })
}

fn paint_rule(window: &mut Window, bounds: Bounds<Pixels>, rule: Hsla, lead: Hsla, tick: Hsla) {
    let Some(geometry) = rule_geometry(bounds) else {
        return;
    };
    window.paint_quad(fill(geometry.rule, rule));
    window.paint_quad(fill(geometry.lead, lead));
    if let Some(ladder) = geometry.ladder {
        shape::paint_tick_ladder(window, ladder, LADDER_PITCH, tick);
    }
}

fn hatch_tail(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| shape::paint_hatch(window, bounds, color),
    )
    .flex_shrink_0()
    .w(px(TAIL_W))
    .h(px(TAIL_H))
}

fn line_text(style: EfText, text: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    ef_text(style, text, color, cx).flex_shrink_0().whitespace_nowrap()
}

/// Section title ink: `yellow_bar` on the dark palette, `ink` on the light one (no yellow text on
/// a light surface).
fn section_title_color(ef: &Ef) -> Hsla {
    if ef.dark { ef.yellow_bar } else { ef.ink }
}

/// 81 px chamber header (MASTER.md 5.2).
#[derive(IntoElement)]
pub struct EfChamberHeader {
    id: ElementId,
    title: SharedString,
    crumbs: Vec<SharedString>,
    code: Option<SharedString>,
    subtitle: Option<SharedString>,
    counter: Option<SharedString>,
    back: Option<ClickHandler>,
    actions: Vec<AnyElement>,
    epoch: u64,
}

impl EfChamberHeader {
    /// Header keyed by `id`; `title` is set in `ChamberTitle`.
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            crumbs: Vec::new(),
            code: None,
            subtitle: None,
            counter: None,
            back: None,
            actions: Vec::new(),
            epoch: 0,
        }
    }

    /// Breadcrumb parts shown after `//`; the last one is the current location.
    pub fn crumbs(mut self, crumbs: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.crumbs = crumbs.into_iter().map(Into::into).collect();
        self
    }

    /// Chamber code at the right end of the crumbs row.
    pub fn code(mut self, text: impl Into<SharedString>) -> Self {
        self.code = Some(text.into());
        self
    }

    /// English subtitle beside the title.
    pub fn subtitle(mut self, text: impl Into<SharedString>) -> Self {
        self.subtitle = Some(text.into());
        self
    }

    /// Counter plate text at the right end of the rule.
    pub fn counter(mut self, text: impl Into<SharedString>) -> Self {
        self.counter = Some(text.into());
        self
    }

    /// Shows the 30×30 back button.
    pub fn back(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.back = Some(Box::new(f));
        self
    }

    /// Right-aligned slot, repeatable.
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }

    /// Replays the entrance when it changes.
    pub fn epoch(mut self, epoch: u64) -> Self {
        self.epoch = epoch;
        self
    }
}

impl RenderOnce for EfChamberHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let epoch = self.epoch;

        let crumbs = h_flex().gap(px(CRUMB_GAP)).children(
            crumb_segments(&self.crumbs)
                .into_iter()
                .map(|(text, role)| line_text(EfText::Crumb, text, crumb_color(role, ef), cx)),
        );
        let mut code_block = h_flex().flex_shrink_0().gap(px(CRUMB_GAP));
        if let Some(code) = self.code {
            code_block = code_block.child(line_text(EfText::Crumb, code, ef.ink_secondary, cx));
        }
        code_block = code_block.child(hatch_tail(ef.hatch_light));
        let crumbs_row = h_flex()
            .w_full()
            .h(px(CRUMB_ROW_H))
            .flex_shrink_0()
            .child(motion::enter_staggered(
                crumbs,
                sub_id(&id, format!("crumbs-{epoch}")),
                CRUMBS_INDEX,
                (0.0, 0.0),
                0,
                cx,
            ))
            .child(div().flex_1())
            .child(motion::enter_staggered(
                code_block,
                sub_id(&id, format!("code-{epoch}")),
                CODE_INDEX,
                (0.0, 0.0),
                0,
                cx,
            ));

        let mut title_group = h_flex().h(px(TITLE_ROW_H));
        if let Some(back) = self.back {
            title_group = title_group.child(
                div().flex_shrink_0().mr(px(BACK_GAP)).child(
                    EfIconButton::new(
                        sub_id(&id, "back"),
                        EndfieldIcon::ChevronLeft,
                        IconButtonKind::Back,
                    )
                    .on_click(move |event, window, cx| back(event, window, cx)),
                ),
            );
        }
        let mut title_block = h_flex()
            .items_end()
            .gap(px(SUBTITLE_GAP))
            .child(line_text(EfText::ChamberTitle, self.title, ef.ink, cx));
        if let Some(subtitle) = self.subtitle {
            title_block = title_block.child(
                line_text(EfText::TitleSub, subtitle, ef.ink_secondary, cx).mb(px(SUBTITLE_LIFT)),
            );
        }
        title_group = title_group.child(title_block);

        let mut title_row = h_flex()
            .w_full()
            .h(px(TITLE_ROW_H))
            .mt(px(TITLE_ROW_GAP))
            .flex_shrink_0()
            .child(motion::wipe(
                title_group,
                sub_id(&id, format!("title-{epoch}")),
                WipeFrom::Left,
                dur::TITLE_WIPE,
                0,
                cx,
            ))
            .child(div().flex_1());
        if !self.actions.is_empty() {
            let actions = self.actions.into_iter().enumerate().map(|(k, el)| {
                motion::enter_staggered(
                    div().child(el),
                    sub_id(&id, format!("action-{k}-{epoch}")),
                    FIRST_ACTION_INDEX + k,
                    (0.0, 0.0),
                    0,
                    cx,
                )
            });
            title_row = title_row.child(h_flex().flex_shrink_0().gap(px(ACTION_GAP)).children(actions));
        }

        let (rule_color, lead_color, tick_color) = (ef.rule, ef.yellow, ef.ink_secondary);
        let mut rule_row = div().relative().w_full().h(px(RULE_ROW_H)).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    paint_rule(window, bounds, rule_color, lead_color, tick_color)
                },
            )
            .absolute()
            .inset_0(),
        );
        if let Some(counter) = self.counter {
            rule_row = rule_row.child(
                h_flex()
                    .absolute()
                    .right_0()
                    .top(px(COUNTER_TOP))
                    .h(px(COUNTER_H))
                    .px(px(COUNTER_PAD_X))
                    .bg(ef.band)
                    .child(line_text(EfText::Counter, counter, ef.yellow, cx)),
            );
        }
        let rule_frame = div()
            .w_full()
            .flex_shrink_0()
            .mt(px(RULE_ROW_GAP + COUNTER_TOP))
            .pt(px(-COUNTER_TOP))
            .pb(px(COUNTER_H + COUNTER_TOP - RULE_ROW_H))
            .child(rule_row);

        div()
            .flex()
            .flex_col()
            .w_full()
            .h(px(HEADER_H))
            .flex_shrink_0()
            .child(crumbs_row)
            .child(title_row)
            .child(motion::wipe(
                rule_frame,
                sub_id(&id, format!("rule-{epoch}")),
                WipeFrom::Left,
                dur::RULE_WIPE,
                dur::RULE_DELAY,
                cx,
            ))
    }
}

/// Section heading; `.action(el)` is repeatable.
#[derive(IntoElement)]
pub struct EfSectionTitle {
    title: SharedString,
    tag: Option<SharedString>,
    index: Option<SharedString>,
    actions: Vec<AnyElement>,
}

impl EfSectionTitle {
    /// Section heading with `title` set in `Section`.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            tag: None,
            index: None,
            actions: Vec::new(),
        }
    }

    /// English tag after the title.
    pub fn tag(mut self, text: impl Into<SharedString>) -> Self {
        self.tag = Some(text.into());
        self
    }

    /// Section index at the far right of the rule.
    pub fn index(mut self, text: impl Into<SharedString>) -> Self {
        self.index = Some(text.into());
        self
    }

    /// Trailing element after the index, repeatable.
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }
}

impl RenderOnce for EfSectionTitle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let mut row = h_flex()
            .w_full()
            .h(px(SECTION_H))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(SECTION_BAR_W))
                    .h(px(SECTION_BAR_H))
                    .bg(ef.yellow_bar),
            )
            .child(
                line_text(EfText::Section, self.title, section_title_color(ef), cx)
                    .ml(px(SECTION_GAP)),
            );
        if let Some(tag) = self.tag {
            row = row.child(line_text(EfText::Label, tag, ef.ink_secondary, cx).ml(px(SECTION_GAP)));
        }
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(1.0))
                .mx(px(SECTION_RULE_MARGIN))
                .bg(ef.line_soft),
        );
        if self.index.is_none() && self.actions.is_empty() {
            return row;
        }
        let mut trailing = h_flex().flex_shrink_0().gap(px(SECTION_GAP));
        if let Some(index) = self.index {
            trailing = trailing.child(line_text(EfText::Label, index, ef.ink_secondary, cx));
        }
        row.child(trailing.children(self.actions))
    }
}

/// `[ name ]` with the brackets in `ink_muted`.
#[derive(IntoElement)]
pub struct EfBracketTitle {
    name: SharedString,
}

impl EfBracketTitle {
    /// Bracketed title with `name` set in `ChamberTitle`.
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self { name: name.into() }
    }
}

impl RenderOnce for EfBracketTitle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        h_flex()
            .items_baseline()
            .gap(px(BRACKET_GAP))
            .child(line_text(EfText::ChamberTitle, "[", ef.ink_muted, cx))
            .child(line_text(EfText::ChamberTitle, self.name, ef.ink, cx))
            .child(line_text(EfText::ChamberTitle, "]", ef.ink_muted, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(names: &[&'static str]) -> Vec<SharedString> {
        names.iter().map(|name| SharedString::new_static(name)).collect()
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn crumbs_render_as_lead_mark_then_parts_with_the_last_current() {
        let segments = crumb_segments(&parts(&["COREPILOT", "NEXUS", "PROCESSES"]));
        let expected = [
            ("//", CrumbRole::Mark),
            ("COREPILOT", CrumbRole::Part),
            ("/", CrumbRole::Mark),
            ("NEXUS", CrumbRole::Part),
            ("/", CrumbRole::Mark),
            ("PROCESSES", CrumbRole::Current),
        ];
        assert_eq!(segments.len(), expected.len());
        for ((text, role), (want_text, want_role)) in segments.iter().zip(expected) {
            assert_eq!(text.as_ref(), want_text);
            assert_eq!(*role, want_role);
        }

        let single = crumb_segments(&parts(&["HUB"]));
        assert_eq!(single.len(), 2);
        assert_eq!(single[0].0.as_ref(), "//");
        assert_eq!(single[1], (SharedString::new_static("HUB"), CrumbRole::Current));

        let empty = crumb_segments(&[]);
        assert_eq!(empty, vec![(SharedString::new_static("//"), CrumbRole::Mark)]);
    }

    #[test]
    fn only_the_current_crumb_uses_ink() {
        let ef = Ef::dark();
        assert_eq!(crumb_color(CrumbRole::Current, ef), ef.ink);
        assert_eq!(crumb_color(CrumbRole::Part, ef), ef.ink_secondary);
        assert_eq!(crumb_color(CrumbRole::Mark, ef), ef.ink_secondary);
    }

    #[test]
    fn rule_marks_follow_the_header_anatomy() {
        let geometry = rule_geometry(bounds(10.0, 60.0, 400.0, 9.0));
        let Some(geometry) = geometry else {
            panic!("a 400 px rule row must produce geometry");
        };
        assert_eq!(geometry.rule, bounds(10.0, 64.0, 400.0, 1.0));
        assert_eq!(geometry.lead, bounds(10.0, 63.0, 56.0, 3.0));
        assert_eq!(geometry.ladder, Some(bounds(274.0, 60.0, 90.0, 9.0)));
        let Some(ladder) = geometry.ladder else {
            panic!("ladder fits");
        };
        assert_eq!(f32::from(ladder.right()), 410.0 - 46.0);
    }

    #[test]
    fn rule_skips_ladder_when_narrow_and_everything_when_invalid() {
        let narrow = rule_geometry(bounds(0.0, 0.0, 100.0, 9.0));
        assert!(narrow.is_some_and(|g| g.ladder.is_none() && g.lead == bounds(0.0, 3.0, 56.0, 3.0)));
        let tiny = rule_geometry(bounds(0.0, 0.0, 20.0, 9.0));
        assert!(tiny.is_some_and(|g| g.lead == bounds(0.0, 3.0, 20.0, 3.0)));
        assert!(rule_geometry(bounds(0.0, 0.0, 0.0, 9.0)).is_none());
        assert!(rule_geometry(bounds(0.0, 0.0, f32::NAN, 9.0)).is_none());
        assert!(rule_geometry(bounds(f32::INFINITY, 0.0, 400.0, 9.0)).is_none());
    }

    #[test]
    fn section_title_is_yellow_on_dark_and_ink_on_light() {
        let dark = Ef::dark();
        assert!(dark.dark);
        assert_eq!(section_title_color(dark), dark.yellow_bar);
        let light = Ef::light();
        assert!(!light.dark);
        assert_eq!(section_title_color(light), light.ink);
        assert_ne!(section_title_color(light), light.yellow_bar);
    }

    #[test]
    fn header_rows_add_up_to_eighty_one() {
        let rows = CRUMB_ROW_H + TITLE_ROW_GAP + TITLE_ROW_H + RULE_ROW_GAP + RULE_ROW_H + 12.0;
        assert_eq!(rows, HEADER_H);
        assert_eq!(CRUMB_ROW_H + TITLE_ROW_GAP, 20.0);
        assert_eq!(CRUMB_ROW_H + TITLE_ROW_GAP + TITLE_ROW_H + RULE_ROW_GAP, 60.0);
    }
}
