//! `ef::nav` (see `design-system/API.md`): tabs, keycaps, avatar switcher, side rail, breadcrumb, pager.
//!
//! Keyboard (`design-system/R4-CAPABILITIES.md` 1.3): every enabled tab with an `on_select`, every
//! clickable keycap and every avatar and rail item with an `on_select` is a tab stop through
//! [`focus::focusable_with`]; `Enter` / `Space` on it call the click handler. Focus marks
//! (Revision 4.1 B): rail items and the tabs of a strip whose tabs sit less than 6 px apart
//! (`Wedge`, `Block`) take [`FocusMark::Inside`]; `Capsule` tabs, keycaps and avatars take
//! [`FocusMark::Outside`].

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Div, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px, relative,
};

use crate::ef::button::{EfIconButton, IconButtonKind};
use crate::ef::focus::{self, FocusMark};
use crate::ef::motion::{self, SwapDir, WipeFrom, dur};
use crate::ef::shape;
use crate::ef::tokens::Ef;
use crate::ef::typo::{EfText, ef_text};
use crate::icons::{EndfieldIcon, endfield_icon};

type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type KeycapHandler = Rc<dyn Fn(SwapDir, &mut Window, &mut App)>;

const DISABLED_OPACITY: f32 = 0.502;

/// Tab stops whose neighbours sit closer than this many px take the [`FocusMark::Inside`] mark
/// (Revision 4.1 B): the outside mark would reach under the next one.
const INSIDE_MARK_BELOW: f32 = 6.0;

/// Height of the `Wedge` tabs; they sit on top of the 2 px baseline.
const WEDGE_TAB_H: f32 = 40.0;
const WEDGE_BASELINE: f32 = 2.0;
/// Height of a `Wedge` tab strip (42 px). GPUI sizes are border-box: the bordered row is the
/// 40 px tabs plus the 2 px baseline.
pub const WEDGE_ROW_H: f32 = WEDGE_TAB_H + WEDGE_BASELINE;

const AVATAR: f32 = 44.0;
const AVATAR_RING_W: f32 = 2.0;
const AVATAR_RING_GAP: f32 = 4.0;
/// Centerline radius of the selection ring: the 2 px stroke starts 4 px outside the circle.
const AVATAR_RING_R: f32 = AVATAR * 0.5 + AVATAR_RING_GAP + AVATAR_RING_W * 0.5;
const AVATAR_TICK_R: f32 = 30.0;
const AVATAR_TICKS: usize = 24;
const AVATAR_TICK_LEN: f32 = 3.0;

/// True when `bounds` is finite and at least 1 px on both sides.
fn paintable(bounds: Bounds<Pixels>) -> bool {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0
}

fn sub(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

fn item_id(root: &ElementId, kind: &str, index: usize) -> ElementId {
    sub(root, format!("{kind}-{index}"))
}

/// Selected index clamped into `0..len`, or `None` for an empty list.
fn clamp_selected(selected: usize, len: usize) -> Option<usize> {
    len.checked_sub(1).map(|last| selected.min(last))
}

/// Pager text split into the zero-padded current page and the `" / NN"` remainder.
fn pager_text(page: usize, pages: usize) -> (String, String) {
    let shown = clamp_selected(page, pages).map_or(0, |current| current + 1);
    (format!("{shown:02}"), format!(" / {pages:02}"))
}

fn pager_prev(page: usize, pages: usize) -> Option<usize> {
    clamp_selected(page, pages)?.checked_sub(1)
}

fn pager_next(page: usize, pages: usize) -> Option<usize> {
    let next = clamp_selected(page, pages)? + 1;
    (next < pages).then_some(next)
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

fn set_flag(state: &Entity<bool>, value: bool, cx: &mut App) {
    state.update(cx, |flag, cx| {
        if *flag != value {
            *flag = value;
            cx.notify();
        }
    });
}

/// Wires an enabled item (element id `id`): pointer cursor and hover tracking; with a `select`
/// (the item's index and the handler), a click and, as the tab stop kept under `id` with its focus
/// mark placed as `mark` says, `Enter` / `Space` call the handler with the index. `el` must be
/// fully styled (the focus mark takes its corner radii and borders).
fn wire(
    el: Stateful<Div>,
    id: ElementId,
    mark: FocusMark,
    hover: Entity<bool>,
    select: Option<(usize, IndexHandler)>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let el = el.cursor_pointer().on_hover(track_hover(hover));
    let Some((index, handler)) = select else {
        return el;
    };
    let on_key = handler.clone();
    let el = el.on_click(move |_, window, cx| handler(index, window, cx));
    let activate = move |window: &mut Window, cx: &mut App| on_key(index, window, cx);
    focus::focusable_with(el, id, true, mark, activate, window, cx)
}

/// Visual family of an `EfTabs` strip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TabsKind {
    /// First level: yellow wedge on a 2 px baseline, 40 px tall.
    Wedge,
    /// Filters: pills, selected filled with `ink`, 28 px tall.
    Capsule,
    /// Second level: flat blocks, selected on `surface_muted` with a play mark, 32 px tall.
    Block,
}

/// One tab of an `EfTabs` strip.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EfTab {
    /// Tab label.
    pub label: SharedString,
    /// Optional 15 px icon before the label.
    pub icon: Option<EndfieldIcon>,
    /// Optional badge text after the label.
    pub badge: Option<SharedString>,
    /// Disabled tabs are dimmed, not clickable and not tab stops.
    pub disabled: bool,
}

