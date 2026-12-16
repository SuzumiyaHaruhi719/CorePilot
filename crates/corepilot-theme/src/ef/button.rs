//! `ef::button` (see `design-system/API.md`; anatomy in `design-system/R3-CONTROLS.md` 3.4 and
//! 3.5): capsule buttons, round icon buttons and pills. Each is a tab stop (`ef::focus`,
//! `design-system/R4-CAPABILITIES.md` 1.3): `Enter` or `Space` does what a click does.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, BoxShadow, ClickEvent, Div, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};

use super::data::{EfProgress, ProgressKind};
use super::focus::{FocusMark, focusable, focusable_with};
use super::motion::{self, dur, mix};
use super::overlay::tooltip;
use super::tokens::Ef;
use super::typo::{EfText, ef_text};
use crate::icons::{EndfieldIcon, endfield_icon};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

const DISABLED_ALPHA: f32 = 0.502;
const BUSY_ALPHA: f32 = 0.502;
const PRESSED_ALPHA: f32 = 0.706;
const SOFT_HOVER_MS: u64 = 120;
const BUSY_BAR: f32 = 2.0;

// The game's action capsule at 1080p `[S2]`; a capsule `h` high scales these by `h / GAME_H`.
const GAME_H: f32 = 61.0;
const GAME_GAP: f32 = 16.0;
const GAME_DISC: f32 = 38.0;
const GAME_INSET: f32 = 5.0;
const GAME_RULE_X: f32 = 38.0;
const GAME_RULE_MAX: f32 = 100.0;
const GAME_RULE_MIN: f32 = 24.0;
const GAME_RULE_GAP: f32 = 14.0;

const PAD_PER_HEIGHT: f32 = 0.38;
const GLYPH_PER_DISC: f32 = 0.6;
const MIN_WIDTH_PER_HEIGHT: f32 = 2.4;
const DARK_ICON_PER_HEIGHT: f32 = 0.5;
const DARK_ICON_GAP: f32 = 6.0;
/// Height of the rule's end ticks; the 1 px rule runs through their middle.
const RULE_TICK: f32 = 3.0;
const LIFT_Y: f32 = 2.0;
const LIFT_BLUR: f32 = 4.0;

const TEXT_MIN_WIDTH: f32 = 64.0;
const TEXT_ICON: f32 = 15.0;
const TEXT_ICON_GAP: f32 = 8.0;
const UNDERLINE: f32 = 1.0;
const UNDERLINE_GAP: f32 = 2.0;

const PILL_H: f32 = 38.0;
const PILL_MIN_W: f32 = 150.0;
const PILL_RADIUS: f32 = 19.0;
const PILL_PAD_LEFT: f32 = 16.0;
const PILL_PAD_RIGHT: f32 = 5.0;
const PILL_LINE_MIN: f32 = 22.0;
const PILL_LINE_GAP: f32 = 8.0;
const PILL_DISC_GAP: f32 = 10.0;
const PILL_DISC: f32 = 28.0;
const PILL_ICON: f32 = 14.0;
const PILL_RING_OUTSET: f32 = 4.0;
const PILL_LINE_REST: f32 = 0.4;
const PILL_LINE_HOVER: f32 = 0.706;

/// Visual kind of an `EfButton`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
    /// Yellow action capsule with an inner ring and a medallion; the one primary action of a
    /// screen.
    Primary,
    /// Dark capsule with an inner ring.
    Secondary,
    /// White action capsule with a rim, an inner ring and a medallion.
    Light,
    /// Red capsule with an inner ring, for destructive actions.
    Danger,
    /// No fill; ink label with a wiping underline.
    Text,
}

/// Height of an `EfButton`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonSize {
    /// 26 px.
    Small,
    /// 32 px.
    Regular,
    /// 40 px.
    Large,
}

/// Labelled button. `busy(true)` dims the label, runs an indeterminate 2 px bar along the bottom
/// edge and blocks clicks. Unless disabled it is a tab stop whose `Enter` / `Space` calls the
/// click handler (not while busy).
#[derive(IntoElement)]
pub struct EfButton {
    id: ElementId,
    label: SharedString,
    kind: ButtonKind,
    size: ButtonSize,
    icon: Option<EndfieldIcon>,
    on_click: Option<ClickHandler>,
    disabled: bool,
    busy: bool,
    full_width: bool,
    selected: bool,
}

