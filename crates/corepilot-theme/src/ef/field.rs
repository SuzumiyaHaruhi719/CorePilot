//! `ef::field` (see `design-system/API.md`): text input, dropdown and menu panel.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{POPUP_PRIORITY, h_flex, v_flex};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    AnyElement, Anchor, App, Bounds, BoxShadow, ContentMask, Div, Element, ElementId, Entity,
    FocusHandle, Focusable as _, GlobalElementId, Hsla, InspectorElementId,
    InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke, LayoutId, MouseButton,
    ParentElement as _, Path, PathBuilder, Pixels, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Window, anchored, canvas, deferred, div, point, px,
    size,
};

use crate::ef::focus::{self, FocusMark};
use crate::ef::motion::{self, WipeFrom, dur};
use crate::ef::shape;
use crate::ef::tokens::Ef;
use crate::ef::typo::{EfText, EfTextExt as _, ef_text};
use crate::icons::{EndfieldIcon, endfield_icon};

type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type Action = Rc<dyn Fn(&mut Window, &mut App)>;

const DISABLED_OPACITY: f32 = 0.502;
const INPUT_H: f32 = 32.0;
const INPUT_PAD_X: f32 = 10.0;
const INPUT_ICON: f32 = 14.0;
/// Diameter of the clean disc of an `EfInput`.
const CLEAN_DISC: f32 = 16.0;
/// Size of the `Close` glyph on the clean disc.
const CLEAN_GLYPH: f32 = 9.0;
/// Gap between the clean disc and the input's right end.
const CLEAN_RIGHT: f32 = 8.0;
/// Top of the clean disc: vertically centred in the input.
const CLEAN_TOP: f32 = (INPUT_H - CLEAN_DISC) / 2.0;
/// Growth of the input's right padding while the clean disc shows.
const CLEAN_ROOM: f32 = 24.0;
const LINE_H: f32 = 2.0;
const PART_GAP: f32 = 8.0;
/// 1 px edge of the dropdown capsule (it lies outside the padding).
const RIM: f32 = 1.0;
const DROPDOWN_H: f32 = 30.0;
const DROPDOWN_W: f32 = 160.0;
const DROPDOWN_RADIUS: f32 = 15.0;
const DROPDOWN_PAD_L: f32 = 16.0;
/// Distance of the caret's centre from the capsule's outer right end.
const DROPDOWN_CARET_CENTER: f32 = 17.0;
/// Right padding that puts the caret's centre `DROPDOWN_CARET_CENTER` px from the right end.
const DROPDOWN_PAD_R: f32 = DROPDOWN_CARET_CENTER - CARET_W / 2.0 - RIM;
const MENU_OFFSET: f32 = 2.0;
const CARET_W: f32 = 9.0;
const CARET_H: f32 = 5.0;
const MENU_RADIUS: f32 = 8.0;
const MENU_SHADOW_BLUR: f32 = 24.0;
const MENU_ROW_H: f32 = 30.0;
const MENU_PAD_X: f32 = 10.0;
const MENU_ITEM_PAD_X: f32 = 12.0;
const MENU_LABEL_PAD_Y: f32 = 8.0;
const MENU_ICON: f32 = 14.0;
const MENU_HOVER_BAR: f32 = 3.0;
const MENU_CHECK: f32 = 10.0;
const MENU_CHECK_RIGHT: f32 = 10.0;
const MENU_SEPARATOR_MARGIN: f32 = 4.0;
const MENU_HEADING_H: f32 = 24.0;
const MENU_ITEM_RISE: f32 = 4.0;

fn sub(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

fn track_hover(hover: Entity<bool>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |hovered, _, cx| {
        let hovered = *hovered;
        hover.update(cx, |value, cx| {
            if *value != hovered {
                *value = hovered;
                cx.notify();
            }
        });
    }
}

fn set_flag(flag: &Entity<bool>, on: bool, cx: &mut App) {
    flag.update(cx, |value, cx| {
        if *value != on {
            *value = on;
            cx.notify();
        }
    });
}

/// Sets `press` while the left button is held on `el`; any release clears it at once.
fn track_press(el: Stateful<Div>, press: Entity<bool>) -> Stateful<Div> {
    let down = press.clone();
    let up = press.clone();
    el.on_mouse_down(MouseButton::Left, move |_, _, cx| set_flag(&down, true, cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| set_flag(&up, false, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| set_flag(&press, false, cx))
}

/// Veil (`design-system/R3-CONTROLS.md` 3): absolute, inset 0, rounded like its parent.
fn veil(color: Hsla, radius: f32) -> Div {
    div().absolute().inset_0().rounded(px(radius)).bg(color)
}

/// A caller width in px: finite values clamp at 0, non-finite values are rejected.
fn finite_width(px: f32) -> Option<f32> {
    px.is_finite().then(|| px.max(0.0))
}

/// `// LABEL` caption text of menu label rows and headings.
fn caption(label: &str) -> SharedString {
    SharedString::from(format!("// {label}"))
}

/// One of the input field's own parts (placeholder, base line, clean disc) at `DISABLED_OPACITY`
/// while the field is disabled. The kit dims the text and the leading icon itself, so the
/// field's root is never dimmed and nothing is dimmed twice.
fn dimmed<E: Styled>(part: E, disabled: bool) -> E {
    if disabled {
        part.opacity(DISABLED_OPACITY)
    } else {
        part
    }
}

/// Fill of the input's well: `well`, at `DISABLED_OPACITY` while the field is disabled (the
/// well is the root's own fill, so it is dimmed in its colour, not through the root's opacity).
fn well_fill(ef: &Ef, disabled: bool) -> Hsla {
    if disabled {
        ef.well.opacity(DISABLED_OPACITY)
    } else {
        ef.well
    }
}

/// x of the input text start: side padding, plus the leading icon and its gap.
fn input_text_x(has_icon: bool) -> f32 {
    if has_icon {
        INPUT_PAD_X + INPUT_ICON + PART_GAP
    } else {
        INPUT_PAD_X
    }
}

/// Right padding of the input text: the side padding, grown by `CLEAN_ROOM` while the clean
/// disc shows.
fn input_pad_right(clean_disc: bool) -> f32 {
    if clean_disc {
        INPUT_PAD_X + CLEAN_ROOM
    } else {
        INPUT_PAD_X
    }
}

/// Label ink of a menu item: `danger` wins over the checked `yellow_bar`; `on_dark` otherwise.
fn item_ink(ef: &Ef, danger: bool, checked: bool) -> Hsla {
    if danger {
        ef.danger
    } else if checked {
        ef.yellow_bar
    } else {
        ef.on_dark
    }
}

/// Right padding of a menu item: a checked item's check icon ends 10 px from the right edge.
fn item_pad_right(checked: bool) -> f32 {
    if checked {
        MENU_CHECK_RIGHT
    } else {
        MENU_ITEM_PAD_X
    }
}

/// Base and apex rows of a caret flipped vertically by `flip` (0 points down, 1 points up).
fn caret_rows(top: f32, height: f32, flip: f32) -> (f32, f32) {
    let f = if flip.is_finite() { flip.clamp(0.0, 1.0) } else { 0.0 };
    (top + height * f, top + height * (1.0 - f))
}

fn usable(bounds: Bounds<Pixels>) -> Option<(f32, f32, f32, f32)> {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let finite = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
    (finite && w >= 1.0 && h >= 1.0).then_some((x, y, w, h))
}

fn flipped_caret_path(bounds: Bounds<Pixels>, flip: f32) -> Option<Path<Pixels>> {
    let (x, y, w, h) = usable(bounds)?;
    let (base, apex) = caret_rows(y, h, flip);
    if (apex - base).abs() < 0.5 {
        return None;
    }
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(x), px(base)));
    builder.line_to(point(px(x + w), px(base)));
    builder.line_to(point(px(x + w * 0.5), px(apex)));
    builder.close();
    builder.build().ok()
}

fn paint_caret(window: &mut Window, bounds: Bounds<Pixels>, flip: f32, color: Hsla) {
    let path = if flip <= 0.0 {
        shape::caret_path(bounds)
    } else {
        flipped_caret_path(bounds, flip)
    };
    if let Some(path) = path {
        window.paint_path(path, color);
    }
}

/// An arrow key that moves focus in a menu (or opens a dropdown).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Arrow {
    Up,
    Down,
}