impl EfTab {
    /// Creates an enabled tab with `label`.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            badge: None,
            disabled: false,
        }
    }

    /// Sets the icon shown before the label.
    pub fn icon(mut self, icon: EndfieldIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the badge shown after the label.
    pub fn badge(mut self, text: impl Into<SharedString>) -> Self {
        self.badge = Some(text.into());
        self
    }

    /// Disables the tab.
    pub fn disabled(mut self, b: bool) -> Self {
        self.disabled = b;
        self
    }
}

fn tab_content(tab: EfTab, color: Hsla, ef: &Ef, cx: &App) -> Div {
    let mut row = h_flex().flex_none().gap(px(8.0));
    if let Some(icon) = tab.icon {
        row = row.child(endfield_icon(icon, 15.0, color));
    }
    row = row.child(ef_text(EfText::Tab, tab.label, color, cx).whitespace_nowrap());
    if let Some(badge) = tab.badge {
        row = row.child(
            h_flex()
                .flex_none()
                .h(px(16.0))
                .px(px(6.0))
                .rounded_full()
                .bg(ef.surface_muted)
                .child(ef_text(EfText::Chip, badge, ef.ink, cx)),
        );
    }
    row
}

struct TabSlot {
    root: ElementId,
    id: ElementId,
    index: usize,
    selected: bool,
    hovered: bool,
    hover_t: f32,
    sel_t: f32,
}

/// Tab strip.
#[derive(IntoElement)]
pub struct EfTabs {
    id: ElementId,
    kind: TabsKind,
    items: Vec<EfTab>,
    selected: usize,
    on_select: Option<IndexHandler>,
    keycaps: Option<(SharedString, SharedString)>,
    on_keycap: Option<KeycapHandler>,
    none_selected: bool,
}

impl EfTabs {
    /// Creates a strip of `kind` with `items`, `selected` being the active index.
    pub fn new(
        id: impl Into<ElementId>,
        kind: TabsKind,
        items: Vec<EfTab>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            items,
            selected,
            on_select: None,
            keycaps: None,
            on_keycap: None,
            none_selected: false,
        }
    }

    /// Called with the clicked tab index. Every enabled tab becomes a tab stop (id
    /// `(id, "tab-{index}")`) that `Enter` / `Space` activate like a click. Its focus mark lies
    /// on its own edge ([`FocusMark::Inside`]) in the `Wedge` and `Block` strips, whose tabs sit
    /// less than 6 px apart, and outside it ([`FocusMark::Outside`]) in a `Capsule` strip.
    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    /// Puts keycap `a` before the first tab and keycap `b` after the last one.
    pub fn keycaps(mut self, a: impl Into<SharedString>, b: impl Into<SharedString>) -> Self {
        self.keycaps = Some((a.into(), b.into()));
        self
    }

    /// Makes the two `.keycaps` clickable (ids `(id, "cap-a")` / `(id, "cap-b")`): the first
    /// reports `SwapDir::Back`, the second `SwapDir::Forward`. Both caps become tab stops, the
    /// first before the tabs and the second after them.
    pub fn on_keycap(mut self, f: impl Fn(SwapDir, &mut Window, &mut App) + 'static) -> Self {
        self.on_keycap = Some(Rc::new(f));
        self
    }

    /// Draws no tab as active; hover and click work as usual.
    pub fn none_selected(mut self) -> Self {
        self.none_selected = true;
        self
    }
}

/// Space in px between two tabs of a `kind` strip.
fn tab_gap(kind: TabsKind) -> f32 {
    match kind {
        TabsKind::Wedge => 4.0,
        TabsKind::Capsule => 6.0,
        TabsKind::Block => 2.0,
    }
}

