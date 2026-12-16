# Revision 5 · the views adopt Revision 4

[R4-CAPABILITIES.md](R4-CAPABILITIES.md) (with its Revision 4.1) gave the design system what the
views were missing. This file says how each view uses it. It adds no component and changes no
look at rest: it makes things that close leave with motion, gives search fields their clear
button, and wires the few behaviours Revision 4 decided.

One task handles the files of the sections of B it is given. It applies every rule below that
has a site in those files, plus the items B lists for them. A rule without a site in a file does
nothing there.
**Nothing else changes**: no id, text, handler, condition, colour, size or layout, and no entrance
motion. The product rule behind section A: every user action is answered by motion, including
closing.

## A. Rules

The API used (`corepilot_theme::ef`, and `CorePilotGlobal` in `corepilot-ui`'s `app_model.rs`;
all of it is built):
`motion::leaving(id, show, leave_ms, window, cx) -> Option<f32>` (R4-CAPABILITIES.md part J:
1 at once when it opens, falls to 0 when it closes; **not** `motion::presence`, which would add
a second entrance), `motion::Lingering<T>` (`new`, `set(Option<T>)`, `shown()`, `get()`, `clear()`),
`EfConfirmBar::presence(t)`, `EfDialog::presence(t)`, `EfScrim::presence(t)`,
`EfMenu::presence(t)` and `EfMenu::inert(bool)`, `EfHazardBanner::presence(t)` and
`.collapse(bool)`,
`EfInput::cleanable(bool)` and `.disabled(bool)`, `EfButton::selected(bool)`,
`EfSegmented::on_reselect(f)`, `EfDropdown::on_reselect(f)`,
`CorePilotGlobal::toast(cx, tone, text)`, `CorePilotGlobal::request_theme(cx, mode)`,
`CorePilotGlobal::set_update_installing(cx, bool)` / `update_installing(cx)`.

### A1. Something that closes leaves

Sites: every mount of `EfConfirmBar`, `EfDialog`, `EfMenu` (a menu the view mounts itself, not
the one inside `EfDropdown`) and every **conditional** mount of `EfHazardBanner` (one that is
there in some states of the view and absent in others). An `EfHazardBanner` that is always
mounted is not a site.

For each site:

1. **The amount.** `let t = motion::leaving(<presence id>, <shown>, <leave>, window, cx);`
   - `<presence id>`: a string id of its own: the component's id text with the suffix
     `-presence` (for an id with a sequence number, the text part only, so a new message does
     not restart the presence).
   - `<leave>`: `dur::BAND_OUT` for `EfConfirmBar`, `dur::LEAVE` for the other three.
   - `None`: mount nothing. `Some(t)`: mount the component with `.presence(t)`; an
     `EfHazardBanner` also gets `.collapse(true)`; the `EfScrim` a bar or a dialog sits in gets
     `.presence(t)` too (`EfDialog` passes its own amount to the scrim it builds itself).