impl EfButton {
    /// Creates a `Regular` button of `kind` labelled `label`.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: ButtonKind,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            kind,
            size: ButtonSize::Regular,
            icon: None,
            on_click: None,
            disabled: false,
            busy: false,
            full_width: false,
            selected: false,
        }
    }

    /// Sets the height class.
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Sets the icon: the medallion glyph of `Primary` and `Light`, an icon before the label
    /// otherwise.
    pub fn icon(mut self, icon: EndfieldIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the click handler.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Dims the button and removes every handler.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }

    /// Shows the indeterminate bottom bar and ignores clicks.
    pub fn busy(mut self, b: bool) -> Self {
        self.busy = b;
        self
    }

    /// Stretches to the parent width: `Primary` and `Light` show their rule, the others center
    /// their content.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// For `Secondary`: draws the chosen state of a set like the active cell of `EfSegmented`
    /// (white capsule, rim, inner ring, dark label and icon); the change between the two looks
    /// fades over `dur::TAB_ON`. Other kinds ignore it.
    pub fn selected(mut self, on: bool) -> Self {
        self.selected = on;
        self
    }
}

impl RenderOnce for EfButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let kind = self.kind;
        let metrics = button_metrics(self.size);
        let h = metrics.height;
        let m = capsule_measures(h);
        let corner = if kind == ButtonKind::Text { 0.0 } else { m.radius };
        let interactive = !self.disabled && !self.busy;
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let (press, pressed) = motion::press_state(id.clone(), window, cx);
        let hovered = hovered && !self.disabled;
        let pressed = pressed && interactive;

        let mut root = div()
            .id(id.clone())
            .relative()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .h(px(h))
            .min_w(px(min_width(kind, h)));
        if self.full_width {
            root = root.w_full();
        }

        match kind {
            ButtonKind::Primary | ButtonKind::Light => {
                let primary = kind == ButtonKind::Primary;
                let t = motion::toward(sub(&id, "hover"), hovered, dur::HOVER_COLOR, window, cx);
                let look = action_look(ef, primary, t);
                let (glyph, glyph_ink) = medallion_glyph(ef, primary, self.icon);
                root = root
                    .pl(px(m.pad))
                    .pr(px(m.end))
                    .rounded(px(m.radius))
                    .bg(look.fill)
                    .shadow(vec![lift_shadow(ef.shadow)]);
                if let Some(color) = look.rim {
                    root = root.child(rim(m.radius, color));
                }
                if primary && t > 0.0 {
                    root = root.child(veil(m.radius, ef.hover_veil).opacity(t));
                }
                root = root
                    .child(inner_ring(&m, look.ring))
                    .child(rule_spacer(&m, h, look.ring))
                    .child(
                        capsule_label(metrics.text, self.label, look.ink, self.busy, cx)
                            .mr(px(m.gap)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(m.disc))
                            .rounded_full()
                            .bg(ef.medal)
                            .child(endfield_icon(glyph, m.glyph, glyph_ink)),
                    );
            }
            ButtonKind::Secondary | ButtonKind::Danger => {
                let t = motion::toward(sub(&id, "hover"), hovered, dur::HOVER_COLOR, window, cx);
                let look = if kind == ButtonKind::Danger {
                    dark_look(ef, true, t)
                } else {
                    let chosen =
                        motion::toward(sub(&id, "selected"), self.selected, dur::TAB_ON, window, cx);
                    secondary_look(ef, t, chosen)
                };
                let mut content = div().flex().flex_row().items_center().gap(px(DARK_ICON_GAP));
                if let Some(icon) = self.icon {
                    content = content.child(endfield_icon(icon, metrics.dark_icon, look.ink));
                }
                root = root
                    .justify_center()
                    .px(px(metrics.dark_pad))
                    .rounded(px(m.radius))
                    .bg(look.fill);
                if let Some(color) = look.rim {
                    root = root.child(rim(m.radius, color));
                }
                root = root
                    .child(inner_ring(&m, look.ring))
                    .child(content.child(capsule_label(
                        metrics.text,
                        self.label,
                        look.ink,
                        self.busy,
                        cx,
                    )));
            }
            ButtonKind::Text => {
                let underline =
                    motion::toward(sub(&id, "underline"), hovered, dur::TAB_ON, window, cx);
                let ink = if pressed { ef.ink_secondary } else { ef.ink };
                let text = ef_text(metrics.text, self.label, ink, cx).whitespace_nowrap();
                let mut label = if underline > 0.0 {
                    div().relative().child(text).child(
                        div()
                            .absolute()
                            .left_0()
                            .bottom(px(-UNDERLINE_GAP))
                            .h(px(UNDERLINE))
                            .w(relative(underline))
                            .bg(ef.ink),
                    )
                } else {
                    text
                };
                if self.busy {
                    label = label.opacity(BUSY_ALPHA);
                }
                let mut content = div().flex().flex_row().items_center().gap(px(TEXT_ICON_GAP));
                if let Some(icon) = self.icon {
                    content = content.child(endfield_icon(icon, TEXT_ICON, ink));
                }
                root = root
                    .justify_center()
                    .px(px(metrics.text_pad))
                    .child(content.child(label));
            }
        }

        if self.busy {
            root = root.child(
                div()
                    .absolute()
                    .left(px(corner))
                    .right(px(corner))
                    .bottom_0()
                    .h(px(BUSY_BAR))
                    .child(
                        EfProgress::new(sub(&id, "busy"), 0.0, ProgressKind::Indeterminate)
                            .height(BUSY_BAR),
                    ),
            );
        }
        if pressed && kind != ButtonKind::Text {
            root = root.child(veil(corner, ef.press_veil));
        }

        // A busy button keeps its tab stop and ignores the keys as it ignores clicks.
        let on_click = if interactive { self.on_click } else { None };
        let root = focusable(
            root,
            id,
            !self.disabled,
            activation(on_click.clone()),
            window,
            cx,
        );
        if self.disabled {
            root.opacity(DISABLED_ALPHA)
        } else {
            let root = track_hover(root, hover);
            if self.busy {
                root
            } else {
                track_press(root, press, on_click)
            }
        }
    }
}