/// Focus mark of a tab of a `kind` strip: [`FocusMark::Inside`] where the tabs sit less than 6 px
/// apart (`Wedge` 4, `Block` 2), [`FocusMark::Outside`] otherwise (`Capsule` 6).
fn tab_mark(kind: TabsKind) -> FocusMark {
    if tab_gap(kind) < INSIDE_MARK_BELOW {
        FocusMark::Inside
    } else {
        FocusMark::Outside
    }
}

/// Index drawn as active: none with `none_selected`, otherwise `selected` clamped into `0..len`.
fn active_tab(selected: usize, len: usize, none_selected: bool) -> Option<usize> {
    if none_selected {
        None
    } else {
        clamp_selected(selected, len)
    }
}

/// One of the two `.keycaps` caps: clickable under `(root, name)` when `on_keycap` is set,
/// reporting `dir`; a plain cap otherwise.
fn tab_keycap(
    root: &ElementId,
    name: &'static str,
    text: SharedString,
    dir: SwapDir,
    on_keycap: Option<KeycapHandler>,
) -> EfKeycap {
    let cap = EfKeycap::new(text);
    match on_keycap {
        Some(handler) => cap
            .id(sub(root, name))
            .on_click(move |_, window, cx| handler(dir, window, cx)),
        None => cap,
    }
}

fn wedge_tab(slot: &TabSlot, tab: EfTab, ef: &Ef, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let underline_t = motion::toward(
        sub(&slot.id, "underline"),
        slot.hovered && !slot.selected,
        dur::TAB_ON,
        window,
        cx,
    );
    let color =
        motion::mix(motion::mix(ef.ink_secondary, ef.ink, slot.hover_t), ef.on_yellow, slot.sel_t);
    let mut el = div()
        .id(slot.id.clone())
        .relative()
        .flex_none()
        .h_full()
        .flex()
        .items_center()
        .pl(px(16.0))
        .pr(px(28.0));
    if slot.selected {
        let yellow = ef.yellow;
        let wedge = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| shape::paint_wedge(window, bounds, shape::WEDGE, yellow),
        )
        .absolute()
        .inset_0();
        el = el.child(motion::wipe(
            wedge,
            item_id(&slot.root, "wedge", slot.index),
            WipeFrom::Left,
            dur::TAB_ON,
            0,
            cx,
        ));
    }
    el = el.child(tab_content(tab, color, ef, cx));
    if underline_t > 0.0 {
        el = el.child(
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .h(px(2.0))
                .w(relative(underline_t))
                .bg(ef.ink),
        );
    }
    el
}

fn capsule_tab(slot: &TabSlot, tab: EfTab, ef: &Ef, cx: &App) -> Stateful<Div> {
    let (hover_t, sel_t) = (slot.hover_t, slot.sel_t);
    let color = motion::mix(motion::mix(ef.ink_secondary, ef.ink, hover_t), ef.canvas, sel_t);
    let border = motion::mix(motion::mix(ef.line, ef.line_strong, hover_t), ef.ink, sel_t);
    let mut el = div()
        .id(slot.id.clone())
        .relative()
        .flex_none()
        .h(px(28.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(border);
    if sel_t > 0.0 {
        el = el.child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .bg(ef.ink)
                .opacity(sel_t),
        );
    }
    el.child(tab_content(tab, color, ef, cx))
}

fn block_tab(slot: &TabSlot, tab: EfTab, ef: &Ef, cx: &App) -> Stateful<Div> {
    let (hover_t, sel_t) = (slot.hover_t, slot.sel_t);
    let color = motion::mix(ef.ink_secondary, ef.ink, sel_t);
    let mut el = div()
        .id(slot.id.clone())
        .relative()
        .flex_none()
        .h_full()
        .px(px(14.0))
        .flex()
        .items_center();
    if hover_t > 0.0 {
        el = el.child(div().absolute().inset_0().bg(ef.surface_alt).opacity(hover_t));
    }
    if sel_t > 0.0 {
        el = el.child(div().absolute().inset_0().bg(ef.surface_muted).opacity(sel_t));
    }
    el = el.child(tab_content(tab, color, ef, cx).relative().left(px(-4.0 * sel_t)));
    if sel_t > 0.0 {
        let ink = ef.ink;
        el = el.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(8.0))
                .flex()
                .items_center()
                .opacity(sel_t)
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            if let Some(path) = shape::play_path(bounds) {
                                window.paint_path(path, ink);
                            }
                        },
                    )
                    .w(px(5.0))
                    .h(px(8.0)),
                ),
        );
    }
    el
}