2. **What it shows while it leaves.** When the condition turns false the data it drew from is
   often gone (the pending action, the message, the menu's target). The field that holds that
   data becomes a `motion::Lingering<T>`:
   - `field = Some(v)` becomes `field.set(Some(v))`; `field = None` becomes `field.set(None)`;
   - code that takes the value to act on it (`if let Some(v) = self.field.take()`) reads it
     with `get()` while `shown()` and then calls `set(None)`;
   - every question "is it open?" (`is_some()`, key handling, `Escape`, guards, what else the
     page draws) becomes `shown()`: a thing that is leaving counts as closed;
   - the render draws from `get()` and calls `clear()` when `leaving` returned `None` and the
     holder is not shown.
   A site whose condition is a plain `bool` and whose content does not depend on data that goes
   away keeps the `bool` and needs no `Lingering`.
3. **A closing thing does nothing.** Every handler stays attached, so no part of the component
   disappears while it leaves (`EfDialog` draws its close button only with `on_close`,
   `EfHazardBanner` its dismiss button only with `on_dismiss`). A handler that only closes the
   thing (`on_cancel`, `on_close`, `on_dismiss`, the scrim's `on_click`, a backdrop's
   `on_mouse_down`) may run again: closing twice changes nothing. A handler that does more
   (`on_confirm`, `on_pick`, the `on_click` of a button placed in a banner with `.action(..)`,
   of a dialog's footer or of a row inside a dialog) first checks that the site is still shown
   (`shown()` of its `Lingering`, or its `bool`) and returns otherwise. A menu that leaves also
   gets `.inert(true)` (`EfMenu::inert(!shown)`: no hover, no pick, no tab stop).
4. **Same frames as before at rest, same entrance as before.** `leaving` schedules frames only
   while it moves; nothing else may. Opening looks exactly as it does today.
5. **Where the amount is computed.** `leaving` needs `&mut Window` and `&mut App`. When the
   function that mounts the site has neither, the nearest caller that has them calls
   `leaving` and passes the result down as a parameter (`Option<f32>`, or `t: f32` plus
   `shown: bool` when the callee is only called while it is `Some`).

In section B "the presence" of a site means the result of this `leaving` call, and
"presence id" its `id`.

Several variants shown by one state (an enum of pending confirms) are one site with one
`Lingering` and one `leaving`.

### A2. Search fields clear themselves

Sites: an `EfInput` that filters or searches (listed per file in B). It gets `.cleanable(true)`.
A hand-made clear control beside it, if the view has one, is removed with its handler.

### A3. Re-picking the selected option

Sites listed per file in B: the control gets `.on_reselect(..)` calling what its `on_change` calls
for that option. Any workaround the view carries to make a same-value pick fire (keeping
`selected` out of range, for example) is removed only where B says so.

### A4. A background action that ends says so

A *background action* is work the view starts off the UI thread in answer to a click or a key,
and whose end it handles. When one ends:

- if the page already shows the result (the view sets a feedback message a banner or a line of
  the page displays, or the thing acted on visibly changes state), nothing is added;
- otherwise the view queues one toast: `CorePilotGlobal::toast(cx, tone, text)` with `text` = the
  label of the control that started the action, as that control shows it in the current language,
  followed by ` · 完成` / ` · DONE` (tone `EfTone::Ok`) on success or ` · 失败` / ` · FAILED`
  (tone `EfTone::Danger`) on failure.

B lists, per file, the actions that get a toast; an action not listed there is left as it is.

### A5. `Q` / `E`

Sites: the three views with `Q` / `E` section keys (B). `E` (next) always enters `Forward` and
`Q` (previous) always `Back`, also when the section wraps around. A direct pick (click, digit)
stays `Forward` when the index grows and `Back` otherwise.

### A6. A button that is on says so

Sites listed per file in B, of two kinds, both `ButtonKind::Secondary`:

- a button that opens a part of the page and stays on the page while that part is open (a
  toggle): `.selected(<open>)`;
- the button of a set whose choice is the current one: `.selected(<is current>)`.

This is the one rule that changes a look at rest: the look is the one R4 section 5 defines.
Nothing else about the button changes.

## B. Per file

The sites found in each file, by id, so a task's list is closed. A task reports any site of a
rule of A that its list misses as "blocked: unlisted site" and applies the rule to it. Where a
section says "not a site", the task leaves that thing alone.

### B1. `views/nexus_services.rs`

- **A1, the confirm bar** `services-confirm-bar` in the scrim `services-confirm-scrim`:
  `pending_confirm: Option<PendingServiceAction>` becomes
  `motion::Lingering<PendingServiceAction>`; presence id `"services-confirm-bar-presence"`,
  leave `dur::BAND_OUT`. `cancel_confirm` calls `set(None)`; the confirm handler reads the
  pending action with `get()` while `shown()`, calls `set(None)`, then acts as today; the two
  places that open it call `set(Some(..))`.
- **A1, the feedback banner** `svc-feedback`: `feedback: Option<(SharedString, bool)>` becomes
  `motion::Lingering<(SharedString, bool)>`; presence id `"svc-feedback-presence"`, leave
  `dur::LEAVE`, `.collapse(true)`. Every `feedback = Some(..)` becomes `set(Some(..))`; its
  `on_dismiss` calls `set(None)`.
- **A2**: `svc-search` gets `.cleanable(true)`.
- **A4, one toast**: a refresh started by the button `svc-refresh-btn` that has ended (both
  `loading_startup` and `loading_services` are false again) with neither load failing queues
  `tf(lang, "刷新 · 完成", "Refresh · DONE")`, tone `EfTone::Ok`. A load that fails already
  sets the feedback banner: no toast for that refresh. The first load (`ensure_loaded`) queues
  nothing. The start, stop, restart, startup-toggle and reveal actions already set the feedback
  banner: nothing is added to them.

### B2. `views/nexus_reports.rs`

- **A1, the confirm bar** `reports-confirm-bar` in the scrim `reports-confirm-scrim`:
  `confirm: Option<ReportConfirm>` becomes `motion::Lingering<ReportConfirm>`; presence id
  `"reports-confirm-bar-presence"`, leave `dur::BAND_OUT`. `dismiss_confirm` calls `set(None)`;
  `execute_confirm` reads the action with `get()` while `shown()`, calls `set(None)`, then acts
  as today; the four places that open it call `set(Some(..))`.
- Nothing else: this view starts no background action that ends without a visible result.

### B3. `views/hw_gpu.rs`

- **A1, the confirm bar** `gpu-confirm-reset` in the scrim `gpu-confirm-reset-scrim`: the
  condition `reset_confirm_open` stays a `bool` (its text does not depend on data); presence id
  `"gpu-confirm-reset-presence"`, leave `dur::BAND_OUT`.
- **A1, the confirm bar** `gpu-confirm-del-profile` in the scrim `gpu-confirm-del-scrim`:
  `delete_confirm_profile: Option<(String, String)>` becomes
  `motion::Lingering<(String, String)>`; presence id `"gpu-confirm-del-profile-presence"`,
  leave `dur::BAND_OUT`. The delete button calls `set(Some(..))`; the scrim, the cancel handler
  and `delete_profile` call `set(None)`.
- **A1, the banner** `gpu-guard`: new field `guard_block: motion::Lingering<GpuOcBlock>`.
  `render` starts with `self.guard_block.set(self.session.gpu_oc_block.clone());` and draws the
  banner from `guard_block.get()`; presence id `"gpu-guard-presence"`, leave `dur::LEAVE`,
  `.collapse(true)`. The three buttons in it follow A1.3.
- **A1, the banner** `gpu-start-err`: new field `start_err: motion::Lingering<String>`, set the
  same way from `self.session.gpu_startup_error.clone()` at the start of `render`; presence id
  `"gpu-start-err-presence"`, leave `dur::LEAVE`, `.collapse(true)`. `gpu-err-dismiss` follows
  A1.3.
- **A1, the banner** `gpu-no-nvml` (shown while `!self.gpu_info.available`, a plain `bool`):
  presence id `"gpu-no-nvml-presence"`, leave `dur::LEAVE`, `.collapse(true)`. `render` computes
  the amount (it has the window) and passes it to `render_oc_wing` as a new last parameter
  `no_nvml: Option<f32>`.
- **Not a site**: the feedback banner `gpu-feedback`. Nothing clears `feedback`, so it never
  closes; it stays as it is.
- **A6**: `gpu-prof-save-as` gets `.selected(self.save_as_open)`.
- A2, A3, A4, A5: no site (`gpu-prof-name` is a name field; every background action here ends
  in `set_feedback`).

### B4. `views/hw_smu.rs`

- **A1, the two confirm bars**, in place of the swap `"smu-confirm"`: `render` no longer calls
  `motion::swap("smu-confirm", ..)`. The holder `div().absolute().inset_0()` stays and gets the
  two bars as children, each mounted per A1 with a plain `bool`:
  - `smu-confirm-unlock` (scrim `smu-confirm-unlock-scrim`): shown = `self.confirm_unlock`;
    presence id `"smu-confirm-unlock-presence"`, leave `dur::BAND_OUT`;
  - `smu-confirm-stock` (scrim `smu-confirm-stock-scrim`): shown =
    `!self.confirm_unlock && self.confirm_force_stock` (unlock keeps its priority); presence id
    `"smu-confirm-stock-presence"`, leave `dur::BAND_OUT`.
  `unlock_confirm` and `force_stock_confirm` take one more parameter, the amount `t: f32`, and
  keep returning the scrim with its bar. `unlock_smu` already returns when `confirm_unlock` is
  false; `force_stock_confirmed` gets the same guard on `confirm_force_stock`.
- **A1, the banner** `smu-unsupported` (shown while `show_unsupported`, a plain `bool`; its
  text is always computable): presence id `"smu-unsupported-presence"`, leave `dur::LEAVE`,
  `.collapse(true)`.
- **Not sites**: `smu-override` and `smu-risk` are always mounted; nothing clears `feedback`,
  so the banner `smu-feedback-<n>` never closes.
- **`EfInput::disabled`**: in `pbo_cell` the field becomes
  `EfInput::new(id, state).placeholder(placeholder).disabled(disabled)` as the direct child of
  the cell's column; the wrapper `div().relative()`, its `.when(disabled, ..)` (opacity and
  cover) and the constant `DISABLED_OPACITY` are removed.
- A2, A3, A4, A5, A6: no site (every background action here ends in `set_feedback`).

### B5. `views/hw_fans.rs`

- **A1, the dialog** `fan-wizard`: shown = `self.wizard_open` (a plain `bool`: closing keeps
  `wizard_step` and its data); presence id `"fan-wizard-presence"`, leave `dur::LEAVE`.
  `render` mounts `render_wizard(..)` while the presence is `Some(t)` and gives it
  `.presence(t)`; the footer buttons' `on_click` follow A1.3.
- **A1, three confirm bars**, each with its scrim (here the scrim is the bar's sibling: both
  get `.presence(t)`), leave `dur::BAND_OUT`:
  - `fan-confirm-reset` / `fan-confirm-reset-scrim`: `bool` `confirm_reset`; presence id
    `"fan-confirm-reset-presence"`;
  - `fan-confirm-calib` / `fan-confirm-calib-scrim`: `bool` `confirm_calib`; presence id
    `"fan-confirm-calib-presence"`;
  - `fan-confirm-del-prof` / `fan-confirm-del-prof-scrim`:
    `confirm_delete_profile: Option<(String, String)>` becomes
    `motion::Lingering<(String, String)>`; presence id `"fan-confirm-del-prof-presence"`.
- **A1, the banner** `fan-last-error`: new field `last_error_shown: motion::Lingering<String>`;
  `render` starts with `self.last_error_shown.set(self.fan_last_error.clone());`; presence id
  `"fan-last-error-presence"`, leave `dur::LEAVE`, `.collapse(true)`.
- **A1, the banner** `fan-dirty-headers`: new field `dirty_shown: motion::Lingering<String>`
  holding the joined header list; `render` starts with
  `self.dirty_shown.set((!self.fan_state.dirty_headers.is_empty()).then(|| self.fan_state.dirty_headers.join(", ")));`;
  presence id `"fan-dirty-headers-presence"`, leave `dur::LEAVE`, `.collapse(true)`.
- **Not sites**: `fan-wiz-abort` and the `fan-wiz-warn-..` banners are content of a wizard step
  and move with the step swap; nothing clears `feedback`, so `fan-feedback-<n>` never closes.
- **A6**: `fan-prof-save-as` gets `.selected(self.save_as_open)`.
- A2, A3, A4, A5: no site (`fan-prof-name` and `fan-ch-rename-input` are name fields; every
  background action here ends in `set_feedback`).

### B6. `views/hw_cpu.rs`

- **A1, the banner** `cpu-ccd-notice`, in place of its hand-made fade: the
  `motion::toward("cpu-ccd-notice-vis", ..)` call and the wrapper
  `div().when(!self.ccd_notice_visible, |d| d.opacity(notice_t))` are removed. Shown =
  `self.ccd_notice_visible` (plain `bool`); presence id `"cpu-ccd-notice-presence"`, leave
  `dur::LEAVE`, `.collapse(true)`. `cpu-ccd-notice-ok` follows A1.3.
- **A1, the banner** `cpu-undo`, in place of its hand-made fade: the
  `motion::toward("cpu-undo-vis", ..)` call and the wrapper
  `div().when(!undo_shown, |d| d.opacity(undo_t))` are removed. Shown = `undo_shown` as
  computed today; `undo_text` stays the text it shows while it leaves (no `Lingering`);
  presence id `"cpu-undo-presence"`, leave `dur::LEAVE`, `.collapse(true)`. `cpu-rule-undo-btn`
  and `on_dismiss` follow A1.3.
- **A1, two confirm bars** (no scrim here), leave `dur::BAND_OUT`:
  - `cpu-confirm-del-group`: `confirm_delete_group: Option<(String, String)>` becomes
    `motion::Lingering<(String, String)>`; presence id `"cpu-confirm-del-group-presence"`;
  - `cpu-confirm-end-task`: `pending_kill: Option<(u32, String)>` becomes
    `motion::Lingering<(u32, String)>`; presence id `"cpu-confirm-end-task-presence"`.
- **A1, the menu** `cpu-proc-ctx`: `proc_ctx_menu: Option<ProcContextMenu>` becomes
  `motion::Lingering<ProcContextMenu>`; presence id `"cpu-proc-ctx-presence"`, leave
  `dur::LEAVE`. `render` computes the amount and mounts `render_proc_context_menu` while it is
  `Some(t)`; that function takes two more parameters `t: f32` and `shown: bool` (for
  `.inert(!shown)` and the guard of `on_pick`).
- **Not sites**: nothing clears `feedback`, so `cpu-feedback` and `cpu-proc-feedback` never
  close.
- **A2**: `cpu-rule-filter` and `cpu-proc-search` get `.cleanable(true)`. The empty-state button
  `cpu-rule-clear-filter` is not beside the field: it stays.
- **A6**, in `render_mask_picker` (kind 2, the current choice):
  `cpu-mask-cluster-<kind>-<id>` gets `.selected(selected_mask == mask)`, `cpu-mask-nosmt`
  `.selected(selected_mask == phys_only_mask)`, `cpu-mask-all`
  `.selected(selected_mask == full_mask)`. Two of them are on together when their masks are
  equal: that is correct. `cpu-mask-clear` is `ButtonKind::Text`: not a site.
- **A6**, toggles: `cpu-grp-import` gets `.selected(self.import_open)`; `cpu-batch-add-btn`
  gets `.selected(self.batch_picker_open)`; the row button `part("bind")` gets
  `.selected(row.in_selected)`.
- A3, A4, A5: no site (`cpu-batch-group` has no selection by design; every background action
  here ends in `set_feedback`).

### B7. `views/nexus_procs.rs`

- **A1, the menu** `("proc-ctx-menu", pid)`: `context_menu: Option<RowContextMenu>` becomes
  `motion::Lingering<RowContextMenu>`; presence id `"proc-ctx-menu-presence"`, leave
  `dur::LEAVE`. `render` computes the amount and mounts `render_menu` while it is `Some(t)`;
  `render_menu` takes two more parameters `t: f32` and `shown: bool` (for `.inert(!shown)` and
  the guard of `on_pick`).
- **A1, the confirm bar** `proc-confirm-bar` in the scrim `proc-confirm-scrim`:
  `pending_confirm: Option<PendingConfirm>` becomes `motion::Lingering<PendingConfirm>`;
  presence id `"proc-confirm-bar-presence"`, leave `dur::BAND_OUT`.
  `execute_confirmed_action` reads the value with `get()` while `shown()`, calls `set(None)`,
  then acts as today.
- **Not a site**: the feedback chip `procs-feedback-chip` is an `EfChip`, and nothing clears
  `action_feedback`.
- **A2**: `procs-search` gets `.cleanable(true)`.
- **A6**: `procs-cols` gets `.selected(self.col_chooser_open)`; `proc-insp-osd` gets
  `.selected(in_osd_white)`; `proc-aff-all` gets `.selected(draft_mask == all_mask)`; each
  `("proc-aff-ccd", id)` gets `.selected(draft_mask == ccd_mask)`.
- A3, A4, A5: no site (every background action here ends in `set_feedback`).

### B8. `views/nexus_perf.rs`

- **A1, the menu** `perf-card-menu`, in place of its hand-made fade: the
  `motion::toward("perf-card-menu-fade", ..)` call and the wrapper `div().opacity(menu_t)` are
  removed. Shown = `self.cards_picker_open` (plain `bool`); presence id
  `"perf-card-menu-presence"`, leave `dur::LEAVE`. While shown the column `cards` is built as
  today (`track_focus`, the `CloseOrBack` action, `on_mouse_down_out`, `on_pick`) with the menu
  given `.presence(t)`; while it leaves the column gets only
  `menu().presence(t).inert(true)`.
- **A6**: `perf-cards` gets `.selected(self.cards_picker_open)`.
- A2, A3, A4, A5: no site.

### B9. `views/proto_optimize.rs`

- **A1, the confirm bar** (one site, three variants: `tweak-danger-confirm`,
  `leak-restart-confirm`, `leak-end-confirm`) in the scrim `opt-confirm-scrim`:
  `pending_confirm: Option<PendingConfirm>` becomes `motion::Lingering<PendingConfirm>`;
  presence id `"opt-confirm-presence"`, leave `dur::BAND_OUT`. `render_confirm` takes two more
  parameters `t: f32` and `shown: bool` (the guard of its three `on_confirm`).
- **A1, the banner** `opt-hero-outcome`: `hero_outcome: Option<OneClickOutcome>` becomes
  `motion::Lingering<OneClickOutcome>` (`hero_outcome.is_some()` becomes `shown()`); presence
  id `"opt-hero-outcome-presence"`, leave `dur::LEAVE`, `.collapse(true)`.
- **A1, the banner** `("tweak-banner", n)`: `deep_banner_msg: Option<(bool, SharedString)>`
  becomes `motion::Lingering<(bool, SharedString)>`; presence id `"tweak-banner-presence"`,
  leave `dur::LEAVE`, `.collapse(true)`.
- **A1, the banner** `leak-kernel-warn`: shown = `k.leak` (plain `bool`); presence id
  `"leak-kernel-warn-presence"`, leave `dur::LEAVE`, `.collapse(true)`.
- **Not sites**: `cron-info` and `tweak-danger-zone` are always mounted; `leak_action_msg` is
  only assigned when an action ends, so `("leak-action-msg", n)` never closes.
- **A3**: `opt-pwr-seg` gets `.on_reselect(..)` with the body of its `on_change` (index to plan
  name, then `set_power_plan`). The rule that an unknown or custom plan selects no cell stays.
- A2, A4, A5, A6: no site (every background action here ends in a banner, a card result or
  the hero outcome).

### B10. `views/proto_settings.rs`

- **A1, two confirm bars** (no `EfScrim`; the transparent backdrop `settings-confirm-backdrop`
  keeps its condition and is therefore gone as soon as a bar starts to leave), plain `bool`s,
  leave `dur::BAND_OUT`:
  - `settings-net-repair-confirm`: `confirm_net_repair`; presence id
    `"settings-net-repair-confirm-presence"`;
  - `settings-amd-unlock-confirm`: `confirm_amd_unlock`; presence id
    `"settings-amd-unlock-confirm-presence"`.
- **A1, the banner** `("set-dbg-msg", n)`: `debug_msg: Option<(bool, SharedString)>` becomes
  `motion::Lingering<(bool, SharedString)>`; presence id `"set-dbg-msg-presence"`, leave
  `dur::LEAVE`, `.collapse(true)`.
- **Not a site**: nothing clears `update_msg`, so `("set-upd-msg", n)` never closes.
- **Theme through the shell**: the `on_change` of `set-theme-seg` calls
  `CorePilotGlobal::request_theme(cx, if ix == 1 { EndfieldMode::Obsidian } else { EndfieldMode::Alabaster })`
  and nothing else (the shell dips, swaps and persists). It gets no `on_reselect`.
- **A3**: `set-fx-seg`, `set-gpumode-seg`, `set-lang-seg`, `set-poll-seg` and the dropdown
  `set-tstyle` each get `.on_reselect(..)` with the body of their `on_change`.
  `keyed("rec-tgt-sw")` is not a site.
- **A6**: `set-rec-tgt-toggle` gets `.selected(self.rec_targets_open)`.
- A2, A4, A5: no site (`set-rec-input` is a name field; diagnose, repair, the update check and
  the export all end in a result the page shows).

### B11. `views/proto_osd.rs`

- **A1, the dialog** `osd-proc-modal`: shown = `self.show_proc_modal` (plain `bool`; its list
  and filter outlive the close); presence id `"osd-proc-modal-presence"`, leave `dur::LEAVE`.
  `render` mounts `render_proc_modal` while the presence is `Some(t)`; that function takes one
  more parameter `t: f32`. A1.3: the `on_click` of the two buttons of every row (`osd-pm-w`,
  `osd-pm-b`) returns unless `show_proc_modal` is true.
- **A2**: `osd-proc-filter` gets `.cleanable(true)`.
- **Not sites**: `osd-status` and `osd-anticheat` are always mounted; nothing clears
  `overlay_msg`, so `osd-ov-result` never closes.
- **A4, two toasts** (40-protocols.md, P1 Revision A item 4):
  - RESCAN: `load_game_library` gets a first parameter `by_user: bool` (`false` from `new`,
    `true` from the button `osd-refresh-games`). When a load with `by_user` ends, it queues
    `tf(lang, "重新扫描 · 完成", "RESCAN · DONE")`, tone `EfTone::Ok`, when the list came back
    `Ok`, else `tf(lang, "重新扫描 · 失败", "RESCAN · FAILED")`, tone `EfTone::Danger`.
  - DIR, the row button `("osd-game-dir", ix)`: its handler awaits the reveal instead of
    dropping it (`cx.spawn`, detached; the background call stays `rt.spawn_bg(..)`), then
    queues `tf(lang, "目录 · 完成", "DIR · DONE")`, tone `EfTone::Ok`, when both layers of the
    result are `Ok`, else `tf(lang, "目录 · 失败", "DIR · FAILED")`, tone `EfTone::Danger`.
  PICK .EXE, the two overlay probes and every other action stay as they are.
- A3, A5, A6: no site (`osd-pick-proc` opens a dialog that covers it).

### B12. `views/storage_topo.rs`

- **A1, the menu** `stor-ctx`: `context_menu: Option<StorageContextMenu>` becomes
  `motion::Lingering<StorageContextMenu>` (`is_some()` / `is_none()` become `shown()` /
  `!shown()`); presence id `"stor-ctx-presence"`, leave `dur::LEAVE`. `render` mounts
  `render_context_menu` while the presence is `Some(t)`; that function takes two more
  parameters `t: f32` and `shown: bool` (for `.inert(!shown)` and the guard of `on_pick`). The
  wrapper keyed `("stor-ctx-at", menu_seq)` stays.
- **A1, the dialog** `stor-add-modal`: shown =
  `self.show_add_modal && self.active_scan_id.is_some()` (plain `bool`); presence id
  `"stor-add-modal-presence"`, leave `dur::LEAVE`. `render_add_modal` takes one more parameter
  `t: f32`. The landing composition inside it keeps its handlers as they are: it is the page's
  own landing, and a click on it during the leave acts as it would have a moment earlier.
- **A1, the banner** `stor-vol-err`: `volumes_error: Option<SharedString>` becomes
  `motion::Lingering<SharedString>`; presence id `"stor-vol-err-presence"`, leave `dur::LEAVE`,
  `.collapse(true)`.
- **A1, the banner** `stor-toast`: `status_toast: Option<SharedString>` becomes
  `motion::Lingering<SharedString>`; presence id `"stor-toast-presence"`, leave `dur::LEAVE`,
  `.collapse(true)`; `on_dismiss` follows A1.3. The wrapper keyed `("stor-toast-at", toast_seq)`
  stays.
- **A1, three banners of the active tab**, in `render_banners` (A1.5 applies: it has no
  `Window` today):
  - `stor-disconnected`: plain `bool` `disconnected`; presence id
    `"stor-disconnected-presence"`;
  - `stor-truncated`: plain `bool` `truncated && !disconnected`; presence id
    `"stor-truncated-presence"`;
  - `stor-scan-error`: new field `scan_err_shown: motion::Lingering<SharedString>`, set at the
    start of `render` from the active tab's `progress.error` (`set(None)` when there is no
    active tab or no error); presence id `"stor-scan-error-presence"`;
  all three leave over `dur::LEAVE` with `.collapse(true)`.