/// The arrow `keystroke` is when it is `Up` or `Down` pressed without a modifier.
fn arrow(keystroke: &Keystroke) -> Option<Arrow> {
    if keystroke.modifiers.modified() {
        return None;
    }
    match keystroke.key.as_str() {
        "up" => Some(Arrow::Up),
        "down" => Some(Arrow::Down),
        _ => None,
    }
}

/// The clean disc of an `EfInput`: a 16 px `pill` disc with a 9 px `Close` glyph, 8 px from the
/// right end and vertically centred. A click, `Enter` or `Space` empties the input and gives it
/// focus; while the field is disabled the disc is dimmed, inert and not a tab stop.
fn clean_disc(
    input_id: &ElementId,
    state: &Entity<InputState>,
    ef: &Ef,
    disabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = sub(input_id, "clean");
    let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
    let hover_t = motion::toward(
        id.clone(),
        hovered && !disabled,
        dur::HOVER_COLOR,
        window,
        cx,
    );
    let disc = div()
        .id(id.clone())
        .absolute()
        .top(px(CLEAN_TOP))
        .right(px(CLEAN_RIGHT))
        .w(px(CLEAN_DISC))
        .h(px(CLEAN_DISC))
        .rounded(px(CLEAN_DISC / 2.0))
        .flex()
        .items_center()
        .justify_center()
        .bg(motion::mix(ef.pill, ef.pill_hover, hover_t))
        .child(endfield_icon(EndfieldIcon::Close, CLEAN_GLYPH, ef.on_dark));
    let disc = dimmed(disc, disabled);
    let clean: Action = {
        let state = state.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            state.update(cx, |state, cx| {
                state.clean(window, cx);
                state.focus(window, cx);
            });
        })
    };
    let activate = clean.clone();
    let disc = focus::focusable(
        disc,
        id,
        !disabled,
        move |window, cx| activate(window, cx),
        window,
        cx,
    );
    if disabled {
        return disc;
    }
    disc.cursor_pointer()
        .on_hover(track_hover(hover))
        .on_click(move |_, window, cx| clean(window, cx))
}

/// Text input bound to a GPUI Kit `InputState`.
#[derive(IntoElement)]
pub struct EfInput {
    id: ElementId,
    state: Entity<InputState>,
    placeholder: Option<SharedString>,
    leading: Option<EndfieldIcon>,
    width: Option<f32>,
    dark: bool,
    cleanable: bool,
    disabled: bool,
}

impl EfInput {
    /// Creates an input bound to `state`.
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            placeholder: None,
            leading: None,
            width: None,
            dark: false,
            cleanable: false,
            disabled: false,
        }
    }

    /// Text shown in `ink_muted` while the input is empty.
    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    /// 14 px icon before the text.
    pub fn leading(mut self, icon: EndfieldIcon) -> Self {
        self.leading = Some(icon);
        self
    }

    /// Fixed width in px (fills the parent otherwise).
    pub fn width(mut self, px: f32) -> Self {
        self.width = finite_width(px);
        self
    }

    /// Takes every colour from `Ef::dark()` instead of the active mode (for dark-only surfaces).
    pub fn dark(mut self, pinned: bool) -> Self {
        self.dark = pinned;
        self
    }

    /// While the text is not empty, a 16 px disc with a `Close` glyph sits 8 px from the right
    /// end; a click on it (or `Enter` / `Space` while it has focus) empties the input and gives
    /// it focus. The text's right padding grows by 24 px while the disc shows.
    pub fn cleanable(mut self, on: bool) -> Self {
        self.cleanable = on;
        self
    }

    /// Disables the kit input (forwarded every render), which dims its text and leading icon;
    /// the field's own parts (well, base line, placeholder, clean disc) draw at opacity 0.502,
    /// its root is not dimmed, and it is not a tab stop.
    pub fn disabled(mut self, on: bool) -> Self {
        self.disabled = on;
        self
    }
}