impl RenderOnce for EfTabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let selected = active_tab(self.selected, self.items.len(), self.none_selected);
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(self.items.len());
        for (index, tab) in self.items.into_iter().enumerate() {
            let id = item_id(&self.id, "tab", index);
            let is_selected = selected == Some(index);
            let disabled = tab.disabled;
            let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
            let hovered = hovered && !disabled;
            let hover_t = motion::toward(sub(&id, "hover"), hovered, dur::HOVER_COLOR, window, cx);
            let sel_t = motion::toward(sub(&id, "sel"), is_selected, dur::TAB_ON, window, cx);
            let slot = TabSlot {
                root: self.id.clone(),
                id,
                index,
                selected: is_selected,
                hovered,
                hover_t,
                sel_t,
            };
            let el = match self.kind {
                TabsKind::Wedge => wedge_tab(&slot, tab, ef, window, cx),
                TabsKind::Capsule => capsule_tab(&slot, tab, ef, cx),
                TabsKind::Block => block_tab(&slot, tab, ef, cx),
            };
            let el = if disabled {
                el.opacity(DISABLED_OPACITY)
            } else {
                let select = self.on_select.clone().map(|handler| (index, handler));
                wire(el, slot.id, tab_mark(self.kind), hover, select, window, cx)
            };
            tabs.push(el.into_any_element());
        }

        let strip = match self.kind {
            TabsKind::Wedge | TabsKind::Block => h_flex().h_full(),
            TabsKind::Capsule => h_flex(),
        }
        .gap(px(tab_gap(self.kind)))
        .children(tabs);

        let (lead, tail) = self.keycaps.map_or((None, None), |(a, b)| (Some(a), Some(b)));
        let mut row = h_flex().gap(px(8.0));
        if let Some(a) = lead {
            let on_keycap = self.on_keycap.clone();
            row = row.child(tab_keycap(&self.id, "cap-a", a, SwapDir::Back, on_keycap));
        }
        row = row.child(strip);
        if let Some(b) = tail {
            row = row.child(tab_keycap(&self.id, "cap-b", b, SwapDir::Forward, self.on_keycap));
        }

        match self.kind {
            TabsKind::Wedge => row
                .w_full()
                .h(px(WEDGE_ROW_H))
                .border_b_2()
                .border_color(ef.line_strong),
            TabsKind::Capsule => row,
            TabsKind::Block => row.h(px(32.0)),
        }
    }
}

/// Keyboard key cap, e.g. `EfKeycap::new("ESC")`.
#[derive(IntoElement)]
pub struct EfKeycap {
    text: SharedString,
    id: Option<ElementId>,
    on_click: Option<ClickHandler>,
}

impl EfKeycap {
    /// Creates a keycap showing `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            id: None,
            on_click: None,
        }
    }

    /// Element id; required for `.on_click` (an interactive cap keeps its hover and press state
    /// under it).
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Makes the cap clickable (only together with `.id`). A clickable cap is a tab stop kept under
    /// its id: `Enter` / `Space` call `f` with a keyboard click (`ClickEvent::default()`: which key
    /// and the cap's bounds are not reported).
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// Kept for API stability: the cap is pinned (the same colours in both palettes), so `pinned`
    /// has nothing left to change.
    pub fn dark(self, _pinned: bool) -> Self {
        self
    }
}

/// Corner radius of a key cap and of its press veil.
const KEYCAP_RADIUS: f32 = 3.0;

/// Clickable keycap fill: `keycap` → `track` by the hover amount `hover_t`.
fn keycap_fill(ef: &Ef, hover_t: f32) -> Hsla {
    motion::mix(ef.keycap, ef.track, hover_t)
}

/// The event a clickable keycap's handler gets for `Enter` / `Space`: a keyboard click, i.e. a
/// standard single click without modifiers (which key and the cap's bounds are not reported).
fn keyboard_click() -> ClickEvent {
    ClickEvent::default()
}

impl RenderOnce for EfKeycap {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let cap = h_flex()
            .relative()
            .flex_none()
            .justify_center()
            .h(px(22.0))
            .min_w(px(22.0))
            .px(px(6.0))
            .rounded(px(KEYCAP_RADIUS))
            .border_1()
            .border_color(ef.keycap_frame)
            .child(ef_text(EfText::Chip, self.text, ef.on_dark, cx));
        let (Some(id), Some(handler)) = (self.id, self.on_click) else {
            return cap.bg(ef.keycap).into_any_element();
        };
        let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
        let (press, pressed) = motion::press_state(id.clone(), window, cx);
        let hover_t = motion::toward(sub(&id, "hover"), hovered, dur::HOVER_COLOR, window, cx);
        let press_up = press.clone();
        let press_out = press.clone();
        let cap = if pressed {
            cap.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(KEYCAP_RADIUS))
                    .bg(ef.press_veil),
            )
        } else {
            cap
        };
        let on_key = handler.clone();
        let cap = cap
            .id(id.clone())
            .bg(keycap_fill(ef, hover_t))
            .cursor_pointer()
            .on_hover(track_hover(hover))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| set_flag(&press, true, cx))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| set_flag(&press_up, false, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| set_flag(&press_out, false, cx))
            .on_click(move |event, window, cx| handler(event, window, cx));
        let activate = move |window: &mut Window, cx: &mut App| on_key(&keyboard_click(), window, cx);
        focus::focusable(cap, id, true, activate, window, cx).into_any_element()
    }
}