/// Visual kind of an `EfIconButton`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconButtonKind {
    /// Dark disc.
    Dark,
    /// Yellow disc for an active toggle.
    On,
    /// White disc with a rim and a lift shadow.
    Light,
    /// Ringed circle that fills on hover.
    Back,
    /// White disc showing `Close`.
    Close,
}

/// Icon-only round button. Unless disabled it is a tab stop whose `Enter` / `Space` calls the
/// click handler. Its focus mark is [`FocusMark::Inside`] (`design-system/R4-CAPABILITIES.md`
/// part L): icon buttons sit in tight rows and against clipping edges.
#[derive(IntoElement)]
pub struct EfIconButton {
    id: ElementId,
    icon: EndfieldIcon,
    kind: IconButtonKind,
    big: bool,
    on_click: Option<ClickHandler>,
    disabled: bool,
    tooltip: Option<SharedString>,
}

impl EfIconButton {
    /// Creates a 30 px icon button of `kind` showing `icon` (`Back` always shows `ChevronLeft`
    /// and `Close` always shows `Close`).
    pub fn new(id: impl Into<ElementId>, icon: EndfieldIcon, kind: IconButtonKind) -> Self {
        Self {
            id: id.into(),
            icon,
            kind,
            big: false,
            on_click: None,
            disabled: false,
            tooltip: None,
        }
    }

    /// Uses the 44 px size with a 20 px icon.
    pub fn big(mut self) -> Self {
        self.big = true;
        self
    }

    /// Sets the click handler.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Dims the button and removes every handler.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }

    /// Attaches an `EfTooltip` with `text`.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
}

impl RenderOnce for EfIconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let kind = self.kind;
        let icon = glyph_icon(kind, self.icon);
        let (side, icon_px) = icon_button_metrics(kind, self.big);
        let radius = side / 2.0;
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let (press, pressed) = motion::press_state(id.clone(), window, cx);
        let hovered = hovered && !self.disabled;
        let pressed = pressed && !self.disabled;
        let hover_ms = if kind == IconButtonKind::Back {
            SOFT_HOVER_MS
        } else {
            dur::HOVER_COLOR
        };
        let t = motion::toward(sub(&id, "hover"), hovered, hover_ms, window, cx);

        let mut root = div()
            .id(id.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(side))
            .rounded_full();

        let glyph: AnyElement = match kind {
            IconButtonKind::Dark => {
                let (scale, alpha) = motion::hover_icon(sub(&id, "icon"), hovered, window, cx);
                root = root.bg(mix(ef.medal, ef.track, t));
                div()
                    .opacity(alpha)
                    .child(endfield_icon(icon, icon_px * scale, ef.on_dark))
                    .into_any_element()
            }
            IconButtonKind::On => {
                root = root.bg(ef.yellow_bar);
                if t > 0.0 {
                    root = root.child(veil(radius, ef.hover_veil).opacity(t));
                }
                endfield_icon(icon, icon_px, ef.on_yellow).into_any_element()
            }
            IconButtonKind::Light => {
                let (scale, alpha) = motion::hover_icon(sub(&id, "icon"), hovered, window, cx);
                root = root
                    .bg(mix(ef.capsule, ef.capsule_hover, t))
                    .shadow(vec![lift_shadow(ef.shadow)])
                    .child(rim(radius, ef.capsule_rim));
                div()
                    .opacity(alpha)
                    .child(endfield_icon(icon, icon_px * scale, ef.capsule_ink))
                    .into_any_element()
            }
            IconButtonKind::Back => {
                root = root.border_2().border_color(ef.ink_body);
                if t > 0.0 {
                    root = root.child(
                        div().absolute().inset_0().rounded_full().bg(ef.ink).opacity(t),
                    );
                }
                if pressed {
                    root = root.opacity(PRESSED_ALPHA);
                }
                endfield_icon(icon, icon_px, mix(ef.ink, ef.canvas, t)).into_any_element()
            }
            IconButtonKind::Close => {
                root = root.bg(mix(ef.capsule, ef.capsule_hover, t));
                endfield_icon(icon, icon_px, ef.capsule_ink).into_any_element()
            }
        };
        root = root.child(glyph);
        if pressed && kind != IconButtonKind::Back {
            root = root.child(veil(radius, ef.press_veil));
        }

        let mut root = focusable_with(
            root,
            id,
            !self.disabled,
            FocusMark::Inside,
            activation(self.on_click.clone()),
            window,
            cx,
        );
        if self.disabled {
            return root.opacity(DISABLED_ALPHA);
        }
        if let Some(text) = self.tooltip {
            root = root.tooltip(tooltip(text));
        }
        track_press(track_hover(root, hover), press, self.on_click)
    }
}