impl RenderOnce for EfInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = if self.dark { Ef::dark() } else { Ef::of(cx) };
        let disabled = self.disabled;
        let (handle, empty, state_placeholder) = {
            let state = self.state.read(cx);
            (
                state.focus_handle(cx),
                state.text().len() == 0,
                !state.presentation().placeholder().is_empty(),
            )
        };
        let focused = handle.is_focused(window) && !disabled;
        // The kit input is a tab stop of its own. `tab_stop` writes the window's shared focus map,
        // so a disabled field leaves the tab order and an enabled one returns to it.
        if handle.tab_stop == disabled {
            handle.tab_stop(!disabled);
        }
        if self.placeholder.is_some() && state_placeholder {
            self.state.update(cx, |state, cx| {
                state.set_placeholder(SharedString::default(), window, cx)
            });
        }
        let clean = self.cleanable && !empty;

        let mut root = div()
            .relative()
            .h(px(INPUT_H))
            .bg(well_fill(ef, disabled));
        root = match self.width {
            Some(width) => root.w(px(width)),
            None => root.w_full(),
        };
        if let Some(text) = self.placeholder.clone().filter(|_| empty) {
            root = root.child(dimmed(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(input_text_x(self.leading.is_some())))
                    .right(px(INPUT_PAD_X))
                    .flex()
                    .items_center()
                    .child(ef_text(EfText::Body, text, ef.ink_muted, cx).truncate()),
                disabled,
            ));
        }

        let mut input = Input::new(&self.state)
            .appearance(false)
            .disabled(disabled)
            .size_full()
            .pl(px(INPUT_PAD_X))
            .pr(px(input_pad_right(clean)))
            .py(px(0.0))
            .gap(px(PART_GAP))
            .ef_text(EfText::Body, cx)
            .text_color(ef.ink);
        if let Some(icon) = self.leading {
            input = input.prefix(endfield_icon(icon, INPUT_ICON, ef.ink_secondary));
        }
        if let Some(text) = self.placeholder {
            input = input.aria_label(text);
        }
        root = root.child(input).child(dimmed(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(LINE_H))
                .bg(ef.line_strong),
            disabled,
        ));
        if focused {
            let underline = if ef.dark { ef.yellow_line } else { ef.ink };
            root = root.child(motion::wipe(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(LINE_H))
                    .bg(underline),
                sub(&self.id, "focus"),
                WipeFrom::Left,
                dur::PAGE,
                0,
                cx,
            ));
        }
        if clean {
            root = root.child(clean_disc(&self.id, &self.state, ef, disabled, window, cx));
        }
        root
    }
}

/// Life of a dropdown's own menu across frames: whether it was drawn in the last frame (shown or
/// leaving) and the generation that keys its `motion::presence`. A fresh open starts a new
/// generation, so its `presence` is a first mount (at rest at once; the menu's own wipe and
/// cascade stay its entrance); a reopen while the menu still leaves keeps the generation and
/// turns back from the amount reached.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct MenuLife {
    drawn: bool,
    generation: u64,
}

impl MenuLife {
    /// Generation to key this frame's `presence` with; `None` when there is no menu at all.
    fn generation_for(self, open: bool) -> Option<u64> {
        if self.drawn {
            Some(self.generation)
        } else if open {
            Some(self.generation.wrapping_add(1))
        } else {
            None
        }
    }

    /// Life after a frame keyed with `generation` that drew the menu (`drawn`) or not.
    fn after(self, generation: Option<u64>, drawn: bool) -> Self {
        Self {
            drawn: drawn && generation.is_some(),
            generation: generation.unwrap_or(self.generation),
        }
    }
}

/// The handler a pick of `index` goes to in a dropdown showing `selected`: `on_change` for
/// another option, `on_reselect` for the selected one.
fn pick_handler<'a>(
    index: usize,
    selected: usize,
    on_change: &'a Option<IndexHandler>,
    on_reselect: &'a Option<IndexHandler>,
) -> Option<&'a IndexHandler> {
    if index == selected {
        on_reselect.as_ref()
    } else {
        on_change.as_ref()
    }
}

/// Single-choice dropdown.
#[derive(IntoElement)]
pub struct EfDropdown {
    id: ElementId,
    options: Vec<SharedString>,
    selected: usize,
    width: f32,
    on_change: Option<IndexHandler>,
    on_reselect: Option<IndexHandler>,
    disabled: bool,
}

impl EfDropdown {
    /// Creates a dropdown over `options` showing `selected`.
    pub fn new(id: impl Into<ElementId>, options: Vec<SharedString>, selected: usize) -> Self {
        Self {
            id: id.into(),
            options,
            selected,
            width: DROPDOWN_W,
            on_change: None,
            on_reselect: None,
            disabled: false,
        }
    }

    /// Field and menu width in px (default 160).
    pub fn width(mut self, px: f32) -> Self {
        self.width = finite_width(px).unwrap_or(DROPDOWN_W);
        self
    }

    /// Called with the picked option index when it differs from `selected`.
    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Called with `selected` when the user picks the option that is already selected; without
    /// it such a pick only closes the menu.
    pub fn on_reselect(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_reselect = Some(Rc::new(f));
        self
    }

    /// Dims the dropdown and ignores input.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }
}

