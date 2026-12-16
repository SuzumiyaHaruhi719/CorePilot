//! Keyboard access and the focus mark (`design-system/R4-CAPABILITIES.md` section 1 and
//! Revision 4.1 parts A and H).
//!
//! Every clickable component is a tab stop through [`focusable`] or [`focusable_with`]: `Enter`
//! and `Space` do what a click does. While a tab stop has focus and the last input was the
//! keyboard, a 2 px `yellow_line` outline follows the element's shape where its [`FocusMark`]
//! puts it; a mouse click never shows it, and it appears and disappears at once.
//!
//! A modal overlay holds a [`trap`]: a handle that is not a tab stop, takes focus when it is made
//! and is listed while it lives, so the shell can keep `Tab` inside the newest one
//! ([`active_trap`]).

use std::cell::RefCell;
use std::sync::Arc;

use gpui_kit::{
    AbsoluteLength, App, Div, ElementId, FocusHandle, Global, InteractiveElement as _,
    KeyDownEvent, Keystroke, ParentElement as _, Pixels, SharedString, Stateful,
    StyleRefinement, Styled as _, WeakFocusHandle, Window, div, px,
};

use super::tokens::Ef;

/// Width of the focus outline in px.
const MARK_WIDTH: f32 = 2.0;
/// Gap in px between the element's edge and the inner edge of an [`FocusMark::Outside`] outline.
const MARK_GAP: f32 = 3.0;

/// Where the focus mark sits relative to its element's edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FocusMark {
    /// A 2 px `yellow_line` outline `3` px outside the element's edge, with the element's corner
    /// radius + 3 (a capsule stays a capsule, a circle a circle, a square corner gets radius 3).
    Outside,
    /// For an element whose neighbours are closer than 6 px, or whose parent clips it: a 2 px
    /// `yellow_line` line at inset 0 with the element's own corner radius, and directly inside
    /// that a 1 px `on_yellow` line, so it reads on a dark and on a yellow fill. Nothing of it
    /// lies outside the element. Inset 0 is the inner edge of any border the element has: its
    /// own border is painted over its children, and an element that clips cuts at that edge.
    Inside,
    /// As [`FocusMark::Outside`], but `g` px outside the edge instead of 3 (corner radius + `g`);
    /// a negative `g` counts as 0.
    Gap(f32),
}

impl FocusMark {
    /// How far the mark's box reaches past the element's edge, in px.
    fn reach(self) -> f32 {
        match self {
            FocusMark::Outside => MARK_GAP + MARK_WIDTH,
            FocusMark::Inside => 0.0,
            FocusMark::Gap(gap) => gap.max(0.0) + MARK_WIDTH,
        }
    }

    /// Offset of the mark's box from the padding edge of an element side with a `border` px
    /// border (absolute children are placed inside the border). `Outside` and `Gap` measure from
    /// the element's outer edge (−5 for `Outside` on a side without a border); `Inside` is 0 on
    /// every side, inside the border, where the element's own border does not paint over it.
    fn inset(self, border: f32) -> f32 {
        match self {
            FocusMark::Inside => 0.0,
            FocusMark::Outside | FocusMark::Gap(_) => -(border.max(0.0) + self.reach()),
        }
    }

    /// Corner radius of the mark's box for an element corner of `radius` px. The outline is drawn
    /// inside that box, so outside the element its inner edge keeps the element's radius plus
    /// the gap; `Inside` takes the element's own radius.
    fn radius(self, radius: f32) -> f32 {
        radius.max(0.0) + self.reach()
    }
}

/// Corner radius of the 1 px `on_yellow` line of an [`FocusMark::Inside`] mark: concentric with
/// the element's corner of `radius` px, one outline width further in.
fn inner_line_radius(radius: f32) -> f32 {
    (radius.max(0.0) - MARK_WIDTH).max(0.0)
}

fn key(id: impl Into<ElementId>, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.into()), SharedString::new_static(name))
}