/// One entry of an `EfAvatarSwitcher`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EfAvatar {
    /// Icon drawn inside the circle.
    pub icon: EndfieldIcon,
    /// Short code shown under the circle.
    pub code: SharedString,
    /// Accessible name of the entry.
    pub label: SharedString,
    /// Shows the lock mark.
    pub locked: bool,
}

impl EfAvatar {
    /// Creates an unlocked entry.
    pub fn new(
        icon: EndfieldIcon,
        code: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            icon,
            code: code.into(),
            label: label.into(),
            locked: false,
        }
    }

    /// Marks the entry as locked.
    pub fn locked(mut self, b: bool) -> Self {
        self.locked = b;
        self
    }
}

/// Avatar switcher.
#[derive(IntoElement)]
pub struct EfAvatarSwitcher {
    id: ElementId,
    items: Vec<EfAvatar>,
    selected: usize,
    on_select: Option<IndexHandler>,
}

impl EfAvatarSwitcher {
    /// Creates a vertical switcher over `items` with `selected` active.
    pub fn new(id: impl Into<ElementId>, items: Vec<EfAvatar>, selected: usize) -> Self {
        Self {
            id: id.into(),
            items,
            selected,
            on_select: None,
        }
    }

    /// Called with the clicked entry index. Every entry becomes a tab stop (id
    /// `(id, "avatar-{index}")`) that `Enter` / `Space` activate like a click.
    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for EfAvatarSwitcher {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let selected = clamp_selected(self.selected, self.items.len());
        let mut column = v_flex().flex_none().items_center().gap(px(10.0));
        for (index, avatar) in self.items.into_iter().enumerate() {
            let id = item_id(&self.id, "avatar", index);
            let is_selected = selected == Some(index);
            let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
            let hover_t = motion::toward(sub(&id, "hover"), hovered, dur::HOVER_COLOR, window, cx);
            let sel_t = motion::toward(sub(&id, "sel"), is_selected, dur::SELECT, window, cx);
            let fill = motion::mix(motion::mix(ef.surface_alt, ef.surface_muted, hover_t), ef.plate, sel_t);
            let icon_color =
                motion::mix(motion::mix(ef.ink_secondary, ef.ink, hover_t), ef.plate_icon, sel_t);
            let code_color = motion::mix(ef.ink_muted, ef.ink, sel_t);

            let mut circle = div()
                .relative()
                .flex_none()
                .size(px(AVATAR))
                .rounded_full()
                .bg(fill)
                .flex()
                .items_center()
                .justify_center();
            if sel_t > 0.0 {
                let yellow = ef.yellow;
                let ring_line = ef.ring_line;
                circle = circle.child(
                    div().absolute().inset_0().opacity(sel_t).child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                if !paintable(bounds) {
                                    return;
                                }
                                let center = bounds.center();
                                if let Some(ring) =
                                    shape::arc_path(center, AVATAR_RING_R, 0.0, 360.0, AVATAR_RING_W)
                                {
                                    window.paint_path(ring, yellow);
                                }
                                shape::paint_tick_ring(
                                    window,
                                    center,
                                    AVATAR_TICK_R,
                                    AVATAR_TICKS,
                                    AVATAR_TICK_LEN,
                                    ring_line,
                                );
                            },
                        )
                        .size_full(),
                    ),
                );
            }
            circle = circle.child(endfield_icon(avatar.icon, 20.0, icon_color));
            if avatar.locked {
                circle = circle.child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .child(endfield_icon(EndfieldIcon::Lock, 12.0, ef.notice)),
                );
            }

            let item = v_flex()
                .id(id.clone())
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .aria_label(avatar.label)
                .child(circle)
                .child(ef_text(EfText::Chip, avatar.code, code_color, cx));
            let select = self.on_select.clone().map(|handler| (index, handler));
            column = column.child(wire(item, id, FocusMark::Outside, hover, select, window, cx));
        }
        column
    }
}

/// One entry of an `EfSideRail`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EfRailItem {
    /// Icon above the label.
    pub icon: EndfieldIcon,
    /// Short label under the icon.
    pub label: SharedString,
}