/// Visual kind of an `EfPill`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PillKind {
    /// Ceramic pill with a dark disc and an outer plate ring.
    Confirm,
    /// Translucent dark pill with a light disc.
    Cancel,
    /// Ceramic pill with a red disc and an outer red ring.
    Danger,
}

/// Confirm-bar pill: a hairline, the label and a glyph disc carrying `icon` at the right. A tab
/// stop whose `Enter` / `Space` calls the click handler.
#[derive(IntoElement)]
pub struct EfPill {
    id: ElementId,
    label: SharedString,
    icon: EndfieldIcon,
    kind: PillKind,
    on_click: Option<ClickHandler>,
}

impl EfPill {
    /// Creates a pill of `kind` with `label` and `icon` in its disc.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        icon: EndfieldIcon,
        kind: PillKind,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon,
            kind,
            on_click: None,
        }
    }

    /// Sets the click handler.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for EfPill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let (press, pressed) = motion::press_state(id.clone(), window, cx);
        let t = motion::toward(sub(&id, "hover"), hovered, SOFT_HOVER_MS, window, cx);

        let (plate, label_color, disc, glyph, ring) = match self.kind {
            PillKind::Confirm => (
                mix(ef.plate, ef.plate_hover, t),
                ef.plate_ink,
                ef.band,
                ef.on_dark,
                Some(ef.plate),
            ),
            PillKind::Cancel => (
                mix(ef.chip_fill, ef.control_hover, t),
                ef.on_dark,
                ef.on_dark,
                ef.band,
                None,
            ),
            PillKind::Danger => (
                mix(ef.plate, ef.plate_hover, t),
                ef.plate_ink,
                ef.danger,
                Ef::dark().ink,
                Some(ef.danger),
            ),
        };

        let mut root = div()
            .id(id.clone())
            .relative()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .h(px(PILL_H))
            .min_w(px(PILL_MIN_W))
            .pl(px(PILL_PAD_LEFT))
            .pr(px(PILL_PAD_RIGHT))
            .rounded(px(PILL_RADIUS))
            .bg(plate);
        if let Some(ring) = ring {
            root = root.child(
                div()
                    .absolute()
                    .top(px(-PILL_RING_OUTSET))
                    .left(px(-PILL_RING_OUTSET))
                    .right(px(-PILL_RING_OUTSET))
                    .bottom(px(-PILL_RING_OUTSET))
                    .rounded_full()
                    .border_1()
                    .border_color(ring),
            );
        }
        root = root
            .child(
                div()
                    .flex_1()
                    .min_w(px(PILL_LINE_MIN))
                    .h(px(1.0))
                    .bg(label_color)
                    .opacity(pill_line_alpha(t)),
            )
            .child(
                ef_text(EfText::RowLabel, self.label, label_color, cx)
                    .flex_none()
                    .whitespace_nowrap()
                    .ml(px(PILL_LINE_GAP))
                    .mr(px(PILL_DISC_GAP)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(PILL_DISC))
                    .rounded_full()
                    .bg(disc)
                    .child(endfield_icon(self.icon, PILL_ICON, glyph)),
            );
        if pressed {
            root = root.opacity(PRESSED_ALPHA);
        }
        let root = focusable(root, id, true, activation(self.on_click.clone()), window, cx);
        track_press(track_hover(root, hover), press, self.on_click)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct ButtonMetrics {
    height: f32,
    text: EfText,
    /// Padding-x of the dark and danger capsules.
    dark_pad: f32,
    /// Icon size of the dark and danger capsules (half the height).
    dark_icon: f32,
    /// Padding-x of `Text`.
    text_pad: f32,
}