impl RenderOnce for EfDropdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let id = self.id;
        let disabled = self.disabled;
        let width = self.width;
        let field_id = sub(&id, "field");

        let open_state = window.use_keyed_state(sub(&id, "open"), cx, |_, _| false);
        let pending = window.use_keyed_state(sub(&id, "pending"), cx, |_, _| false);
        let life_state = window.use_keyed_state(sub(&id, "life"), cx, |_, _| MenuLife::default());
        let anchor = window
            .use_keyed_state(sub(&id, "bounds"), cx, |_, _| {
                Rc::new(Cell::new(Bounds::<Pixels>::default()))
            })
            .read(cx)
            .clone();
        let mut open = *open_state.read(cx);
        if disabled && open {
            open_state.update(cx, |value, _| *value = false);
            open = false;
        }

        let (hover, hovered) = motion::hover_state(field_id.clone(), window, cx);
        let (press, pressed) = motion::press_state(field_id.clone(), window, cx);
        let hover_t = motion::toward(
            field_id.clone(),
            hovered && !disabled,
            dur::HOVER_COLOR,
            window,
            cx,
        );
        let flip = motion::toward(sub(&id, "caret"), open, dur::CARET, window, cx);
        let caret = ef.capsule_ink;
        let value = self.options.get(self.selected).cloned().unwrap_or_default();

        let mut field = h_flex()
            .id(field_id.clone())
            .relative()
            .size_full()
            .gap(px(PART_GAP))
            .pl(px(DROPDOWN_PAD_L))
            .pr(px(DROPDOWN_PAD_R))
            .rounded(px(DROPDOWN_RADIUS))
            .bg(motion::mix(ef.capsule, ef.capsule_hover, hover_t))
            .border_1()
            .border_color(ef.capsule_rim)
            .child(
                ef_text(EfText::Tab, value, ef.capsule_ink, cx)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| paint_caret(window, bounds, flip, caret),
                )
                .flex_none()
                .w(px(CARET_W))
                .h(px(CARET_H)),
            );
        if pressed && !disabled {
            field = field.child(veil(ef.press_veil, DROPDOWN_RADIUS));
        }
        // Opening (a click, `Enter`, `Space` or `Down`) also sets the pending flag: the first
        // render of the open menu moves focus to its checked row and clears it.
        let open_menu: Action = {
            let open_state = open_state.clone();
            let pending = pending.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                set_flag(&pending, true, cx);
                set_flag(&open_state, true, cx);
            })
        };
        let activate = open_menu.clone();
        field = focus::focusable(
            field,
            field_id.clone(),
            !disabled,
            move |window, cx| activate(window, cx),
            window,
            cx,
        );
        if !disabled {
            let arrow_open = open_menu.clone();
            field = track_press(field.cursor_pointer().on_hover(track_hover(hover)), press)
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if arrow(&event.keystroke) == Some(Arrow::Down) {
                        cx.stop_propagation();
                        arrow_open(window, cx);
                    }
                });
            if !open {
                field = field.on_click(move |_, window, cx| open_menu(window, cx));
            }
        }

        let target = anchor.get();
        let mut root = div()
            .id(id.clone())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(DROPDOWN_H))
            .child(
                canvas(move |bounds, _, _| anchor.set(bounds), |_, _, _, _| ())
                    .absolute()
                    .inset_0(),
            )
            .child(field);

        let life = *life_state.read(cx);
        let generation = if disabled {
            None
        } else {
            life.generation_for(open)
        };
        let amount = generation.and_then(|generation| {
            motion::presence(
                sub(&id, format!("menu-{generation}")),
                open,
                dur::LEAVE,
                window,
                cx,
            )
        });
        let settled = life.after(generation, amount.is_some());
        if settled != life {
            life_state.update(cx, |value, _| *value = settled);
        }
        if disabled {
            return root.opacity(DISABLED_OPACITY);
        }
        let Some(amount) = amount else {
            return root;
        };

        let selected = self.selected;
        let items = self
            .options
            .into_iter()
            .enumerate()
            .map(|(index, option)| EfMenuItem::new(option).checked(index == selected))
            .collect();
        let mut menu = EfMenu::new(sub(&id, "menu"), items)
            .width(width)
            .presence(amount)
            .inert(!open);
        let mut layer = div().occlude();
        if open {
            // Closing by a pick or by `Escape` returns focus to the field's own tab stop.
            let field_focus = focus::handle(field_id, window, cx);
            let pick_state = open_state.clone();
            let pick_focus = field_focus.clone();
            let on_change = self.on_change;
            let on_reselect = self.on_reselect;
            menu = menu
                .on_pick(move |index, window, cx| {
                    set_flag(&pick_state, false, cx);
                    window.focus(&pick_focus, cx);
                    if let Some(handler) = pick_handler(index, selected, &on_change, &on_reselect)
                    {
                        handler(index, window, cx);
                    }
                })
                .focus_on_open(pending);
            let outside_state = open_state.clone();
            layer = layer.on_mouse_down_out(move |_, _, cx| set_flag(&outside_state, false, cx));
            root = root.on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    set_flag(&open_state, false, cx);
                    window.focus(&field_focus, cx);
                    cx.stop_propagation();
                }
            });
        }
        root.child(
            deferred(
                anchored()
                    .attach(target, Anchor::BottomLeft)
                    .anchor(Anchor::TopLeft)
                    .offset(point(px(0.0), px(MENU_OFFSET)))
                    .child(layer.child(menu)),
            )
            .with_priority(POPUP_PRIORITY),
        )
    }
}

/// Row kind of an `EfMenuItem`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuItemKind {
    /// A pickable row.
    Item,
    /// A 1 px rule.
    Separator,
    /// A `// LABEL` caption row.
    Heading,
}

/// One row of an `EfMenu`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EfMenuItem {
    /// Row kind.
    pub kind: MenuItemKind,
    /// Row label.
    pub label: SharedString,
    /// Optional 14 px icon before the label.
    pub icon: Option<EndfieldIcon>,
    /// Optional shortcut text at the right end.
    pub shortcut: Option<SharedString>,
    /// Destructive row, label in `danger`.
    pub danger: bool,
    /// Dimmed row that is never picked.
    pub disabled: bool,
    /// Current choice, marked by a yellow label and a check at the right end.
    pub checked: bool,
}