/// The tab stop [`focusable`] keeps for `id` in keyed state, made if it does not exist yet, for a
/// component that has to move focus (`window.focus(&handle(..), cx)`). Render time only, and in
/// the same element namespace as the `focusable` call for `id`.
pub fn handle(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(key(id, "ef-focus"), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone()
}

/// True for `Enter` or `Space` pressed without a modifier.
fn activates(keystroke: &Keystroke) -> bool {
    matches!(keystroke.key.as_str(), "enter" | "space") && !keystroke.modifiers.modified()
}

/// True while `handle` has focus and the last input was the keyboard: when the mark shows.
fn marked(handle: &FocusHandle, window: &Window) -> bool {
    handle.is_focused(window) && window.last_input_was_keyboard()
}

/// A style length in px; unset is 0.
fn length(value: Option<AbsoluteLength>, rem: Pixels) -> f32 {
    value.map_or(0.0, |value| f32::from(value.to_pixels(rem)).max(0.0))
}

/// The focus mark of an element styled `style`, placed as `kind` says: an absolutely placed
/// outline, no fill, no glow.
fn draw_mark(style: &StyleRefinement, rem: Pixels, kind: FocusMark, ef: &Ef) -> Div {
    let borders = &style.border_widths;
    let corners = &style.corner_radii;
    let [top_left, top_right, bottom_right, bottom_left] = [
        corners.top_left,
        corners.top_right,
        corners.bottom_right,
        corners.bottom_left,
    ]
    .map(|corner| length(corner, rem));
    let outline = div()
        .absolute()
        .top(px(kind.inset(length(borders.top, rem))))
        .right(px(kind.inset(length(borders.right, rem))))
        .bottom(px(kind.inset(length(borders.bottom, rem))))
        .left(px(kind.inset(length(borders.left, rem))))
        .rounded_tl(px(kind.radius(top_left)))
        .rounded_tr(px(kind.radius(top_right)))
        .rounded_br(px(kind.radius(bottom_right)))
        .rounded_bl(px(kind.radius(bottom_left)))
        .border_2()
        .border_color(ef.yellow_line);
    match kind {
        FocusMark::Inside => outline.child(
            div()
                .absolute()
                .inset_0()
                .rounded_tl(px(inner_line_radius(top_left)))
                .rounded_tr(px(inner_line_radius(top_right)))
                .rounded_br(px(inner_line_radius(bottom_right)))
                .rounded_bl(px(inner_line_radius(bottom_left)))
                .border_1()
                .border_color(ef.on_yellow),
        ),
        FocusMark::Outside | FocusMark::Gap(_) => outline,
    }
}

/// [`focusable_with`] with the mark [`FocusMark::Outside`].
pub fn focusable(
    el: Stateful<Div>,
    id: impl Into<ElementId>,
    enabled: bool,
    on_activate: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    focusable_with(el, id, enabled, FocusMark::Outside, on_activate, window, cx)
}

/// Makes `el` the tab stop kept for `id` (in document order): `Enter` or `Space` on it while it
/// has focus calls `on_activate` on key down (`Space` does not scroll; a held key does not repeat
/// it), and the focus mark placed as `mark` says is added as its last child while it shows. The
/// mark takes the corner radii and borders `el` has when it is passed, so call this after styling
/// it; with [`FocusMark::Outside`] or [`FocusMark::Gap`], `el` must not clip its children.
/// With `enabled = false`, `el` is returned as it is: no handle is tracked, it is not a tab stop.
pub fn focusable_with(
    mut el: Stateful<Div>,
    id: impl Into<ElementId>,
    enabled: bool,
    mark: FocusMark,
    on_activate: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let handle = handle(id, window, cx);
    if !enabled {
        return el;
    }
    let shown = marked(&handle, window)
        .then(|| draw_mark(el.style(), window.rem_size(), mark, Ef::of(cx)));
    let target = handle.clone();
    // Capture phase: every key-down of the key, its held repeats included, is taken before the
    // element's own key-up click mapping can arm, so a click handler that is also `on_activate`
    // runs once per press; a held repeat runs nothing.
    el.track_focus(&handle)
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            if !activates(&event.keystroke) || !target.is_focused(window) {
                return;
            }
            cx.stop_propagation();
            if event.is_held {
                return;
            }
            on_activate(window, cx);
        })
        .children(shown)
}