impl EfRailItem {
    /// Creates a rail entry.
    pub fn new(icon: EndfieldIcon, label: impl Into<SharedString>) -> Self {
        Self {
            icon,
            label: label.into(),
        }
    }
}

/// Screen edge an `EfSideRail` is attached to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RailEdge {
    /// Docked to the left edge; the selection bar sits on the item's left side.
    Left,
    /// Docked to the right edge; the selection bar sits on the item's right side.
    Right,
}

/// Vertical icon rail.
#[derive(IntoElement)]
pub struct EfSideRail {
    id: ElementId,
    edge: RailEdge,
    items: Vec<EfRailItem>,
    selected: usize,
    on_select: Option<IndexHandler>,
}

impl EfSideRail {
    /// Creates a 64 px rail docked to `edge` with `selected` active.
    pub fn new(
        id: impl Into<ElementId>,
        edge: RailEdge,
        items: Vec<EfRailItem>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            edge,
            items,
            selected,
            on_select: None,
        }
    }

    /// Called with the clicked item index. Every item becomes a tab stop (id
    /// `(id, "rail-{index}")`) that `Enter` / `Space` activate like a click. The items sit 2 px
    /// apart, so an item's focus mark lies on its own edge ([`FocusMark::Inside`]).
    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for EfSideRail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        const ITEM: f32 = 64.0;
        let ef = Ef::of(cx);
        let selected = clamp_selected(self.selected, self.items.len());
        let mut rail = v_flex()
            .flex_none()
            .w(px(ITEM))
            .h_full()
            .bg(ef.surface)
            .gap(px(2.0));
        for (index, item) in self.items.into_iter().enumerate() {
            let id = item_id(&self.id, "rail", index);
            let is_selected = selected == Some(index);
            let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
            let hover_t = motion::toward(sub(&id, "hover"), hovered, dur::HOVER_COLOR, window, cx);
            let sel_t = motion::toward(sub(&id, "sel"), is_selected, dur::SELECT_BAR, window, cx);
            let fill = motion::mix(motion::mix(ef.surface, ef.surface_alt, hover_t), ef.plate, sel_t);
            let color = motion::mix(motion::mix(ef.ink_secondary, ef.ink, hover_t), ef.plate_ink, sel_t);

            let mut cell = v_flex()
                .id(id.clone())
                .relative()
                .flex_none()
                .size(px(ITEM))
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .bg(fill)
                .child(endfield_icon(item.icon, 20.0, color))
                .child(ef_text(EfText::Chip, item.label, color, cx));
            let bar_h = ITEM * sel_t;
            if bar_h >= 1.0 {
                let bar = div()
                    .absolute()
                    .top(px((ITEM - bar_h) * 0.5))
                    .h(px(bar_h))
                    .w(px(4.0))
                    .bg(ef.yellow);
                cell = cell.child(match self.edge {
                    RailEdge::Left => bar.left_0(),
                    RailEdge::Right => bar.right_0(),
                });
            }
            let select = self.on_select.clone().map(|handler| (index, handler));
            rail = rail.child(wire(cell, id, FocusMark::Inside, hover, select, window, cx));
        }
        rail
    }
}

/// Breadcrumb trail.
#[derive(IntoElement)]
pub struct EfBreadcrumb {
    parts: Vec<SharedString>,
}

impl EfBreadcrumb {
    /// Creates a `// A / B / C` trail; the last part is the current one.
    pub fn new(parts: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        Self {
            parts: parts.into_iter().map(Into::into).collect(),
        }
    }
}

/// The chamber header's crumb segments: `//`, then the parts separated by `/`, with `true` on the
/// current (last) part. No parts give no segments.
fn crumb_trail(parts: Vec<SharedString>) -> Vec<(SharedString, bool)> {
    let Some(last) = parts.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut trail = Vec::with_capacity(parts.len() * 2);
    trail.push((SharedString::new_static("//"), false));
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            trail.push((SharedString::new_static("/"), false));
        }
        trail.push((part, index == last));
    }
    trail
}

impl RenderOnce for EfBreadcrumb {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        h_flex()
            .flex_none()
            .h(px(14.0))
            .gap(px(6.0))
            .children(crumb_trail(self.parts).into_iter().map(|(text, current)| {
                let color = if current { ef.ink } else { ef.ink_secondary };
                ef_text(EfText::Crumb, text, color, cx)
                    .flex_none()
                    .whitespace_nowrap()
            }))
    }
}

/// Page selector.
#[derive(IntoElement)]
pub struct EfPager {
    id: ElementId,
    page: usize,
    pages: usize,
    on_change: Option<IndexHandler>,
}