impl EfMenuItem {
    /// Creates a pickable row with `label`.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            kind: MenuItemKind::Item,
            label: label.into(),
            icon: None,
            shortcut: None,
            danger: false,
            disabled: false,
            checked: false,
        }
    }

    /// A 1 px rule, never picked.
    pub fn separator() -> Self {
        Self {
            kind: MenuItemKind::Separator,
            ..Self::new(SharedString::default())
        }
    }

    /// A `// LABEL` caption row, never picked.
    pub fn heading(label: impl Into<SharedString>) -> Self {
        Self {
            kind: MenuItemKind::Heading,
            ..Self::new(label)
        }
    }

    /// Sets the icon shown before the label.
    pub fn icon(mut self, icon: EndfieldIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the shortcut text shown at the right end.
    pub fn shortcut(mut self, text: impl Into<SharedString>) -> Self {
        self.shortcut = Some(text.into());
        self
    }

    /// Marks the row as destructive.
    pub fn danger(mut self, b: bool) -> Self {
        self.danger = b;
        self
    }

    /// Disables the row.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }

    /// Marks the row as the current choice.
    pub fn checked(mut self, b: bool) -> Self {
        self.checked = b;
        self
    }
}

/// True for an enabled `Item` row: the rows that are picked and are tab stops.
fn pickable(item: &EfMenuItem) -> bool {
    item.kind == MenuItemKind::Item && !item.disabled
}

/// The row that takes focus when a menu opens: the checked pickable row, else the first
/// pickable row; `None` when no row is pickable.
fn open_focus(items: &[EfMenuItem]) -> Option<usize> {
    items
        .iter()
        .position(|item| item.checked && pickable(item))
        .or_else(|| items.iter().position(pickable))
}

/// Where `arrow` moves focus from the row at `index`, over `rows` that hold `Some` for each
/// pickable row: the nearest pickable row above (`Up`) or below (`Down`); `None` at the first and
/// the last pickable row, where focus holds.
fn step<T>(rows: &[Option<T>], index: usize, arrow: Arrow) -> Option<&T> {
    match arrow {
        Arrow::Up => rows.get(..index)?.iter().rev().find_map(Option::as_ref),
        Arrow::Down => rows
            .get(index.saturating_add(1)..)?
            .iter()
            .find_map(Option::as_ref),
    }
}

/// Element id (and focus key) of the item row at `index` of the menu `menu`.
fn row_id(menu: &ElementId, index: usize) -> ElementId {
    sub(menu, format!("item-{index}"))
}

/// Amount of `EfMenu::presence`: clamped to 0..=1; a non-finite value is 1 (fully there).
fn presence_amount(t: f32) -> f32 {
    if t.is_finite() { t.clamp(0.0, 1.0) } else { 1.0 }
}

/// Mask of a top-down clip over `bounds` that shows `amount` of its height; `None` when less than
/// a pixel would show.
fn top_clip(bounds: Bounds<Pixels>, amount: f32) -> Option<Bounds<Pixels>> {
    let (x, y, w, h) = usable(bounds)?;
    let shown = h * amount;
    (shown >= 1.0).then(|| Bounds::new(point(px(x), px(y)), size(px(w), px(shown))))
}

/// Paint-time top-down clip of `EfMenu::presence`: the child keeps its layout (an anchored menu
/// never moves) and paints only the top `amount` share of its height.
struct TopClip {
    child: AnyElement,
    amount: f32,
}

impl Element for TopClip {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(mask) = top_clip(bounds, self.amount) {
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                self.child.paint(window, cx)
            });
        }
    }
}

/// Menu panel only: the caller mounts it, positions it and closes it. `on_pick` receives the
/// index into `items` (separators and headings keep their index but are never reported).
/// Every enabled item is a tab stop with the focus mark inside its edge: `Enter` or `Space`
/// picks it as a click does, `Up` and `Down` move focus to the previous and next enabled item
/// and hold at the first and the last one.
#[derive(IntoElement)]
pub struct EfMenu {
    id: ElementId,
    items: Vec<EfMenuItem>,
    label: Option<SharedString>,
    on_pick: Option<IndexHandler>,
    width: Option<f32>,
    presence: f32,
    inert: bool,
    pending: Option<Entity<bool>>,
}

impl EfMenu {
    /// Creates a menu panel listing `items`.
    pub fn new(id: impl Into<ElementId>, items: Vec<EfMenuItem>) -> Self {
        Self {
            id: id.into(),
            items,
            label: None,
            on_pick: None,
            width: None,
            presence: 1.0,
            inert: false,
            pending: None,
        }
    }

    /// Caption row `// LABEL` above the items.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = Some(text.into());
        self
    }

    /// Called with the index of the picked item.
    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }

    /// Fixed width in px (content-sized otherwise).
    pub fn width(mut self, px: f32) -> Self {
        self.width = finite_width(px);
        self
    }

    /// Amount `t` of a menu that enters or leaves through `motion::presence` (1 = fully there,
    /// the default): the panel draws at opacity `t`, clipped from the top to `t` of its height.
    pub fn presence(mut self, t: f32) -> Self {
        self.presence = presence_amount(t);
        self
    }

    /// No hover, no pick, no tab stop: a menu that is leaving (the dropdown's own menu, or one a
    /// view mounts itself, while it leaves).
    pub fn inert(mut self, on: bool) -> Self {
        self.inert = on;
        self
    }

    /// The dropdown's pending flag: while it is set, the render clears it and moves focus to the
    /// checked row (the first enabled row when none is checked).
    fn focus_on_open(mut self, pending: Entity<bool>) -> Self {
        self.pending = Some(pending);
        self
    }
}

/// What every row of one menu shares.
struct MenuRows {
    id: ElementId,
    on_pick: Option<IndexHandler>,
    inert: bool,
    /// Tab stop of each pickable row by row index, `None` for the other rows (all of them while
    /// the menu is inert).
    targets: Rc<[Option<FocusHandle>]>,
}