- A2, A3, A4, A5, A6: no site (a scan that ends shows its map; a copy ends in `stor-toast`; a
  reveal that fails ends in `stor-toast` and one that succeeds opens Explorer; the rail toggle
  is an `EfIconButton`).

### B13. `views/updater_modal.rs` with `shell/root_shell.rs` (one task, both files)

The shell owns the modal's entity; the modal draws the dialog. Both call
`motion::leaving("updater-modal-presence", CorePilotGlobal::is_update_modal_open(cx), dur::LEAVE, window, cx)`
in their own render (two keyed states, driven by the same flag on the same frames).

`shell/root_shell.rs`:

- **The modal stays mounted while it leaves.** Where the shell creates and drops
  `self.updater_modal` in `render`: it creates the entity when the flag is true and there is
  none (as today) and drops it when its `leaving` call returned `None` and there is one
  (instead of "flag false"). The `Escape` handler no longer sets `self.updater_modal = None`;
  it only clears the flag (still only while `!CorePilotGlobal::update_installing(cx)`).
- The command palette is **not** part of this task: it was rebuilt by 00-global-shell.md
  "S4 Revision B" (which also gave `cmd-input` its `.cleanable(true)`, dropped the doubled
  `// CMD` crumb and the two `EfKeycap::dark` calls). Leave the palette as that revision built it.