fn button_metrics(size: ButtonSize) -> ButtonMetrics {
    let (height, text, dark_pad, text_pad) = match size {
        ButtonSize::Small => (26.0, EfText::ButtonSm, 11.0, 11.0),
        ButtonSize::Regular => (32.0, EfText::Button, 14.0, 16.0),
        ButtonSize::Large => (40.0, EfText::ButtonLg, 18.0, 22.0),
    };
    ButtonMetrics {
        height,
        text,
        dark_pad,
        dark_icon: DARK_ICON_PER_HEIGHT * height,
        text_pad,
    }
}

/// Minimum width of a button `height` high: 2.4 heights for a capsule, 64 for `Text`.
fn min_width(kind: ButtonKind, height: f32) -> f32 {
    if kind == ButtonKind::Text {
        TEXT_MIN_WIDTH
    } else {
        MIN_WIDTH_PER_HEIGHT * height
    }
}

/// Measures of a capsule `h` high: the game's 61 px capsule scaled by `h / 61`, whole pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct CapsuleMeasures {
    /// Corner radius of the plate.
    radius: f32,
    /// Left padding of an action capsule.
    pad: f32,
    /// Label to medallion.
    gap: f32,
    /// Medallion diameter.
    disc: f32,
    /// Medallion to the right end.
    end: f32,
    /// Icon size in the medallion.
    glyph: f32,
    /// Inset of the inner ring.
    inset: f32,
    /// Corner radius of the inner ring.
    ring_radius: f32,
    /// Start of the rule from the left end.
    rule_x: f32,
    rule_max: f32,
    rule_min: f32,
    /// Rule end to label.
    rule_gap: f32,
}

fn capsule_measures(h: f32) -> CapsuleMeasures {
    let game = |measure: f32| (measure * h / GAME_H).round();
    let disc = game(GAME_DISC);
    let inset = game(GAME_INSET);
    CapsuleMeasures {
        radius: h / 2.0,
        pad: (PAD_PER_HEIGHT * h).round(),
        gap: game(GAME_GAP),
        disc,
        end: ((h - disc) / 2.0 + 1.0).round(),
        glyph: (GLYPH_PER_DISC * disc).round(),
        inset,
        ring_radius: (h - 2.0 * inset) / 2.0,
        rule_x: game(GAME_RULE_X),
        rule_max: game(GAME_RULE_MAX),
        rule_min: game(GAME_RULE_MIN),
        rule_gap: game(GAME_RULE_GAP),
    }
}

/// Colours of a capsule: plate fill, optional 1 px rim, inner ring (and rule), label ink.
#[derive(Clone, Copy, PartialEq, Debug)]
struct CapsuleLook {
    fill: Hsla,
    rim: Option<Hsla>,
    ring: Hsla,
    ink: Hsla,
}

/// `Primary` (yellow, its hover is a veil over a fixed fill) or `Light` (white) at hover `t`.
fn action_look(ef: &Ef, primary: bool, t: f32) -> CapsuleLook {
    if primary {
        CapsuleLook {
            fill: ef.yellow_bar,
            rim: None,
            ring: ef.ring_on_yellow,
            ink: ef.on_yellow,
        }
    } else {
        CapsuleLook {
            fill: mix(ef.capsule, ef.capsule_hover, t),
            rim: Some(ef.capsule_rim),
            ring: ef.capsule_ring,
            ink: ef.capsule_ink,
        }
    }
}

/// `Secondary` (dark) or `Danger` (red, white label) capsule at hover `t`.
fn dark_look(ef: &Ef, danger: bool, t: f32) -> CapsuleLook {
    if danger {
        CapsuleLook {
            fill: mix(ef.danger_deep, ef.danger, t),
            rim: None,
            ring: ef.row_line,
            ink: Ef::dark().ink,
        }
    } else {
        CapsuleLook {
            fill: mix(ef.pill, ef.pill_hover, t),
            rim: None,
            ring: ef.pill_ring,
            ink: ef.on_dark,
        }
    }
}