fn menu_row(
    rows: &MenuRows,
    index: usize,
    item: EfMenuItem,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ef = Ef::of(cx);
    let enter_id = sub(&rows.id, format!("enter-{index}"));
    let rise = (0.0, MENU_ITEM_RISE);
    match item.kind {
        MenuItemKind::Separator => {
            let rule = div()
                .relative()
                .w_full()
                .my(px(MENU_SEPARATOR_MARGIN))
                .h(px(1.0))
                .bg(ef.row_line);
            motion::enter_staggered(rule, enter_id, index, rise, 0, cx)
        }
        MenuItemKind::Heading => {
            let heading = h_flex()
                .relative()
                .w_full()
                .h(px(MENU_HEADING_H))
                .px(px(MENU_PAD_X))
                .child(ef_text(
                    EfText::Label,
                    caption(&item.label),
                    ef.on_dark_secondary,
                    cx,
                ));
            motion::enter_staggered(heading, enter_id, index, rise, 0, cx)
        }
        MenuItemKind::Item => {
            let row_id = row_id(&rows.id, index);
            let live = !item.disabled;
            let interactive = live && !rows.inert;
            let (hover, hovered) = motion::hover_state(row_id.clone(), window, cx);
            let hover_t = motion::toward(
                row_id.clone(),
                hovered && live,
                dur::HOVER_COLOR,
                window,
                cx,
            );
            let color = item_ink(ef, item.danger, item.checked);
            let mut row = h_flex()
                .id(row_id.clone())
                .relative()
                .w_full()
                .h(px(MENU_ROW_H))
                .pl(px(MENU_ITEM_PAD_X))
                .pr(px(item_pad_right(item.checked)))
                .gap(px(PART_GAP));
            if hover_t > 0.0 {
                row = row.child(veil(ef.row_hover, 0.0).opacity(hover_t)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(MENU_HOVER_BAR))
                        .bg(ef.yellow_line)
                        .opacity(hover_t),
                );
            }
            if let Some(icon) = item.icon {
                row = row.child(endfield_icon(icon, MENU_ICON, color));
            }
            row = row
                .child(
                    ef_text(EfText::Tab, item.label, color, cx)
                        .min_w_0()
                        .truncate(),
                )
                .child(div().flex_1());
            if let Some(shortcut) = item.shortcut {
                row = row.child(
                    ef_text(EfText::Chip, shortcut, ef.on_dark_secondary, cx).flex_none(),
                );
            }
            if item.checked {
                row = row.child(endfield_icon(EndfieldIcon::Check, MENU_CHECK, ef.yellow_bar));
            }
            if item.disabled {
                row = row.opacity(DISABLED_OPACITY);
            }
            let activate = rows.on_pick.clone();
            row = focus::focusable_with(
                row,
                row_id,
                interactive,
                FocusMark::Inside,
                move |window, cx| {
                    if let Some(on_pick) = &activate {
                        on_pick(index, window, cx);
                    }
                },
                window,
                cx,
            );
            if interactive {
                let targets = rows.targets.clone();
                row = row
                    .cursor_pointer()
                    .on_hover(track_hover(hover))
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        let Some(arrow) = arrow(&event.keystroke) else {
                            return;
                        };
                        cx.stop_propagation();
                        if let Some(target) = step(&targets, index, arrow) {
                            window.focus(target, cx);
                        }
                    });
                if let Some(on_pick) = rows.on_pick.clone() {
                    row = row.on_click(move |_, window, cx| on_pick(index, window, cx));
                }
            }
            motion::enter_staggered(row, enter_id, index, rise, 0, cx)
        }
    }
}