`crates/corepilot-theme/src/ef/button.rs` (R4-CAPABILITIES.md part L, done by the same task):
`EfIconButton` passes `FocusMark::Inside` where it passes `FocusMark::Outside` (or calls
`focus::focusable`) today; its doc comment says so. Nothing else in that file changes.

`views/updater_modal.rs`:

- **A1, the dialog** `updater-modal`: shown = `CorePilotGlobal::is_update_modal_open(cx)`; it
  gets `.presence(t.unwrap_or(0.0))`. A1.3: `trigger_install`, `trigger_check`, the skip
  button's handler and the releases button's handler (`upd-releases`: it opens a page, so it
  does more than close) return when `!CorePilotGlobal::is_update_modal_open(cx)`.
- **A1, the banner** `upd-failed`: `failure_shown: motion::Lingering<SharedString>`, set at the
  start of `render` from the `Failed` phase; presence id `"upd-failed-presence"`, `dur::LEAVE`,
  `.presence(t).collapse(true)`.
- **A1, the banners** `("upd-blocker", i)`: one site for the whole list.
  `blockers_shown: motion::Lingering<Vec<(Severity, SharedString)>>`, set at the start of
  `render` from `release.blockers` (`None` when empty); presence id `"upd-blocker-presence"`,
  `dur::LEAVE`, every banner `.presence(t).collapse(true)`. The list leaves together; a list
  that changes but stays non-empty switches without motion. `has_hard_blocker` reads the live
  release.