/// `Secondary` at hover `t`, `selected` (0..=1) of the way from its dark look to the chosen state
/// of a set: the active cell of `EfSegmented` with an inner ring, i.e. `Light`'s colours (fill
/// `capsule` to `capsule_hover`, `capsule_rim` rim, `capsule_ring` ring, `capsule_ink` label).
/// The rim fades in with `selected`.
fn secondary_look(ef: &Ef, t: f32, selected: f32) -> CapsuleLook {
    let rest = dark_look(ef, false, t);
    if selected.is_nan() || selected <= 0.0 {
        return rest;
    }
    let chosen = action_look(ef, false, t);
    CapsuleLook {
        fill: mix(rest.fill, chosen.fill, selected),
        rim: chosen.rim.map(|rim| rim.opacity(selected)),
        ring: mix(rest.ring, chosen.ring, selected),
        ink: mix(rest.ink, chosen.ink, selected),
    }
}

/// Medallion glyph of an action capsule and its colour: the given icon, else `Check` on
/// `Primary` and `ChevronRight` on `Light`; yellow on the yellow capsule, white on the white one.
fn medallion_glyph(ef: &Ef, primary: bool, icon: Option<EndfieldIcon>) -> (EndfieldIcon, Hsla) {
    if primary {
        (icon.unwrap_or(EndfieldIcon::Check), ef.yellow_bar)
    } else {
        (icon.unwrap_or(EndfieldIcon::ChevronRight), ef.capsule)
    }
}

/// One-line capsule label that never shrinks, dimmed while busy.
fn capsule_label(style: EfText, text: SharedString, ink: Hsla, busy: bool, cx: &App) -> Div {
    let label = ef_text(style, text, ink, cx).flex_none().whitespace_nowrap();
    if busy { label.opacity(BUSY_ALPHA) } else { label }
}

/// The 1 px inner ring, `inset` inside every edge and concentric with the plate.
fn inner_ring(m: &CapsuleMeasures, color: Hsla) -> Div {
    div()
        .absolute()
        .top(px(m.inset))
        .left(px(m.inset))
        .right(px(m.inset))
        .bottom(px(m.inset))
        .rounded(px(m.ring_radius))
        .border_1()
        .border_color(color)
}

/// Flex spacer between the left padding and the label of an action capsule `h` high, holding
/// the rule: a 1 px line from `rule_x`, at most `rule_max` long, ending `rule_gap` before the
/// label, with a 1 x 3 tick on each end pixel (the rule's side borders).
///
/// The rule lives in an absolute wrapping row, so it never widens a capsule sized to its
/// content. A full-height strut opens that row: when the rule (at least `rule_min`) does not fit
/// beside it, it wraps onto a second row below the spacer, where the spacer's clip hides it.
fn rule_spacer(m: &CapsuleMeasures, h: f32, color: Hsla) -> Div {
    let rule = div()
        .relative()
        .flex_1()
        .min_w(px(m.rule_min))
        .max_w(px(m.rule_max))
        .h(px(RULE_TICK))
        .ml(px(m.rule_x - m.pad))
        .mr(px(m.rule_gap))
        .border_l_1()
        .border_r_1()
        .border_color(color)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px((RULE_TICK - 1.0) / 2.0))
                .h(px(1.0))
                .bg(color),
        );
    div().relative().flex_1().h(px(h)).overflow_hidden().child(
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .content_start()
            .items_center()
            .child(div().w(px(0.0)).h(px(h)))
            .child(rule),
    )
}

/// `0 2px 4px` lift shadow under an action capsule or a round light button.
fn lift_shadow(color: Hsla) -> BoxShadow {
    BoxShadow::new(px(0.0), px(LIFT_Y), color).blur_radius(px(LIFT_BLUR))
}

/// Layer over the whole plate, same corner radius, filled with `color`.
fn veil(radius: f32, color: Hsla) -> Div {
    div().absolute().inset_0().rounded(px(radius)).bg(color)
}

/// The plate's 1 px edge, drawn as a layer so the content and the veils keep the outer box.
fn rim(radius: f32, color: Hsla) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_1()
        .border_color(color)
}

fn icon_button_metrics(kind: IconButtonKind, big: bool) -> (f32, f32) {
    if big {
        (44.0, 20.0)
    } else if kind == IconButtonKind::Back {
        (30.0, 14.0)
    } else {
        (30.0, 15.0)
    }
}

fn glyph_icon(kind: IconButtonKind, icon: EndfieldIcon) -> EndfieldIcon {
    match kind {
        IconButtonKind::Back => EndfieldIcon::ChevronLeft,
        IconButtonKind::Close => EndfieldIcon::Close,
        IconButtonKind::Dark | IconButtonKind::On | IconButtonKind::Light => icon,
    }
}