impl RenderOnce for EfMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let presence = self.presence;
        // Taken here, in the namespace of the rows' own `focusable_with` calls (`menu_row` runs
        // in this render), so each is the handle its row tracks.
        let targets: Rc<[Option<FocusHandle>]> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                (pickable(item) && !self.inert)
                    .then(|| focus::handle(row_id(&self.id, index), window, cx))
            })
            .collect();
        // First render of the dropdown's open menu: the checked row takes focus. The move is
        // deferred to the end of this effect cycle, as a focus change during a draw schedules no
        // frame: the next frame then shows the new focus (the field's mark goes away).
        if let Some(pending) = self.pending.filter(|pending| *pending.read(cx)) {
            pending.update(cx, |value, _| *value = false);
            let target = open_focus(&self.items).and_then(|index| targets.get(index)?.clone());
            if let Some(target) = target {
                window.defer(cx, move |window, cx| window.focus(&target, cx));
            }
        }
        let rows = MenuRows {
            targets,
            id: self.id,
            on_pick: self.on_pick,
            inert: self.inert,
        };
        let mut panel = v_flex()
            .occlude()
            .bg(Ef::dark().surface)
            .border_1()
            .border_color(ef.row_line)
            .rounded(px(MENU_RADIUS))
            .overflow_hidden()
            .shadow(vec![
                BoxShadow::new(px(0.0), px(0.0), ef.shadow).blur_radius(px(MENU_SHADOW_BLUR)),
            ]);
        if presence < 1.0 {
            panel = panel.opacity(presence);
        }
        if let Some(width) = self.width {
            panel = panel.w(px(width));
        }
        if let Some(label) = self.label {
            panel = panel.child(
                div()
                    .px(px(MENU_PAD_X))
                    .py(px(MENU_LABEL_PAD_Y))
                    .child(ef_text(
                        EfText::Label,
                        caption(&label),
                        ef.on_dark_secondary,
                        cx,
                    )),
            );
        }
        for (index, item) in self.items.into_iter().enumerate() {
            panel = panel.child(menu_row(&rows, index, item, window, cx));
        }
        let wiped = motion::wipe(
            panel,
            sub(&rows.id, "wipe"),
            WipeFrom::Top,
            dur::MENU_WIPE,
            0,
            cx,
        );
        if presence < 1.0 {
            TopClip {
                child: wiped,
                amount: presence,
            }
            .into_any_element()
        } else {
            wiped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_reject_non_finite_and_clamp_negative() {
        assert_eq!(finite_width(120.0), Some(120.0));
        assert_eq!(finite_width(-4.0), Some(0.0));
        assert_eq!(finite_width(f32::NAN), None);
        assert_eq!(finite_width(f32::INFINITY), None);
        assert_eq!(EfDropdown::new("dd", Vec::new(), 0).width(f32::NAN).width, DROPDOWN_W);
        assert_eq!(EfDropdown::new("dd", Vec::new(), 0).width(200.0).width, 200.0);
        assert_eq!(EfMenu::new("menu", Vec::new()).width(f32::NAN).width, None);
    }

    #[test]
    fn separator_and_heading_set_their_kind() {
        let separator = EfMenuItem::separator();
        assert_eq!(separator.kind, MenuItemKind::Separator);
        assert!(separator.label.is_empty());
        let heading = EfMenuItem::heading("Profiles");
        assert_eq!(heading.kind, MenuItemKind::Heading);
        assert_eq!(heading.label.as_ref(), "Profiles");
        assert_eq!(EfMenuItem::new("Open").kind, MenuItemKind::Item);
        assert!(EfMenuItem::new("Open").checked(true).checked);
    }

    #[test]
    fn caption_prefixes_double_slash() {
        assert_eq!(caption("action").as_ref(), "// action");
        assert_eq!(caption("操作").as_ref(), "// 操作");
    }

    #[test]
    fn input_text_starts_after_padding_and_icon() {
        assert_eq!(input_text_x(false), 10.0);
        assert_eq!(input_text_x(true), 32.0);
    }

    #[test]
    fn clean_disc_sits_8_px_from_the_right_end_and_centred() {
        assert_eq!(input_pad_right(false), INPUT_PAD_X);
        assert_eq!(input_pad_right(true), INPUT_PAD_X + 24.0);
        assert_eq!(CLEAN_RIGHT + CLEAN_DISC, CLEAN_ROOM);
        assert_eq!(CLEAN_TOP, 8.0);
        assert_eq!(CLEAN_TOP * 2.0 + CLEAN_DISC, INPUT_H);
        assert_eq!((CLEAN_DISC, CLEAN_GLYPH), (16.0, 9.0));
    }

    #[test]
    fn dropdown_capsule_centres_its_caret_17_px_from_the_right_end() {
        assert_eq!(DROPDOWN_RADIUS * 2.0, DROPDOWN_H);
        assert_eq!(DROPDOWN_PAD_R, 11.5);
        assert_eq!(RIM + DROPDOWN_PAD_R + CARET_W / 2.0, DROPDOWN_CARET_CENTER);
        assert_eq!((CARET_W, CARET_H), (9.0, 5.0));
    }

    #[test]
    fn checked_items_end_their_check_10_px_from_the_right_edge() {
        assert_eq!(item_pad_right(false), 12.0);
        assert_eq!(item_pad_right(true), 10.0);
    }

    #[test]
    fn item_ink_prefers_danger_then_checked_in_both_palettes() {
        let dark = Ef::dark();
        for ef in [dark, Ef::light()] {
            assert_eq!(item_ink(ef, false, false), dark.on_dark);
            assert_eq!(item_ink(ef, false, true), dark.yellow_bar);
            assert_eq!(item_ink(ef, true, false), dark.danger);
            assert_eq!(item_ink(ef, true, true), dark.danger);
        }
    }

    #[test]
    fn caret_flip_swaps_base_and_apex() {
        assert_eq!(caret_rows(10.0, 5.0, 0.0), (10.0, 15.0));
        assert_eq!(caret_rows(10.0, 5.0, 1.0), (15.0, 10.0));
        assert_eq!(caret_rows(10.0, 5.0, 0.5), (12.5, 12.5));
        assert_eq!(caret_rows(10.0, 5.0, 3.0), (15.0, 10.0));
        assert_eq!(caret_rows(10.0, 5.0, f32::NAN), (10.0, 15.0));
    }

    #[test]
    fn caret_path_rejects_invalid_bounds() {
        let bad = Bounds::new(point(px(f32::NAN), px(0.0)), gpui_kit::size(px(9.0), px(5.0)));
        assert!(flipped_caret_path(bad, 1.0).is_none());
        let good = Bounds::new(point(px(0.0), px(0.0)), gpui_kit::size(px(9.0), px(5.0)));
        assert!(flipped_caret_path(good, 1.0).is_some());
        assert!(flipped_caret_path(good, 0.5).is_none());
    }

    #[test]
    fn arrows_are_up_and_down_without_modifiers() {
        let parse = |text: &'static str| Keystroke::parse(text).expect("keystroke");
        assert_eq!(arrow(&parse("up")), Some(Arrow::Up));
        assert_eq!(arrow(&parse("down")), Some(Arrow::Down));
        assert_eq!(arrow(&parse("shift-down")), None);
        assert_eq!(arrow(&parse("ctrl-up")), None);
        assert_eq!(arrow(&parse("left")), None);
        assert_eq!(arrow(&parse("enter")), None);
    }

    #[test]
    fn pickable_rows_are_enabled_items() {
        let items = vec![
            EfMenuItem::heading("Profiles"),
            EfMenuItem::new("Off").disabled(true),
            EfMenuItem::new("Open"),
            EfMenuItem::separator(),
            EfMenuItem::new("Rename"),
            EfMenuItem::new("Delete").disabled(true),
        ];
        assert!(!pickable(&items[0]));
        assert!(!pickable(&items[1]));
        assert!(pickable(&items[2]));
        assert!(!pickable(&items[3]));
        assert!(pickable(&items[4]));
        assert!(!pickable(&items[5]));
    }

    #[test]
    fn arrows_move_among_pickable_rows_and_hold_at_the_ends() {
        // Rows of the menu above: heading, disabled, Open, separator, Rename, disabled.
        let rows = [None, None, Some(2), None, Some(4), None];
        assert_eq!(step(&rows, 2, Arrow::Up), None);
        assert_eq!(step(&rows, 2, Arrow::Down), Some(&4));
        assert_eq!(step(&rows, 4, Arrow::Up), Some(&2));
        assert_eq!(step(&rows, 4, Arrow::Down), None);
        let single = [Some(0)];
        assert_eq!(step(&single, 0, Arrow::Up), None);
        assert_eq!(step(&single, 0, Arrow::Down), None);
        let next = [Some(0), Some(1), Some(2)];
        assert_eq!(step(&next, 1, Arrow::Up), Some(&0));
        assert_eq!(step(&next, 1, Arrow::Down), Some(&2));
        let none: [Option<usize>; 0] = [];
        assert_eq!(step(&none, 3, Arrow::Down), None);
        assert_eq!(step(&rows, 9, Arrow::Up), None);
        assert_eq!(step(&rows, usize::MAX, Arrow::Down), None);
    }

    #[test]
    fn an_opening_menu_focuses_the_checked_row_else_the_first_enabled_one() {
        let items = [
            EfMenuItem::heading("Profiles"),
            EfMenuItem::new("Off").disabled(true),
            EfMenuItem::new("Open"),
            EfMenuItem::new("Rename").checked(true),
        ];
        assert_eq!(open_focus(&items), Some(3));
        // None checked (a dropdown showing `selected >= options.len()`): the first enabled row.
        assert_eq!(open_focus(&items[..3]), Some(2));
        // A checked row that is disabled cannot take focus: the first enabled row does.
        let off = [
            EfMenuItem::new("Off").disabled(true).checked(true),
            EfMenuItem::new("On"),
        ];
        assert_eq!(open_focus(&off), Some(1));
        assert_eq!(open_focus(&items[..2]), None);
        assert_eq!(open_focus(&[]), None);
        assert!(EfMenu::new("menu", Vec::new()).pending.is_none());
    }

    #[test]
    fn row_ids_are_distinct_children_of_the_menu() {
        let menu = ElementId::from("menu");
        assert_eq!(row_id(&menu, 2), sub(&menu, "item-2"));
        assert_ne!(row_id(&menu, 2), row_id(&menu, 3));
    }

    #[test]
    fn a_disabled_input_dims_its_own_parts_only() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(well_fill(ef, false), ef.well);
            let dim = well_fill(ef, true);
            assert_eq!((dim.h, dim.s, dim.l), (ef.well.h, ef.well.s, ef.well.l));
            assert_eq!(dim.a, ef.well.a * DISABLED_OPACITY);
        }
        assert_eq!(dimmed(div(), false).style().opacity, None);
        assert_eq!(dimmed(div(), true).style().opacity, Some(DISABLED_OPACITY));
        assert_eq!(DISABLED_OPACITY, 0.502);
    }

    #[test]
    fn presence_amount_defaults_to_fully_there() {
        assert_eq!(EfMenu::new("menu", Vec::new()).presence, 1.0);
        assert_eq!(presence_amount(0.25), 0.25);
        assert_eq!(presence_amount(-1.0), 0.0);
        assert_eq!(presence_amount(3.0), 1.0);
        assert_eq!(presence_amount(f32::NAN), 1.0);
        assert_eq!(presence_amount(f32::INFINITY), 1.0);
        assert_eq!(EfMenu::new("menu", Vec::new()).presence(0.5).presence, 0.5);
    }

    #[test]
    fn top_clip_shows_the_top_share_of_the_height() {
        let bounds = Bounds::new(point(px(4.0), px(6.0)), size(px(160.0), px(40.0)));
        let half = top_clip(bounds, 0.5).expect("mask");
        assert_eq!(half.origin, bounds.origin);
        assert_eq!(half.size, size(px(160.0), px(20.0)));
        assert_eq!(top_clip(bounds, 1.0), Some(bounds));
        assert_eq!(top_clip(bounds, 0.01), None);
        assert_eq!(top_clip(bounds, 0.0), None);
        let bad = Bounds::new(point(px(f32::NAN), px(0.0)), size(px(160.0), px(40.0)));
        assert_eq!(top_clip(bad, 1.0), None);
    }

    #[test]
    fn menu_life_renews_the_presence_key_only_on_a_fresh_open() {
        let closed = MenuLife::default();
        assert_eq!(closed.generation_for(false), None);
        assert_eq!(closed.after(None, false), closed);

        let generation = closed.generation_for(true);
        assert_eq!(generation, Some(1));
        let shown = closed.after(generation, true);
        assert_eq!(shown, MenuLife { drawn: true, generation: 1 });
        // Shown or leaving, the menu keeps its key; a reopen while it leaves turns back.
        assert_eq!(shown.generation_for(true), Some(1));
        assert_eq!(shown.generation_for(false), Some(1));
        let gone = shown.after(Some(1), false);
        assert_eq!(gone, MenuLife { drawn: false, generation: 1 });
        assert_eq!(gone.generation_for(false), None);
        assert_eq!(gone.generation_for(true), Some(2));
        // A frame without a menu (disabled) never counts as drawn.
        assert_eq!(shown.after(None, true), gone);
    }

    #[test]
    fn picks_route_to_change_or_reselect() {
        let change: IndexHandler = Rc::new(|_: usize, _: &mut Window, _: &mut App| {});
        let reselect: IndexHandler = Rc::new(|_: usize, _: &mut Window, _: &mut App| {});
        let (on_change, on_reselect) = (Some(change.clone()), Some(reselect.clone()));
        let routed = |index| pick_handler(index, 2, &on_change, &on_reselect);
        assert!(routed(0).is_some_and(|handler| Rc::ptr_eq(handler, &change)));
        assert!(routed(2).is_some_and(|handler| Rc::ptr_eq(handler, &reselect)));
        // Without `on_reselect` a pick of the selected option calls nothing, as before.
        assert!(pick_handler(2, 2, &on_change, &None).is_none());
        assert!(pick_handler(1, 2, &None, &on_reselect).is_none());
        let dropdown = EfDropdown::new("dd", Vec::new(), 0);
        assert!(dropdown.on_reselect.is_none());
        assert!(dropdown.on_reselect(|_, _, _| {}).on_reselect.is_some());
    }
}
