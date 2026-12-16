# Revision 4 · what the views still need from the design system

The review of the migrated views (16 files, `.tmp/waved_summary.md`) left 143 items open. Most of
them are the same few gaps in `corepilot_theme::ef`. This file closes the ones that are regressions
against the old app or break a product rule. It is additive: no existing call changes its look or
its behaviour unless a section says so. Notation and tokens as in [COMPONENTS.md](COMPONENTS.md) and
[R3-CONTROLS.md](R3-CONTROLS.md).

Product rules behind it: every user action is answered by motion, **including closing** (the user's
standing rule); everything clickable is reachable and operable from the keyboard (the old app built
its controls on a focusable button; the migration lost that).

## 1. Keyboard access and the focus mark (new module `ef/focus.rs`, used by every module)

### 1.1 The helper

`pub fn focusable(el: Stateful<Div>, id: impl Into<ElementId>, enabled: bool, on_activate: impl Fn(&mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) -> Stateful<Div>`

- Keeps one `FocusHandle` per `id` in keyed state (a tab stop, in document order). `enabled = false`:
  no handle is tracked, the element is not a tab stop.
- `Enter` and `Space` on the focused element call `on_activate` (key down; `Space` does not scroll).
- Returns the element with the handle tracked and the focus mark (1.2) added as its **last** child.
- `pub fn focused(id, window, cx) -> bool` for components that draw their own mark.

### 1.2 The focus mark

The game marks the element under keyboard or controller focus with a yellow outline in the
element's own shape (`aim_*` sprites of the prefab). Ours: an outline 2 px wide in `yellow_line`,
3 px outside the element's edge on every side, with the element's corner radius + 3 (a capsule stays
a capsule, a circle a circle, a square corner gets radius 3). No fill, no glow. It is shown only
while the element has focus **and** the last input was the keyboard (`window.last_input_was_keyboard()`);
a mouse click never shows it. It appears and disappears at once (no frames at rest). It is an
absolutely placed child with inset −5 and must not be clipped by its own element.

### 1.3 Where

Every clickable component becomes a tab stop that `Enter` / `Space` activates exactly as a click
does (same handler, same disabled rule): `EfButton` (every kind), `EfPill`, `EfIconButton`, each
tab of `EfTabs`, a clickable `EfKeycap`, each item of `EfSideRail` and of `EfAvatarSwitcher`,
`EfToggle`, `EfCheckbox`, each button of `EfStepper`, a clickable `EfSwatch`, a clickable `EfChip`,
a clickable `EfTableRow`, each enabled item of `EfMenu`, a nav `EfPlate`, a clickable cell of
`EfCells`, a clickable `EfCallout`.

- `EfSegmented`: the whole control is **one** tab stop; `Left` / `Right` (and `Up` / `Down`) select
  the previous / next option and fire `on_change`; the focus mark surrounds the track.
- `EfDropdown`: the field is a tab stop; `Enter`, `Space` or `Down` opens the menu and moves focus
  to the checked item; in the menu `Up` / `Down` move focus, `Enter` picks, `Escape` closes and
  returns focus to the field.
- `EfSlider` (already a tab stop): besides `Left` / `Right` it takes `Down` / `Up` (same as `Left` /
  `Right`), `PageDown` / `PageUp` (a tenth of the range, snapped to `step`), `Home` / `End`.
  Each key fires `on_change` and `on_commit`.