fn pill_line_alpha(t: f32) -> f32 {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    PILL_LINE_REST * (1.0 - t) + PILL_LINE_HOVER * t
}

fn sub(id: &ElementId, name: &'static str) -> ElementId {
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

fn track_hover(el: Stateful<Div>, hover: Entity<bool>) -> Stateful<Div> {
    el.on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx))
}

/// What `Enter` / `Space` on a focused button does: calls `on_click` as a keyboard click.
fn activation(on_click: Option<ClickHandler>) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| {
        if let Some(handler) = &on_click {
            handler(&ClickEvent::default(), window, cx);
        }
    }
}

fn track_press(
    el: Stateful<Div>,
    press: Entity<bool>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let down = press.clone();
    let up = press.clone();
    let el = el
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| set_flag(&down, true, cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| set_flag(&up, false, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| set_flag(&press, false, cx));
    match on_click {
        Some(handler) => el.on_click(move |event, window, cx| handler(event, window, cx)),
        None => el,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_text_and_padding_follow_the_size() {
        for (size, height, text, dark_pad, dark_icon, text_pad) in [
            (ButtonSize::Small, 26.0, EfText::ButtonSm, 11.0, 13.0, 11.0),
            (ButtonSize::Regular, 32.0, EfText::Button, 14.0, 16.0, 16.0),
            (ButtonSize::Large, 40.0, EfText::ButtonLg, 18.0, 20.0, 22.0),
        ] {
            assert_eq!(
                button_metrics(size),
                ButtonMetrics {
                    height,
                    text,
                    dark_pad,
                    dark_icon,
                    text_pad,
                }
            );
        }
    }

    #[test]
    fn capsules_are_at_least_2_4_heights_wide_and_text_keeps_64() {
        for kind in [
            ButtonKind::Primary,
            ButtonKind::Secondary,
            ButtonKind::Light,
            ButtonKind::Danger,
        ] {
            for (h, min) in [(26.0, 62.4), (32.0, 76.8), (40.0, 96.0)] {
                assert!((min_width(kind, h) - min).abs() < 1e-3, "{kind:?} at {h}");
            }
        }
        assert_eq!(min_width(ButtonKind::Text, 26.0), 64.0);
        assert_eq!(min_width(ButtonKind::Text, 40.0), 64.0);
    }

    #[test]
    fn capsule_measures_match_the_table_by_height() {
        // pad, gap, disc, end, glyph, inset, ring radius, rule_x, rule_max, rule_min, rule_gap
        for (h, row) in [
            (26.0, [10.0, 7.0, 16.0, 6.0, 10.0, 2.0, 11.0, 16.0, 43.0, 10.0, 6.0]),
            (32.0, [12.0, 8.0, 20.0, 7.0, 12.0, 3.0, 13.0, 20.0, 52.0, 13.0, 7.0]),
            (40.0, [15.0, 10.0, 25.0, 9.0, 15.0, 3.0, 17.0, 25.0, 66.0, 16.0, 9.0]),
        ] {
            let [pad, gap, disc, end, glyph, inset, ring_radius, rule_x, rule_max, rule_min, rule_gap] =
                row;
            assert_eq!(
                capsule_measures(h),
                CapsuleMeasures {
                    radius: h / 2.0,
                    pad,
                    gap,
                    disc,
                    end,
                    glyph,
                    inset,
                    ring_radius,
                    rule_x,
                    rule_max,
                    rule_min,
                    rule_gap,
                },
                "measures at {h}"
            );
        }
    }

    #[test]
    fn the_rule_starts_right_of_the_padding() {
        for h in [26.0, 32.0, 40.0] {
            let m = capsule_measures(h);
            assert!(m.rule_x > m.pad);
            assert!(m.rule_min <= m.rule_max);
        }
    }

    #[test]
    fn action_capsules_are_yellow_or_white_and_pinned() {
        for ef in [Ef::dark(), Ef::light()] {
            let primary = CapsuleLook {
                fill: ef.yellow_bar,
                rim: None,
                ring: ef.ring_on_yellow,
                ink: ef.on_yellow,
            };
            assert_eq!(action_look(ef, true, 0.0), primary);
            assert_eq!(action_look(ef, true, 1.0), primary);
            assert_eq!(
                action_look(ef, false, 0.0),
                CapsuleLook {
                    fill: ef.capsule,
                    rim: Some(ef.capsule_rim),
                    ring: ef.capsule_ring,
                    ink: ef.capsule_ink,
                }
            );
            assert_eq!(action_look(ef, false, 1.0).fill, ef.capsule_hover);
        }
        for (primary, t) in [(true, 0.5), (false, 0.0), (false, 0.5), (false, 1.0)] {
            assert_eq!(
                action_look(Ef::dark(), primary, t),
                action_look(Ef::light(), primary, t)
            );
        }
    }

    #[test]
    fn dark_and_danger_capsules_run_their_fill_pairs_and_are_pinned() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(
                dark_look(ef, false, 0.0),
                CapsuleLook {
                    fill: ef.pill,
                    rim: None,
                    ring: ef.pill_ring,
                    ink: ef.on_dark,
                }
            );
            assert_eq!(dark_look(ef, false, 1.0).fill, ef.pill_hover);
            assert_eq!(
                dark_look(ef, true, 0.0),
                CapsuleLook {
                    fill: ef.danger_deep,
                    rim: None,
                    ring: ef.row_line,
                    ink: Ef::dark().ink,
                }
            );
            assert_eq!(dark_look(ef, true, 1.0).fill, ef.danger);
        }
        for (danger, t) in [(false, 0.5), (true, 0.5)] {
            assert_eq!(dark_look(Ef::dark(), danger, t), dark_look(Ef::light(), danger, t));
        }
    }

    #[test]
    fn selected_secondary_fades_into_the_segmented_active_cell_with_a_ring() {
        for ef in [Ef::dark(), Ef::light()] {
            for t in [0.0, 0.5, 1.0] {
                assert_eq!(secondary_look(ef, t, 0.0), dark_look(ef, false, t));
                assert_eq!(secondary_look(ef, t, f32::NAN), dark_look(ef, false, t));
                assert_eq!(secondary_look(ef, t, 1.0), action_look(ef, false, t));
            }
            assert_eq!(
                secondary_look(ef, 0.0, 1.0),
                CapsuleLook {
                    fill: ef.capsule,
                    rim: Some(ef.capsule_rim),
                    ring: ef.capsule_ring,
                    ink: ef.capsule_ink,
                }
            );
            assert_eq!(secondary_look(ef, 1.0, 1.0).fill, ef.capsule_hover);
            let half = secondary_look(ef, 0.0, 0.5);
            assert_eq!(half.fill, mix(ef.pill, ef.capsule, 0.5));
            assert_eq!(half.ring, mix(ef.pill_ring, ef.capsule_ring, 0.5));
            assert_eq!(half.ink, mix(ef.on_dark, ef.capsule_ink, 0.5));
            assert_eq!(half.rim, Some(ef.capsule_rim.opacity(0.5)));
        }
    }

    #[test]
    fn medallion_shows_the_given_icon_or_the_kind_default() {
        let ef = Ef::dark();
        assert_eq!(
            medallion_glyph(ef, true, None),
            (EndfieldIcon::Check, ef.yellow_bar)
        );
        assert_eq!(
            medallion_glyph(ef, false, None),
            (EndfieldIcon::ChevronRight, ef.capsule)
        );
        assert_eq!(
            medallion_glyph(ef, true, Some(EndfieldIcon::Plus)),
            (EndfieldIcon::Plus, ef.yellow_bar)
        );
        assert_eq!(
            medallion_glyph(ef, false, Some(EndfieldIcon::Export)),
            (EndfieldIcon::Export, ef.capsule)
        );
    }

    #[test]
    fn icon_button_sizes() {
        assert_eq!(icon_button_metrics(IconButtonKind::Dark, false), (30.0, 15.0));
        assert_eq!(icon_button_metrics(IconButtonKind::Back, false), (30.0, 14.0));
        assert_eq!(icon_button_metrics(IconButtonKind::Dark, true), (44.0, 20.0));
    }

    #[test]
    fn back_and_close_show_their_own_glyph() {
        assert_eq!(
            glyph_icon(IconButtonKind::Back, EndfieldIcon::Close),
            EndfieldIcon::ChevronLeft
        );
        assert_eq!(
            glyph_icon(IconButtonKind::Close, EndfieldIcon::ChevronLeft),
            EndfieldIcon::Close
        );
        assert_eq!(
            glyph_icon(IconButtonKind::Dark, EndfieldIcon::ChevronLeft),
            EndfieldIcon::ChevronLeft
        );
    }

    #[test]
    fn pill_line_brightens_on_hover() {
        assert_eq!(pill_line_alpha(0.0), 0.4);
        assert_eq!(pill_line_alpha(1.0), 0.706);
        assert_eq!(pill_line_alpha(f32::NAN), 0.4);
    }
}