- **An install cannot be orphaned** (R4-CAPABILITIES.md section 8):
  1. `trigger_install`, after its busy guard, calls
     `CorePilotGlobal::set_update_installing(cx, true)`.
  2. The task that waits for the install's result is detached (not kept in `_op_task`), so it
     outlives the modal. When the result arrives:
     - `Ok(Ok(()))`: nothing. The flag stays set; the app is about to restart.
     - `Ok(Err(err))`: the view, if it still lives, goes to `Failed(err)` as today; **then**
       `CorePilotGlobal::set_update_installing(cx, false)` and `cx.refresh_windows()`.
     - `Err(_)` (the sender dropped): the view, if it still lives, `abandon`s as today; then the
       same two calls.
  3. `new`: when `CorePilotGlobal::update_installing(cx)` is true the first `phase` and
     `progress_phase` are `UpdatePhase::Downloading` (the next `UpdateState` event corrects it)
     and no check is started; otherwise as today.
  4. `render` starts with: a view whose `phase.is_installing()` while the flag is false has
     lost its install, so it sets `Failed(FAILED_FALLBACK)` through `set_phase` (no `notify`:
     it is rendering).
- A2 to A6: no site (the phases and the result line are the page's answer).

### B14. `views/control_nexus.rs`, `views/hardware_bay.rs`, `views/protocols_overlay.rs` (A5)

Each file gets
`fn cycle_dir(delta: isize) -> SwapDir { if delta < 0 { SwapDir::Back } else { SwapDir::Forward } }`
and its cycling function assigns the direction field with it right after its own call of the
setter, so the swap of that change is drawn with it:

| File | Cycling function | Setter | Direction field |
|---|---|---|---|
| `control_nexus.rs` | `cycle_section` | `set_section` | `section_dir` |
| `hardware_bay.rs` | `cycle_unit` | `set_unit` | `unit_dir` |
| `protocols_overlay.rs` | `cycle_section` | `set_section` | `swap_dir` |

A direct pick (click, digit, rail, tab) keeps the index rule each file has. One test per file:
`cycle_dir(1) == SwapDir::Forward` and `cycle_dir(-1) == SwapDir::Back`.

### B15. `shell/hub_lens.rs` (the hub's modules from the keyboard)

One tab stop per prism: its **callout** target. `prism_target` gets three more parameters
`tab_stop: bool, window: &mut Window, cx: &mut App`; with `tab_stop` it returns
`focus::focusable_with(<the element it builds today>, id, true, FocusMark::Inside, <the same navigation as its on_click>, window, cx)`.
The callout targets pass `true`, the module targets `false` (same destination, pointer only).
This replaces the words "and modules" of R4-CAPABILITIES.md part C.