- `EfInput` is unchanged (the kit's input already takes focus).

Unit tests: the pure parts (the slider's key-to-value function; the segmented control's next-index
function with disabled options skipped if it has any).

## 2. `motion::swap`: the leaving layer is inert (`motion.rs`)

Today the leaving layer stays hit-testable for `dur::LEAVE`: a click during a chamber change can
land on a control that is on its way out. Layer order becomes: leaving content, then a transparent
full-size blocker that swallows pointer events, then the entering content. Nothing else about the
swap changes (ids, timing, first mount).

## 3. Leaving (`motion.rs` and the components that close)

### 3.1 `motion::presence`

`pub fn presence(id: impl Into<ElementId>, show: bool, leave_ms: u64, window: &mut Window, cx: &mut App) -> Option<f32>`

`Some(t)` while the thing is shown or still leaving, `None` once it is gone. `t` is the eased amount
(curve E): it rises 0 → 1 over `dur::ENTER` when `show` turns true (first mount with `show = true`:
1 at once, no entrance; the caller's own entrance motion stays what it is) and falls 1 → 0 over
`leave_ms` when `show` turns false. With motion off: `Some(1.0)` or `None`. Frames only while moving.

### 3.2 `motion::Lingering<T>`

A view-side holder for the data of something that is closing:
`pub struct Lingering<T>`, `new()`, `set(&mut self, value: Option<T>)` (a `Some` replaces the value;
a `None` keeps the last value and marks it leaving), `shown(&self) -> bool`, `get(&self) -> Option<&T>`
(the live value or the one that is leaving), `clear(&mut self)` (forget it; call when `presence`
returned `None`). Pure; unit-tested.

### 3.3 Components take the amount

Each of these gets `pub fn presence(self, t: f32) -> Self` (default 1.0 = today's look):

| Component | At amount `t` (1 = fully there) |
|---|---|
| `EfConfirmBar` | the band's height wipe closes toward its centre line (the reverse of `BAND_IN`): visible height × `t`, content opacity `t`. Callers pass `leave_ms = dur::BAND_OUT`. |
| `EfDialog` | panel opacity `t` and offset `(1 − t) × 14` px down; callers pass `dur::LEAVE`. |
| `EfScrim` | opacity `t`. |
| `EfMenu` | opacity `t` and a top-down clip: visible height × `t`; callers (`EfDropdown` itself, context menus) pass `dur::LEAVE`. `EfDropdown` uses `presence` for its own menu: closing is animated without any change at its call sites. |
| `EfHazardBanner` | opacity `t`; with `.collapse(true)` also height × `t` (measured height, see 3.4). |
| `EfToast` | unchanged (the shell's swap already moves it). |

### 3.4 `motion::collapse`

`pub fn collapse(id: impl Into<ElementId>, t: f32, child: impl IntoElement, window: &mut Window, cx: &mut App) -> AnyElement`:
wraps `child` in a clipped box whose height is `t ×` the child's own measured height (measured in
prepaint, kept in keyed state; first frame: the full height). For rows and banners whose height
depends on their content. With `t = 1` it adds nothing but the measurement.

## 4. `EfInput` (`field.rs`)

- `pub fn cleanable(self, on: bool) -> Self`: while the text is not empty, a 16 px disc (`pill` fill,
  9 px `Close` glyph in `on_dark`; hover fill `pill_hover`) sits 8 px from the right end, vertically
  centred; a click (or `Enter` / `Space` on it) empties the input and gives it focus. The input's
  right padding grows by 24 while the disc shows.
- `pub fn disabled(self, on: bool) -> Self`: forwards to the kit input's disabled state every
  render; the field is drawn at opacity 0.502 and is not a tab stop.

## 5. `EfButton::selected` (`button.rs`)

`pub fn selected(self, on: bool) -> Self`. For kind `Secondary` a selected button is the chosen
state of a set, drawn like the active cell of `EfSegmented`: fill `mix(capsule, capsule_hover, t)`,
1 px `capsule_rim`, inner ring `capsule_ring`, label and icon `capsule_ink`. Other kinds ignore it.
The change between the two looks fades over `dur::TAB_ON`.

## 6. Re-selecting (`control.rs`, `field.rs`)

`EfSegmented::on_reselect(self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self` and
`EfDropdown::on_reselect(...)`: called when the user picks the option that is already selected
(a click on the active cell; a pick of the checked menu item). `on_change` keeps firing only on a
change. Without `on_reselect` such a pick does nothing, as today.

## 7. Toasts from views (`crates/corepilot-ui`: `app_model.rs`, `shell/root_shell.rs`)

`CorePilotGlobal::toast(cx: &mut App, tone: EfTone, text: impl Into<SharedString>)` queues a toast;
the shell shows it exactly as its own toasts (S6: same component, hold, cap of 10). Implementation:
a queue in the global that `RootShell` drains when the global changes; the shell's private
`push_toast` stays the single place that mounts one.

Text rule for the completion toasts G3 asks for (no invented copy): the label of the control that
started the action, in the current language, followed by ` · 完成` / ` · DONE` on success
(tone `Ok`) or ` · 失败` / ` · FAILED` on failure (tone `Danger`). Where the old app already showed
its own result text for that action, that text is used instead.

## 8. Decisions that were open

- **Direction of Q / E.** `E` (next) always enters `Forward` and `Q` (previous) always `Back`, also
  when the section wraps around; a direct pick (click, digit) is `Forward` when the index grows and
  `Back` otherwise. This replaces "Forward when the index grows else Back" in the page sections H, N
  and P for the Q / E case.
- **Stage key.** The theme mode leaves the stage key of S3: a theme flip no longer rebuilds or
  resets the chamber. The flip's own motion is the shell's theme dip.
- **Toasts** are not dismissable and do not pause on hover (they are 1.5 s status lines, not
  dialogs).
- **Sort and filter of virtual lists** stay cuts: a list that re-sorts on every telemetry tick must
  not animate rows. Rows that the *user* removes (delete, end task) leave through the list's parent
  `presence` only where the list is not virtualized.

- **Updater install cannot be orphaned.** Found by the review: the install phase lived only in the
  updater modal, `Escape` could drop the modal in the middle of an install, and a reopened modal
  started at Idle with INSTALL enabled, so a second install could run beside the first. Rule:
  `CorePilotGlobal` holds `update_installing: bool` (`set_update_installing(cx, bool)`,
  `update_installing(cx) -> bool`); the modal sets it when an install starts and clears it when the
  install ends in any way; while it is set the shell's `Escape` and scrim do not close the modal,
  and a modal opened while it is set shows the installing state with INSTALL disabled.

## 9. Acceptance

1. `cargo check` and tests pass with zero warnings; no `#[allow]`, no dead code.
2. Every existing call compiles unedited and renders as before.
3. A still page renders zero frames; `presence` and `collapse` schedule frames only while moving.
4. Tab reaches every control of a page in reading order; `Enter` / `Space` does what a click does;
   the yellow outline shows only for keyboard focus.

---

# Revision 4.1 · decisions after the first implementation (2026-11-20)

Revision 4 is in the tree. Its checkers left questions the text above did not answer. These are
the answers; where one contradicts a line above, this one holds.

## A. `ef/focus.rs`

1. **Where the mark sits.** `pub enum FocusMark { Outside, Inside, Gap(f32) }`.
   - `Outside`: section 1.2 as built.
   - `Inside`: for an element whose neighbours are closer than 6 px, or whose parent clips it. The
     mark is drawn on the element's own edge instead of outside it: a 2 px `yellow_line` border at
     inset 0 with the element's own corner radius, and directly inside that a 1 px line in
     `on_yellow`, so it reads on a dark fill (the yellow line) and on a yellow fill (the dark line).
     Nothing of it lies outside the element, so no sibling paints over it and no parent clips it.
   - `Gap(g)`: as `Outside`, but `g` px outside the edge instead of 3 (corner radius + `g`).
2. `pub fn focusable_with(el, id, enabled, mark: FocusMark, on_activate, window, cx) -> Stateful<Div>`;
   `focusable(..)` is `focusable_with(.., FocusMark::Outside, ..)` and keeps its signature.
3. `pub fn handle(id, window, cx) -> FocusHandle`: the handle `focusable` keeps for `id` (made if
   it does not exist yet), for a component that has to move focus. Render time only.
4. **A held key does not repeat the click**: the key-down handler returns at once when
   `event.is_held`.
5. Tests: the inset and radius of each of the three marks as pure functions.

## B. Which mark each component uses

`Inside`: each cell of `EfCells`; each item of `EfSideRail`; each tab of `EfTabs` whose variant puts
its tabs less than 6 px apart (the `Block` variant; check the others against their own gap
constants); each row of `EfMenu`; `EfTableRow`; `EfDataBand`.
`Gap(8.0)`: `EfSwatch` (outside its selection halo, which reaches 7 px).
`Outside`: everything else.

## C. Corrections to the list of section 1.3

- `EfCallout` is withdrawn: there is no clickable callout. The hub's own click targets over its
  callouts and modules become tab stops in the view (`focusable_with(.., Inside, ..)`), with the
  other view changes.
- Added: an `EfDataBand` with `on_click` and an `EfBadge` with `on_click` are tab stops like every
  other clickable component.

## D. `EfDropdown` and `EfMenu` (`field.rs`)

- Opening the menu (keyboard or click) sets a pending flag in the dropdown's state. On the first
  render of the open menu the checked row (the first enabled row when none is checked) takes focus
  through `window.focus(&focus::handle(row id, ..))` and the flag is cleared.
- Closing by `Escape` or by a pick returns focus to the field's handle.
- `Up` / `Down` in the menu move focus among the enabled rows and hold at the ends.
- `EfInput::disabled`: the kit already dims its text and leading icon by 0.5. The field applies
  0.502 to its own parts only (well, base line, placeholder, clean disc), not to its root, so
  nothing is dimmed twice.

## E. `EfSegmented` (`control.rs`)

- `Enter` / `Space` on the focused control call `on_reselect(selected)` when one is set, else
  nothing (the same as a click on the active cell).
- With no option selected (`selected >= options.len()`): `Right` / `Down` select the first enabled
  option, `Left` / `Up` the last one.
- At the ends the arrows hold; they do not wrap. Confirmed.

## F. Shell (`app_model.rs`, `shell/root_shell.rs`)

- `CorePilotGlobal::request_theme(cx: &mut App, mode: EndfieldMode)`: queued in the same inbox as
  the toasts; the shell applies it through the very path of its own theme button (dip, swap,
  persist). A request for the mode already shown does nothing. Settings will call this instead of
  writing the store itself, so a flip from Settings gets the dip too.
- Toasts queued while no shell exists are shown when a shell is created.

## G. Accepted as built (recorded, no change)

`EfAvatarSwitcher`: the mark surrounds the whole item. A busy `EfButton` stays a tab stop and
ignores `Enter` / `Space`, as it ignores clicks. A keyboard activation hands the click handler
`ClickEvent::default()`. `EfScrim::presence` fades the dim layer only. `EfConfirmBar` closes by
height toward its centre line (the words "the reverse of `BAND_IN`" in 3.3 are dropped). The toast
queue and the install flag live in `ShellInbox`; the API on `CorePilotGlobal` is as specified. For
`dur::LEAVE` after a toast leaves, the strip it sat in does not take clicks.

## H. `Tab` moves focus (decided by the user on 2026-11-20)

`Tab` used to be "back to the hub / last chamber", so nothing moved focus from one tab stop to the
next and acceptance 9.4 could not be met.

1. `main.rs`: `tab` is bound to a new action `FocusNext` and `shift-tab` to a new action
   `FocusPrev`, both in the `CorePilotRoot` context. `ToggleOrbital` keeps its action and its
   handler but has no key any more (`Esc` still goes back to the hub).
2. `shell/root_shell.rs`: the two actions call `window.focus_next(cx)` / `window.focus_prev(cx)`,
   then apply rule 4. The hub's footer hint loses its last entry: it reads
   `CTRL+K 命令面板 · CTRL+1-6 跳转` (the same cut in its English twin).
3. Order is the order of the tab stops on screen (document order). Nothing else about focus
   changes: a click still focuses what it hits, the mark still shows for keyboard focus only.
4. **A modal overlay keeps `Tab` inside it** (otherwise `Tab` then `Enter` could press a button
   behind a confirm bar or a dialog).
   - `ef/focus.rs`: `pub fn trap(id, window, cx) -> FocusHandle` keeps one handle per `id` in keyed
     state. The handle is not a tab stop. While it lives it is listed, weakly, in a registry global;
     dead entries are dropped whenever the registry is touched. The first time it is made it takes
     focus (so the overlay owns the keyboard from the moment it opens; no mark is drawn for it).
     The caller tracks it on the overlay's root. `pub fn active_trap(cx: &App) -> Option<FocusHandle>`
     is the newest trap still alive.
   - `ef/overlay.rs`: `EfDialog` (its panel) and `EfConfirmBar` (its band) each hold a trap.
     The shell's command palette holds one too if it is not built on `EfDialog`.
   - The shell, after a `FocusNext` / `FocusPrev`: if there is an active trap and focus is not
     inside it (`trap.contains_focused(window, cx)`), it repeats the same move, at most 64 times,
     until focus is inside; if it never is (the overlay has no tab stop), it focuses the trap itself.

## I. Settled while Revision 4.1 was being built (2026-11-20)

- `EfSwatch` uses the `Inside` mark, not `Gap(8.0)`: in the real layouts swatches sit 6 to 8 px
  apart, so a mark outside the halo is painted over by the next swatch. This replaces the
  `EfSwatch` line of part B.
- A sortable column of `EfTableHead` (one with `on_sort`) is a tab stop with the `Inside` mark;
  `Enter` / `Space` sort as a click does.
- `EfSegmented` with no option selected: `Enter` / `Space` do nothing (there is no active cell).
- When an overlay closes, its trap is gone and nothing has focus; the next `Tab` starts from the
  first tab stop on screen. Returning focus to what opened the overlay is not specified yet.
- The trap takes focus at the end of the effect cycle that first draws its overlay
  (`window.defer`), not during render. Accepted.
- The same holds for an opening `EfDropdown` menu (D): the row's handle is taken and the pending
  flag cleared in the menu's first render, and focus moves at the end of that effect cycle
  (GPUI does not redraw for a focus change made while it draws, so a move inside the render would
  leave the field's mark painted beside the row's). Accepted.
- An opening menu never focuses a disabled row: a checked row that is disabled is passed over for
  the first enabled row. A menu closed by a click outside it does not move focus.

## J. `motion::leaving` (`motion.rs`; found while the views' adoption was specified)

`presence` rises 0 → 1 over `dur::ENTER` whenever `show` turns true (the shell's theme dip needs
that). A bar, a dialog, a menu and a banner already have an entrance of their own, so driving them
with `presence` would stack two entrances. They are driven by a sibling that only ever moves on
the way out:

`pub fn leaving(id: impl Into<ElementId>, show: bool, leave_ms: u64, window: &mut Window, cx: &mut App) -> Option<f32>`

- `show` true, and it was gone (never mounted, or its leave had ended): `Some(1.0)` at once, no
  frame requested. The component's own entrance is the entrance.
- `show` turns false: `Some(t)` with `t` falling 1 → 0 on curve E over `leave_ms`, then `None`.
- `show` turns true again while it still leaves: `t` turns back from the amount reached to 1 over
  `dur::ENTER` (the same as `presence`).
- With motion off: `Some(1.0)` or `None`. Frames are requested only while it moves.

It shares `PresenceState` with `presence` and keeps its state under its own name
(`"ef-leaving"`), so one `id` can be used with either function. `presence` and every caller of
it stay unchanged (`EfDropdown` keeps its generation key). Tests, beside the four of `presence`:
`leaving_opens_at_rest` (gone → shown: 1.0, not moving), `leaving_falls_over_leave`,
`leaving_reopened_mid_way_turns_back`, `leaving_without_motion_snaps`.

`EfMenu::inert` (`field.rs`) becomes public with the same behaviour, for the menus views mount
themselves: `pub fn inert(self, on: bool) -> Self`, "no hover, no pick, no tab stop: a menu that
is leaving".

## K. Settled by the shell part of Revision 4.1 (2026-11-20)

- A theme request presses the shell's theme button exactly when the asked mode is not the one the
  stage shows or is dipping to. A request made during a dip for the mode still on screen turns the
  dip back; every request ends on the mode it asked for. Only the newest pending request is kept.
- A theme request queued while no shell exists is applied when a shell is created, like the toasts.
- The command palette holds a focus trap of its own (`"cmd-palette-trap"`); its input takes focus
  one draw after the palette opens, after the trap's deferred focus. Accepted.

## L. Found by driving the built app from the keyboard (2026-11-20)

The hidden capture can now post keys (`.tmp/tools/cap.ps1 -PostKeys "9,9,13"`), so Revision 4
and 4.1 were seen working for the first time: `Tab` walks the tab stops in document order, the
marks draw (capsule, circle, `Inside` on cells), `Enter` on the bezel's CMD button opens the
palette, `Tab` stays inside it, `Escape` closes it.

- `EfIconButton` uses the `Inside` mark instead of `Outside`. Icon buttons sit in tight rows and
  against clipping edges: the `Outside` mark of the bezel's theme button is cut by the window's
  top edge (measured on the capture).
- The hub's tiles and tabs are not tab stops: they are reached through the palette (`CTRL+K`)
  and `CTRL+1-6`. Its tab stops are the bezel's controls, the status chip, the two segmented
  controls and, after R5 B15, the four callouts. Accepted.

## M. A leaving overlay takes no pointer input (found by the fan wizard, 2026-11-20)

Guarding single handlers (R5 A1.3) cannot cover everything inside a dialog: the fan wizard's body
holds a button, sliders, a segmented control and a toggle that would still act during the 130 ms
of its leave. Rule, in `ef/overlay.rs`: while its amount is below 1 (`.presence(t)` with `t < 1`),
`EfDialog` covers its panel, and `EfConfirmBar` its band, with a transparent layer that occludes
(the last child, `.absolute().inset_0().occlude()`), so nothing in it can be hovered or clicked;
their key handlers (`Escape`) return. At `t = 1` nothing is added. `EfMenu` already has `inert`.
The guards R5 asks for stay (they also cover the keyboard).