/// True while the tab stop kept for `id` has focus and the last input was the keyboard, the
/// condition of the focus mark; for components that draw their own mark.
pub fn focused(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> bool {
    let handle = handle(id, window, cx);
    marked(&handle, window)
}

/// The traps made so far, oldest first, held weakly; dead entries are dropped whenever it is
/// touched.
#[derive(Default)]
struct Traps(RefCell<Vec<WeakFocusHandle>>);

impl Global for Traps {}

/// Drops the entries of `entries` that `upgrade` no longer resolves, keeping their order, and
/// returns the newest live one.
fn newest_alive<W, S>(entries: &mut Vec<W>, upgrade: impl Fn(&W) -> Option<S>) -> Option<S> {
    entries.retain(|entry| upgrade(entry).is_some());
    entries.last().and_then(upgrade)
}

/// The focus trap of a modal overlay, kept for `id` in keyed state. It is not a tab stop; while
/// it lives it is listed (weakly) for [`active_trap`]. The first time it is made it takes focus,
/// so the overlay owns the keyboard from the moment it opens; no mark is drawn for it. The caller
/// tracks it on the overlay's root (`track_focus`). Render time only.
pub fn trap(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(key(id, "ef-trap"), cx, |window, cx| {
            let trap = cx.focus_handle().tab_stop(false);
            let traps = cx.default_global::<Traps>().0.get_mut();
            traps.retain(|entry| entry.upgrade().is_some());
            traps.push(trap.downgrade());
            // Deferred to the end of the draw, so the frame that opens the overlay is followed
            // by one that shows the new focus (the mark of the element behind it goes away).
            let target = trap.clone();
            window.defer(cx, move |window, cx| target.focus(window, cx));
            trap
        })
        .read(cx)
        .clone()
}

/// The newest [`trap`] still alive, if any.
pub fn active_trap(cx: &App) -> Option<FocusHandle> {
    let traps = cx.try_global::<Traps>()?;
    newest_alive(&mut traps.0.borrow_mut(), WeakFocusHandle::upgrade)
}

#[cfg(test)]
mod tests {
    use std::rc::{Rc, Weak};

    use gpui_kit::rems;

    use super::*;

    #[test]
    fn enter_and_space_activate_only_without_modifiers() {
        let parse = |text: &'static str| Keystroke::parse(text).expect("keystroke");
        assert!(activates(&parse("enter")));
        assert!(activates(&parse("space")));
        assert!(!activates(&parse("ctrl-enter")));
        assert!(!activates(&parse("shift-space")));
        assert!(!activates(&parse("alt-enter")));
        assert!(!activates(&parse("tab")));
        assert!(!activates(&parse("a")));
    }

    #[test]
    fn outside_mark_is_concentric_three_px_out() {
        let mark = FocusMark::Outside;
        // A square corner: the outline's inner edge gets radius 3 (box radius 5, border 2).
        assert_eq!(mark.radius(0.0), 5.0);
        assert_eq!(mark.radius(0.0) - MARK_WIDTH, 3.0);
        assert_eq!(mark.radius(2.0) - MARK_WIDTH, 5.0);
        // A capsule 30 high (radius 15) gets a box 40 high with radius 20: still a capsule.
        assert_eq!(mark.radius(15.0), (30.0 + 2.0 * 5.0) / 2.0);
        // A circle 16 across stays a circle 26 across.
        assert_eq!(mark.radius(8.0), (16.0 + 2.0 * 5.0) / 2.0);
        assert_eq!(mark.radius(-4.0), 5.0);
        // The box reaches 5 px past the outer edge, measured outside any border.
        assert_eq!(mark.inset(0.0), -5.0);
        assert_eq!(mark.inset(1.0), -6.0);
        assert_eq!(mark.inset(-1.0), -5.0);
    }

    #[test]
    fn inside_mark_lies_on_the_element_edge() {
        let mark = FocusMark::Inside;
        // The box sits at inset 0 with the element's own radius: on the outer edge without a
        // border, and inside a border (the element's own border paints over its children).
        assert_eq!(mark.inset(0.0), 0.0);
        assert_eq!(mark.inset(1.0), 0.0);
        assert_eq!(mark.inset(-2.0), 0.0);
        assert_eq!(mark.radius(0.0), 0.0);
        assert_eq!(mark.radius(6.0), 6.0);
        assert_eq!(mark.radius(-3.0), 0.0);
        // The 1 px dark line runs directly inside the 2 px yellow one, concentric with it.
        assert_eq!(inner_line_radius(6.0), 4.0);
        assert_eq!(inner_line_radius(15.0), (30.0 - 2.0 * MARK_WIDTH) / 2.0);
        assert_eq!(inner_line_radius(1.0), 0.0);
        assert_eq!(inner_line_radius(0.0), 0.0);
        assert_eq!(inner_line_radius(-5.0), 0.0);
    }

    #[test]
    fn gap_mark_sits_g_px_out() {
        let mark = FocusMark::Gap(8.0);
        // The outline's inner edge runs 8 px out with the element's radius + 8.
        assert_eq!(mark.inset(0.0), -10.0);
        assert_eq!(mark.inset(1.0), -11.0);
        assert_eq!(mark.radius(0.0) - MARK_WIDTH, 8.0);
        assert_eq!(mark.radius(4.0), 14.0);
        assert_eq!(mark.radius(-1.0), 10.0);
        // Gap(3) is Outside; a negative gap counts as 0.
        assert_eq!(FocusMark::Gap(MARK_GAP).inset(2.0), FocusMark::Outside.inset(2.0));
        assert_eq!(FocusMark::Gap(MARK_GAP).radius(7.0), FocusMark::Outside.radius(7.0));
        assert_eq!(FocusMark::Gap(-4.0).inset(0.0), -MARK_WIDTH);
        assert_eq!(FocusMark::Gap(-4.0).radius(3.0), 3.0 + MARK_WIDTH);
    }

    #[test]
    fn style_lengths_resolve_to_px() {
        let rem = px(16.0);
        assert_eq!(length(None, rem), 0.0);
        assert_eq!(length(Some(px(13.0).into()), rem), 13.0);
        assert_eq!(length(Some(rems(0.5).into()), rem), 8.0);
        assert_eq!(length(Some(px(-3.0).into()), rem), 0.0);
    }

    #[test]
    fn registry_drops_dead_entries_and_answers_the_newest_live_one() {
        let first = Rc::new(1);
        let second = Rc::new(2);
        let third = Rc::new(3);
        let mut entries: Vec<Weak<i32>> = vec![
            Rc::downgrade(&first),
            Rc::downgrade(&second),
            Rc::downgrade(&third),
        ];
        assert_eq!(newest_alive(&mut entries, Weak::upgrade), Some(third.clone()));
        assert_eq!(entries.len(), 3);

        // The newest closes: the one before it is active again; the dead entry is dropped.
        drop(third);
        assert_eq!(newest_alive(&mut entries, Weak::upgrade), Some(second.clone()));
        assert_eq!(entries.len(), 2);

        // A dead entry in the middle is dropped and the order of the rest is kept.
        let fourth = Rc::new(4);
        entries.push(Rc::downgrade(&fourth));
        drop(second);
        assert_eq!(newest_alive(&mut entries, Weak::upgrade), Some(fourth.clone()));
        let left: Vec<i32> = entries.iter().filter_map(Weak::upgrade).map(|rc| *rc).collect();
        assert_eq!(left, vec![1, 4]);

        drop(first);
        drop(fourth);
        assert_eq!(newest_alive(&mut entries, Weak::upgrade), None);
        assert!(entries.is_empty());
    }
}