impl EfPager {
    /// Creates a pager at zero-based `page` of `pages`.
    pub fn new(id: impl Into<ElementId>, page: usize, pages: usize) -> Self {
        Self {
            id: id.into(),
            page,
            pages,
            on_change: None,
        }
    }

    /// Called with the zero-based target page.
    pub fn on_change(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

fn pager_button(
    id: ElementId,
    icon: EndfieldIcon,
    target: Option<usize>,
    on_change: Option<IndexHandler>,
) -> EfIconButton {
    let button = EfIconButton::new(id, icon, IconButtonKind::Dark).disabled(target.is_none());
    match (target, on_change) {
        (Some(page), Some(handler)) => button.on_click(move |_, window, cx| handler(page, window, cx)),
        _ => button,
    }
}

impl RenderOnce for EfPager {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let (current, rest) = pager_text(self.page, self.pages);
        let prev = pager_prev(self.page, self.pages);
        let next = pager_next(self.page, self.pages);
        h_flex()
            .flex_none()
            .gap(px(8.0))
            .child(pager_button(
                sub(&self.id, "prev"),
                EndfieldIcon::ChevronLeft,
                prev,
                self.on_change.clone(),
            ))
            .child(
                h_flex()
                    .flex_none()
                    .child(ef_text(EfText::Counter, current, ef.ink, cx).whitespace_nowrap())
                    .child(ef_text(EfText::Counter, rest, ef.ink_secondary, cx).whitespace_nowrap()),
            )
            .child(pager_button(
                sub(&self.id, "next"),
                EndfieldIcon::ChevronRight,
                next,
                self.on_change,
            ))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, size};

    use super::*;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn wedge_tabs_are_forty_px_above_the_baseline() {
        assert_eq!(WEDGE_TAB_H, 40.0);
        assert_eq!(WEDGE_ROW_H - WEDGE_BASELINE, 40.0);
        assert_eq!(WEDGE_ROW_H, 42.0);
    }

    #[test]
    fn avatar_ring_sits_four_px_outside_the_circle() {
        assert_eq!(AVATAR_RING_R, 27.0);
        assert_eq!(AVATAR_RING_R - AVATAR_RING_W * 0.5 - AVATAR * 0.5, 4.0);
        assert_eq!(AVATAR_RING_R + AVATAR_RING_W * 0.5, 28.0);
        assert_eq!(AVATAR_TICK_R - (AVATAR_RING_R + AVATAR_RING_W * 0.5), 2.0);
    }

    #[test]
    fn only_finite_bounds_of_at_least_one_px_are_painted() {
        assert!(paintable(bounds(0.0, 0.0, 44.0, 44.0)));
        assert!(paintable(bounds(-10.0, 5.0, 1.0, 1.0)));
        assert!(!paintable(bounds(0.0, 0.0, 0.0, 44.0)));
        assert!(!paintable(bounds(0.0, 0.0, 44.0, 0.5)));
        assert!(!paintable(bounds(0.0, 0.0, -4.0, 44.0)));
        assert!(!paintable(bounds(f32::NAN, 0.0, 44.0, 44.0)));
        assert!(!paintable(bounds(0.0, 0.0, f32::INFINITY, 44.0)));
        assert!(!paintable(bounds(0.0, 0.0, 44.0, f32::NAN)));
    }

    #[test]
    fn crumb_trail_matches_the_header_row() {
        let parts = |names: &[&'static str]| -> Vec<SharedString> {
            names.iter().map(|name| SharedString::new_static(name)).collect()
        };
        let trail = crumb_trail(parts(&["COREPILOT", "NEXUS", "PROCESSES"]));
        let expected = [
            ("//", false),
            ("COREPILOT", false),
            ("/", false),
            ("NEXUS", false),
            ("/", false),
            ("PROCESSES", true),
        ];
        assert_eq!(trail.len(), expected.len());
        for ((text, current), (want_text, want_current)) in trail.iter().zip(expected) {
            assert_eq!(text.as_ref(), want_text);
            assert_eq!(*current, want_current);
        }
        let single = crumb_trail(parts(&["HUB"]));
        assert_eq!(single.len(), 2);
        assert_eq!(single[0], (SharedString::new_static("//"), false));
        assert_eq!(single[1], (SharedString::new_static("HUB"), true));
        assert!(crumb_trail(Vec::new()).is_empty());
    }

    #[test]
    fn selected_index_is_clamped_into_range() {
        assert_eq!(clamp_selected(0, 0), None);
        assert_eq!(clamp_selected(7, 0), None);
        assert_eq!(clamp_selected(1, 3), Some(1));
        assert_eq!(clamp_selected(2, 3), Some(2));
        assert_eq!(clamp_selected(5, 3), Some(2));
        assert_eq!(clamp_selected(usize::MAX, 1), Some(0));
    }

    #[test]
    fn none_selected_draws_no_active_tab() {
        assert_eq!(active_tab(0, 3, false), Some(0));
        assert_eq!(active_tab(5, 3, false), Some(2));
        assert_eq!(active_tab(0, 0, false), None);
        assert_eq!(active_tab(0, 3, true), None);
        assert_eq!(active_tab(2, 3, true), None);
        assert_eq!(active_tab(0, 0, true), None);
    }

    #[test]
    fn tabs_closer_than_six_px_take_the_inside_mark() {
        assert_eq!(tab_gap(TabsKind::Wedge), 4.0);
        assert_eq!(tab_gap(TabsKind::Capsule), 6.0);
        assert_eq!(tab_gap(TabsKind::Block), 2.0);
        assert_eq!(tab_mark(TabsKind::Wedge), FocusMark::Inside);
        assert_eq!(tab_mark(TabsKind::Block), FocusMark::Inside);
        // Six px apart is not "less than 6": capsules keep the mark outside their edge.
        assert_eq!(tab_mark(TabsKind::Capsule), FocusMark::Outside);
    }

    #[test]
    fn keycap_fill_runs_keycap_to_track_in_both_palettes() {
        for ef in [Ef::dark(), Ef::light()] {
            assert_eq!(keycap_fill(ef, 0.0), ef.keycap);
            assert_eq!(keycap_fill(ef, 0.5), motion::mix(ef.keycap, ef.track, 0.5));
            assert_eq!(keycap_fill(ef, 1.0), ef.track);
        }
        for t in [0.0, 0.25, 0.5, 1.0] {
            assert_eq!(keycap_fill(Ef::dark(), t), keycap_fill(Ef::light(), t));
        }
    }

    #[test]
    fn keycap_keyboard_activation_is_a_standard_single_click() {
        let event = keyboard_click();
        assert!(event.is_keyboard());
        assert!(event.standard_click());
        assert!(!event.is_secondary());
        assert!(!event.first_focus());
        assert_eq!(event.click_count(), 1);
        assert!(!event.modifiers().modified());
    }

    #[test]
    fn tab_keycaps_are_clickable_only_with_a_handler() {
        let root = ElementId::from("tabs");
        let plain = tab_keycap(&root, "cap-a", SharedString::new_static("Q"), SwapDir::Back, None);
        assert_eq!(plain.text.as_ref(), "Q");
        assert!(plain.id.is_none());
        assert!(plain.on_click.is_none());

        let handler: KeycapHandler = Rc::new(|_, _, _| {});
        let lead = tab_keycap(
            &root,
            "cap-a",
            SharedString::new_static("Q"),
            SwapDir::Back,
            Some(handler.clone()),
        );
        assert_eq!(lead.id, Some(sub(&root, "cap-a")));
        assert!(lead.on_click.is_some());
        let tail = tab_keycap(
            &root,
            "cap-b",
            SharedString::new_static("E"),
            SwapDir::Forward,
            Some(handler),
        );
        assert_eq!(tail.id, Some(sub(&root, "cap-b")));
        assert!(tail.on_click.is_some());
    }

    #[test]
    fn pager_text_is_two_digit_zero_padded() {
        assert_eq!(pager_text(0, 12), ("01".to_owned(), " / 12".to_owned()));
        assert_eq!(pager_text(8, 12), ("09".to_owned(), " / 12".to_owned()));
        assert_eq!(pager_text(11, 12), ("12".to_owned(), " / 12".to_owned()));
        assert_eq!(pager_text(40, 12), ("12".to_owned(), " / 12".to_owned()));
        assert_eq!(pager_text(0, 3), ("01".to_owned(), " / 03".to_owned()));
        assert_eq!(pager_text(99, 120), ("100".to_owned(), " / 120".to_owned()));
        assert_eq!(pager_text(0, 0), ("00".to_owned(), " / 00".to_owned()));
    }

    #[test]
    fn pager_ends_disable_at_the_limits() {
        assert_eq!(pager_prev(0, 12), None);
        assert_eq!(pager_next(0, 12), Some(1));
        assert_eq!(pager_prev(5, 12), Some(4));
        assert_eq!(pager_next(5, 12), Some(6));
        assert_eq!(pager_prev(11, 12), Some(10));
        assert_eq!(pager_next(11, 12), None);
        assert_eq!(pager_prev(30, 12), Some(10));
        assert_eq!(pager_next(30, 12), None);
        assert_eq!(pager_prev(0, 1), None);
        assert_eq!(pager_next(0, 1), None);
        assert_eq!(pager_prev(0, 0), None);
        assert_eq!(pager_next(0, 0), None);
    }
}
