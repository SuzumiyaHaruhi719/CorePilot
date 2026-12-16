//! Control Nexus, section 05: startup entries and Windows SCM services.
//!
//! - Both tables stay virtualized (`v_virtual_list`, uniform 44 px rows), so a frame costs only the
//!   visible rows; each row reads display strings and element ids built once per loaded list.
//! - Registry, SCM and Explorer work runs on `CoreRuntime::spawn_bg`, one task per row operation;
//!   buttons show `.busy(true)` while their action runs.
//! - A completed row operation plays one 3-blink flicker on the row's status chip (services) or
//!   toggle (startup); a sort slides the visible rows to their new slots; everything settles to
//!   0 frames.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use corepilot_core::win_util;
use corepilot_core::winsvc::{ServiceItem, StartupItem};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChip, EfColumn, EfConfirmBar, EfEmpty,
    EfHazardBanner, EfInput, EfScrim, EfTab, EfTableHead, EfTableRow, EfTabs, EfText, EfToggle,
    EfTone, TabsKind, ef_text,
};
use corepilot_theme::{CubicBezier, Lang, tf};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, ElementId, Entity, IntoElement,
    ParentElement, Pixels, Render, SharedString, Size, Styled, Subscription, Task, Window, div,
    px, size,
};

use crate::app_model::CorePilotGlobal;

/// Uniform row pitch of both virtual lists.
const ROW_HEIGHT_PX: f32 = 44.0;
/// Right gutter on the header and every row slot, kept clear for the overlay scrollbar.
const SCROLLBAR_GUTTER_PX: f32 = 12.0;

/// Gap between startup cells (header spacer columns use the same width).
const ST_GAP: f32 = 10.0;
const COL_ST_LOC: f32 = 104.0;
const COL_ST_REVEAL: f32 = 96.0;
const COL_ST_TOG: f32 = 114.0;

/// Gap between service cells (header spacer columns use the same width).
const SVC_GAP: f32 = 8.0;
const COL_SVC_NAME: f32 = 208.0;
const COL_SVC_PID: f32 = 56.0;
const COL_SVC_STATUS: f32 = 82.0;
const COL_SVC_GROUP: f32 = 90.0;
const COL_SVC_CTRL: f32 = 180.0;
/// Gap between the control buttons of a service row.
const SVC_CTRL_GAP: f32 = 8.0;

/// Blinks of the completion flicker and its length (`2 * blinks` frames of `dur::BLINK`).
const FLICKER_BLINKS: u8 = 3;
const FLICKER: Duration = Duration::from_millis(2 * FLICKER_BLINKS as u64 * dur::BLINK);
/// Sort reflow: visible rows slide to their new slots over `dur::LIST_SLIDE` on the LIST curve.
const SLIDE: Duration = Duration::from_millis(dur::LIST_SLIDE);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SubTab {
    Startup,
    Services,
}

impl SubTab {
    const fn index(self) -> usize {
        match self {
            Self::Startup => 0,
            Self::Services => 1,
        }
    }

    /// Sub-tab of a table `motion::swap` key (the inverse of [`SubTab::index`]).
    const fn from_key(key: u64) -> Option<Self> {
        match key {
            0 => Some(Self::Startup),
            1 => Some(Self::Services),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ServiceFilter {
    All,
    Running,
    Stopped,
}

impl ServiceFilter {
    /// Capsule index (and filter-body swap key) of the filter.
    const fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Running => 1,
            Self::Stopped => 2,
        }
    }

    const fn from_index(ix: usize) -> Self {
        match ix {
            1 => Self::Running,
            2 => Self::Stopped,
            _ => Self::All,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StartupSort {
    Name,
    Location,
    Enabled,
}

impl StartupSort {
    /// Data column (without header spacers) this sort key belongs to.
    const fn column(self) -> usize {
        match self {
            Self::Name => 0,
            Self::Location => 1,
            Self::Enabled => 3,
        }
    }

    fn from_column(column: usize) -> Option<Self> {
        match column {
            0 => Some(Self::Name),
            1 => Some(Self::Location),
            3 => Some(Self::Enabled),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ServiceSort {
    Display,
    Pid,
    Status,
    Group,
}

impl ServiceSort {
    /// Data column (without header spacers) this sort key belongs to.
    const fn column(self) -> usize {
        match self {
            Self::Display => 0,
            Self::Pid => 1,
            Self::Status => 3,
            Self::Group => 4,
        }
    }

    fn from_column(column: usize) -> Option<Self> {
        match column {
            0 => Some(Self::Display),
            1 => Some(Self::Pid),
            3 => Some(Self::Status),
            4 => Some(Self::Group),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct PendingServiceAction {
    name: SharedString,
    display: SharedString,
    action: &'static str, // "stop" | "restart"
}

/// A startup entry plus the strings and element ids its row reads every frame.
struct StartupRow {
    item: StartupItem,
    /// Unique row key `"{location}:{name}:{command}"` (folder entries can share a file stem).
    key: SharedString,
    name: SharedString,
    /// Command line, `"—"` when empty.
    command: SharedString,
    name_lc: String,
    command_lc: String,
    reveal_path: Option<SharedString>,
    row_id: ElementId,
    rev_id: ElementId,
    tog_id: ElementId,
}

impl StartupRow {
    fn new(item: StartupItem) -> Self {
        let key = startup_row_key(&item.location, &item.name, &item.command);
        Self {
            name: item.name.clone().into(),
            command: dash(&item.command),
            name_lc: item.name.to_lowercase(),
            command_lc: item.command.to_lowercase(),
            reveal_path: extract_command_path(&item.command).map(SharedString::from),
            row_id: row_id("startup-row", &key),
            rev_id: row_id("startup-rev", &key),
            tog_id: row_id("startup-tog", &key),
            key: key.into(),
            item,
        }
    }
}

/// A service plus the strings and element ids its row reads every frame.
struct ServiceRow {
    item: ServiceItem,
    name: SharedString,
    display: SharedString,
    /// PID text, `"—"` when the service is not running.
    pid: SharedString,
    description: SharedString,
    group: SharedString,
    name_lc: String,
    display_lc: String,
    description_lc: String,
    group_lc: String,
    row_id: ElementId,
    start_id: ElementId,
    stop_id: ElementId,
    rst_id: ElementId,
}

impl ServiceRow {
    fn new(item: ServiceItem) -> Self {
        Self {
            name: item.name.clone().into(),
            display: item.display.clone().into(),
            pid: if item.pid > 0 {
                item.pid.to_string().into()
            } else {
                dash("")
            },
            description: dash(&item.description),
            group: dash(&item.group),
            name_lc: item.name.to_lowercase(),
            display_lc: item.display.to_lowercase(),
            description_lc: item.description.to_lowercase(),
            group_lc: item.group.to_lowercase(),
            row_id: row_id("svc-row", &item.name),
            start_id: row_id("svc-start", &item.name),
            stop_id: row_id("svc-stop", &item.name),
            rst_id: row_id("svc-rst", &item.name),
            item,
        }
    }
}

/// A sort reflow in flight: every visible slot slides in from where its row sat before the sort.
struct Reflow {
    /// Per new display position, `old position - new position` in rows.
    shift: Vec<i32>,
    at: Instant,
}

impl Reflow {
    /// Reflow from display order `before` to `after`; `None` with motion off or when nothing moved.
    fn between(before: &[usize], after: &[usize], cx: &App) -> Option<Self> {
        if !motion::motion_on(cx) {
            return None;
        }
        let shift = reflow_shift(before, after);
        shift.iter().any(|&s| s != 0).then(|| Self {
            shift,
            at: cx.background_executor().now(),
        })
    }

    /// Share (1 → 0) of the slide still ahead at `now`.
    fn remain(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.at).as_secs_f32() / SLIDE.as_secs_f32();
        1.0 - CubicBezier::LIST_SLIDE.sample(t)
    }

    /// Vertical offset in px of display slot `pos` at `now`.
    fn offset(&self, pos: usize, now: Instant) -> f32 {
        self.shift
            .get(pos)
            .map_or(0.0, |&s| s as f32 * ROW_HEIGHT_PX * self.remain(now))
    }
}

pub struct NexusServicesView {
    tab: SubTab,
    /// Direction of the last sub-tab switch, used by the table swap.
    tab_dir: SwapDir,
    loaded: bool,
    loading_startup: bool,
    loading_services: bool,
    /// The running refresh was started by `svc-refresh-btn`: once both lists have loaded with no
    /// failed load it queues its toast (A4).
    user_refresh: bool,
    /// A list load failed since the running refresh started (its error is on the feedback banner).
    refresh_failed: bool,
    svc_filter: ServiceFilter,
    /// Direction of the last filter switch, used by the services body swap.
    filter_dir: SwapDir,

    startup_sort: StartupSort,
    startup_sort_asc: bool,
    service_sort: ServiceSort,
    service_sort_asc: bool,

    search_input: Entity<InputState>,
    search_query: String,

    startup: Vec<StartupRow>,
    filtered_startup: Vec<usize>,
    startup_sizes: Rc<Vec<Size<Pixels>>>,
    startup_scroll: VirtualListScrollHandle,
    startup_reflow: Option<Reflow>,

    services: Vec<ServiceRow>,
    filtered_services: Vec<usize>,
    service_sizes: Rc<Vec<Size<Pixels>>>,
    service_scroll: VirtualListScrollHandle,
    service_reflow: Option<Reflow>,

    /// Running SCM mutations: service name → `"start"|"stop"|"restart"`.
    busy_service: HashMap<SharedString, &'static str>,
    /// Startup rows whose toggle is being written.
    busy_startup: HashSet<SharedString>,
    /// Startup row whose Explorer reveal is running.
    busy_reveal: Option<SharedString>,
    /// Completion time per row key; drives the row flicker until `FLICKER` has elapsed.
    recently_changed: HashMap<SharedString, Instant>,

    pending_confirm: motion::Lingering<PendingServiceAction>,
    feedback: motion::Lingering<(SharedString, bool)>,

    startup_task: Option<Task<()>>,
    services_task: Option<Task<()>>,
    reveal_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl NexusServicesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx));

        let sub = cx.subscribe_in(&search_input, window, |this, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let next = state.read(cx).value().to_string();
                if this.search_query != next {
                    this.search_query = next;
                    this.rebuild_filters();
                    cx.notify();
                }
            }
        });

        Self {
            tab: SubTab::Startup,
            tab_dir: SwapDir::Forward,
            loaded: false,
            loading_startup: false,
            loading_services: false,
            user_refresh: false,
            refresh_failed: false,
            svc_filter: ServiceFilter::All,
            filter_dir: SwapDir::Forward,
            startup_sort: StartupSort::Enabled,
            startup_sort_asc: false,
            service_sort: ServiceSort::Display,
            service_sort_asc: true,
            search_input,
            search_query: String::new(),
            startup: Vec::new(),
            filtered_startup: Vec::new(),
            startup_sizes: Rc::new(Vec::new()),
            startup_scroll: VirtualListScrollHandle::new(),
            startup_reflow: None,
            services: Vec::new(),
            filtered_services: Vec::new(),
            service_sizes: Rc::new(Vec::new()),
            service_scroll: VirtualListScrollHandle::new(),
            service_reflow: None,
            busy_service: HashMap::new(),
            busy_startup: HashSet::new(),
            busy_reveal: None,
            recently_changed: HashMap::new(),
            pending_confirm: motion::Lingering::new(),
            feedback: motion::Lingering::new(),
            startup_task: None,
            services_task: None,
            reveal_task: None,
            _subscriptions: vec![sub],
        }
    }

    /// Trigger lazy off-UI-thread load on first visit to Section 05.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            self.loaded = true;
            self.refresh_all(false, cx);
        }
    }

    /// Reloads both lists; `by_user` when `svc-refresh-btn` started it (its end queues a toast).
    fn refresh_all(&mut self, by_user: bool, cx: &mut Context<Self>) {
        self.user_refresh = by_user;
        self.refresh_failed = false;
        self.load_startup(cx);
        self.load_services(cx);
    }

    /// Ends one list load (`failed` when it set the feedback banner): once neither list is
    /// loading, a refresh started by `svc-refresh-btn` with no failed load queues its toast, and
    /// the refresh is over.
    fn load_ended(&mut self, failed: bool, cx: &mut App) {
        self.refresh_failed |= failed;
        if refresh_toast_due(
            self.user_refresh,
            self.loading_startup,
            self.loading_services,
            self.refresh_failed,
        ) {
            let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
            CorePilotGlobal::toast(cx, EfTone::Ok, tf(lang, "刷新 · 完成", "Refresh · DONE"));
        }
        if !self.loading_startup && !self.loading_services {
            self.user_refresh = false;
            self.refresh_failed = false;
        }
    }

    fn load_startup(&mut self, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        self.loading_startup = true;
        self.startup_task = Some(cx.spawn(async move |this, cx| {
            let handle = rt.spawn_bg(async move { win_util::list_startup().await });
            let res = match handle.await {
                Ok(r) => r,
                Err(e) => Err(corepilot_core::CoreError::Msg(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                this.loading_startup = false;
                let failed = res.is_err();
                match res {
                    Ok(items) => {
                        this.startup = items.into_iter().map(StartupRow::new).collect();
                        this.rebuild_startup_filter();
                    }
                    Err(e) => {
                        this.feedback.set(Some((SharedString::from(e.to_string()), false)));
                    }
                }
                this.load_ended(failed, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_services(&mut self, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        self.loading_services = true;
        self.services_task = Some(cx.spawn(async move |this, cx| {
            let handle = rt.spawn_bg(async move { win_util::list_services().await });
            let res = match handle.await {
                Ok(r) => r,
                Err(e) => Err(corepilot_core::CoreError::Msg(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                this.loading_services = false;
                let failed = res.is_err();
                match res {
                    Ok(items) => this.set_services(items, cx),
                    Err(e) => {
                        this.feedback.set(Some((SharedString::from(e.to_string()), false)));
                    }
                }
                this.load_ended(failed, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Replaces the service list; rows whose status chip crossed from Ok into an alert tone flicker.
    fn set_services(&mut self, items: Vec<ServiceItem>, cx: &App) {
        let rows: Vec<ServiceRow> = items.into_iter().map(ServiceRow::new).collect();
        let before: HashMap<&str, &str> = self
            .services
            .iter()
            .map(|row| (row.item.name.as_str(), row.item.status.as_str()))
            .collect();
        let crossed: Vec<SharedString> = rows
            .iter()
            .filter(|row| {
                before
                    .get(row.item.name.as_str())
                    .is_some_and(|old| tone_crossed(old, &row.item.status))
            })
            .map(|row| row.name.clone())
            .collect();
        self.services = rows;
        self.rebuild_service_filter();
        for name in crossed {
            self.mark_row_changed(name, cx);
        }
    }

    fn toggle_startup_sort(&mut self, col: StartupSort, cx: &mut Context<Self>) {
        if self.startup_sort == col {
            self.startup_sort_asc = !self.startup_sort_asc;
        } else {
            self.startup_sort = col;
            self.startup_sort_asc = !matches!(col, StartupSort::Enabled);
        }
        let before = std::mem::take(&mut self.filtered_startup);
        self.rebuild_startup_filter();
        self.startup_reflow = Reflow::between(&before, &self.filtered_startup, cx);
        cx.notify();
    }

    fn toggle_service_sort(&mut self, col: ServiceSort, cx: &mut Context<Self>) {
        if self.service_sort == col {
            self.service_sort_asc = !self.service_sort_asc;
        } else {
            self.service_sort = col;
            self.service_sort_asc = !matches!(col, ServiceSort::Pid);
        }
        let before = std::mem::take(&mut self.filtered_services);
        self.rebuild_service_filter();
        self.service_reflow = Reflow::between(&before, &self.filtered_services, cx);
        cx.notify();
    }

    fn rebuild_filters(&mut self) {
        self.rebuild_startup_filter();
        self.rebuild_service_filter();
    }

    fn rebuild_startup_filter(&mut self) {
        self.startup_reflow = None;
        let q = self.search_query.trim().to_lowercase();
        self.filtered_startup.clear();
        self.filtered_startup.extend(
            self.startup
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    q.is_empty()
                        || row.name_lc.contains(&q)
                        || row.command_lc.contains(&q)
                        || row.item.location.contains(&q)
                })
                .map(|(ix, _)| ix),
        );
        let sort = self.startup_sort;
        let asc = self.startup_sort_asc;
        let rows = &self.startup;
        self.filtered_startup.sort_by(|&a_ix, &b_ix| {
            let a = &rows[a_ix];
            let b = &rows[b_ix];
            let ord = match sort {
                StartupSort::Name => a.name_lc.cmp(&b.name_lc),
                StartupSort::Location => a
                    .item
                    .location
                    .cmp(&b.item.location)
                    .then_with(|| a.name_lc.cmp(&b.name_lc)),
                StartupSort::Enabled => a
                    .item
                    .enabled
                    .cmp(&b.item.enabled)
                    .then_with(|| b.name_lc.cmp(&a.name_lc)),
            };
            if asc { ord } else { ord.reverse() }
        });
        self.startup_sizes = Rc::new(vec![
            size(px(0.), px(ROW_HEIGHT_PX));
            self.filtered_startup.len()
        ]);
    }

    fn rebuild_service_filter(&mut self) {
        self.service_reflow = None;
        let q = self.search_query.trim().to_lowercase();
        let filter = self.svc_filter;
        self.filtered_services.clear();
        self.filtered_services.extend(
            self.services
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    let status_ok = match filter {
                        ServiceFilter::All => true,
                        ServiceFilter::Running => row.item.status == "running",
                        ServiceFilter::Stopped => row.item.status == "stopped",
                    };
                    status_ok
                        && (q.is_empty()
                            || row.name_lc.contains(&q)
                            || row.display_lc.contains(&q)
                            || row.description_lc.contains(&q)
                            || row.group_lc.contains(&q)
                            || (row.item.pid > 0 && row.pid.as_str().contains(q.as_str())))
                })
                .map(|(ix, _)| ix),
        );
        let sort = self.service_sort;
        let asc = self.service_sort_asc;
        let rows = &self.services;
        self.filtered_services.sort_by(|&a_ix, &b_ix| {
            let a = &rows[a_ix];
            let b = &rows[b_ix];
            let by_name = || a.display_lc.cmp(&b.display_lc);
            let ord = match sort {
                ServiceSort::Display => by_name(),
                ServiceSort::Pid => a.item.pid.cmp(&b.item.pid).then_with(by_name),
                ServiceSort::Status => status_rank(&a.item.status)
                    .cmp(&status_rank(&b.item.status))
                    .then_with(by_name),
                ServiceSort::Group => a.group_lc.cmp(&b.group_lc).then_with(by_name),
            };
            if asc { ord } else { ord.reverse() }
        });
        self.service_sizes = Rc::new(vec![
            size(px(0.), px(ROW_HEIGHT_PX));
            self.filtered_services.len()
        ]);
    }

    /// Starts the completion flicker of row `key`; expired entries are pruned on the way.
    fn mark_row_changed(&mut self, key: SharedString, cx: &App) {
        let now = cx.background_executor().now();
        self.recently_changed
            .retain(|_, at| now.saturating_duration_since(*at) < FLICKER);
        self.recently_changed.insert(key, now);
    }

    /// Opacity of row `key`'s completion flicker at `now` (1 when none runs); requests the next
    /// frame only while the flicker is in flight.
    fn flicker_alpha(&self, key: &SharedString, now: Instant, window: &mut Window, cx: &App) -> f32 {
        let Some(&at) = self.recently_changed.get(key) else {
            return 1.0;
        };
        let elapsed = now.saturating_duration_since(at);
        if elapsed >= FLICKER || !motion::motion_on(cx) {
            return 1.0;
        }
        window.request_animation_frame();
        motion::flick(elapsed.as_secs_f32(), 0.0, FLICKER_BLINKS)
    }

    fn toggle_startup_item(&mut self, key: &SharedString, next_enabled: bool, cx: &mut Context<Self>) {
        if self.busy_startup.contains(key) {
            return;
        }
        let Some(row) = self.startup.iter().find(|row| &row.key == key) else {
            return;
        };
        let location = row.item.location.clone();
        // StartupApproved\StartupFolder keys entries by filename (with extension).
        let reg_name = if location == "startup_folder" {
            Path::new(&row.item.command)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| row.item.name.clone())
        } else {
            row.item.name.clone()
        };
        let display_name = row.name.clone();
        let key = key.clone();
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();

        self.busy_startup.insert(key.clone());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let handle = rt.spawn_bg(async move {
                win_util::set_startup_enabled(reg_name, location, next_enabled).await
            });
            let res = match handle.await {
                Ok(r) => r,
                Err(e) => Err(corepilot_core::CoreError::Msg(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy_startup.remove(&key);
                match res {
                    Ok(()) => {
                        if let Some(row) = this.startup.iter_mut().find(|row| row.key == key) {
                            row.item.enabled = next_enabled;
                        }
                        let state_str = if next_enabled {
                            tf(lang, "已启用", "Enabled")
                        } else {
                            tf(lang, "已禁用", "Disabled")
                        };
                        this.feedback.set(Some((
                            SharedString::from(format!("{display_name} → {state_str}")),
                            true,
                        )));
                    }
                    Err(e) => {
                        this.feedback.set(Some((SharedString::from(e.to_string()), false)));
                    }
                }
                this.mark_row_changed(key, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal_startup_path(&mut self, row_key: SharedString, path: SharedString, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        self.busy_reveal = Some(row_key.clone());
        cx.notify();

        self.reveal_task = Some(cx.spawn(async move |this, cx| {
            let p_bg = path.to_string();
            let handle = rt.spawn_bg(async move { win_util::reveal_in_explorer(p_bg).await });
            let res = match handle.await {
                Ok(r) => r,
                Err(e) => Err(corepilot_core::CoreError::Msg(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                if this.busy_reveal.as_ref() == Some(&row_key) {
                    this.busy_reveal = None;
                }
                this.mark_row_changed(row_key, cx);
                match res {
                    Ok(()) => {
                        this.feedback.set(Some((
                            SharedString::from(format!(
                                "{}: {path}",
                                tf(lang, "已在资源管理器定位", "Revealed in Explorer")
                            )),
                            true,
                        )));
                    }
                    Err(e) => {
                        this.feedback.set(Some((SharedString::from(e.to_string()), false)));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn run_service_action(
        &mut self,
        name: SharedString,
        display: SharedString,
        action: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.busy_service.contains_key(&name) {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();

        self.busy_service.insert(name.clone(), action);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let name_bg = name.to_string();
            let handle = rt.spawn_bg(async move {
                let res = win_util::control_service(name_bg, action.to_string()).await;
                if res.is_ok() {
                    let refreshed = win_util::list_services().await.ok();
                    (res, refreshed)
                } else {
                    (res, None)
                }
            });
            let (res, refreshed) = match handle.await {
                Ok(pair) => pair,
                Err(e) => (Err(corepilot_core::CoreError::Msg(e.to_string())), None),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy_service.remove(&name);
                match res {
                    Ok(()) => {
                        if let Some(items) = refreshed {
                            this.set_services(items, cx);
                        } else {
                            this.load_services(cx);
                        }
                        let verb = match action {
                            "start" => tf(lang, "已启动服务", "Started service"),
                            "stop" => tf(lang, "已停止服务", "Stopped service"),
                            _ => tf(lang, "已重启服务", "Restarted service"),
                        };
                        this.feedback
                            .set(Some((SharedString::from(format!("{verb}: {display}")), true)));
                    }
                    Err(e) => {
                        this.feedback.set(Some((SharedString::from(e.to_string()), false)));
                    }
                }
                this.mark_row_changed(name, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_confirm(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pending_confirm.set(None);
        cx.notify();
    }

    fn render_toolbar(&self, lang: Lang, cx: &mut Context<Self>) -> Div {
        let is_loading = match self.tab {
            SubTab::Startup => self.loading_startup,
            SubTab::Services => self.loading_services,
        };
        let tabs = vec![
            EfTab::new(format!(
                "{} · {}",
                tf(lang, "启动项", "Startup"),
                self.startup.len()
            )),
            EfTab::new(format!(
                "{} · {}",
                tf(lang, "系统服务", "Services"),
                self.services.len()
            )),
        ];
        let tab_view = cx.entity();

        h_flex()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .items_center()
            .child(
                div().flex_none().child(
                    EfTabs::new("svc-tab", TabsKind::Wedge, tabs, self.tab.index()).on_select(
                        move |ix, _window, cx| {
                            tab_view.update(cx, |this, cx| {
                                let next = if ix == 0 {
                                    SubTab::Startup
                                } else {
                                    SubTab::Services
                                };
                                if this.tab != next {
                                    this.tab_dir =
                                        if ix == 1 { SwapDir::Forward } else { SwapDir::Back };
                                    this.tab = next;
                                    cx.notify();
                                }
                            });
                        },
                    ),
                ),
            )
            .when(self.tab == SubTab::Services, |row| {
                let flt_view = cx.entity();
                let capsule = EfTabs::new(
                    "svc-filter",
                    TabsKind::Capsule,
                    vec![
                        EfTab::new(tf(lang, "全部", "ALL")),
                        EfTab::new(tf(lang, "运行中", "RUN")),
                        EfTab::new(tf(lang, "已停止", "STOP")),
                    ],
                    self.svc_filter.index(),
                )
                .on_select(move |ix, _, cx| {
                    let next = ServiceFilter::from_index(ix);
                    flt_view.update(cx, |this, cx| {
                        if this.svc_filter != next {
                            this.filter_dir = if next.index() > this.svc_filter.index() {
                                SwapDir::Forward
                            } else {
                                SwapDir::Back
                            };
                            this.svc_filter = next;
                            this.rebuild_service_filter();
                            cx.notify();
                        }
                    });
                });
                row.child(motion::enter(
                    div().flex_none().child(capsule),
                    "svc-filter-in",
                    (0.0, motion::ENTER_RISE),
                    0,
                    cx,
                ))
            })
            .child(div().flex_1())
            .child(
                EfInput::new("svc-search", &self.search_input)
                    .placeholder(tf(lang, "搜索启动项或服务名…", "Filter entries or services…"))
                    .width(280.0)
                    .cleanable(true),
            )
            .child(
                EfButton::new(
                    "svc-refresh-btn",
                    if is_loading {
                        tf(lang, "刷新中", "Syncing")
                    } else {
                        tf(lang, "刷新", "Refresh")
                    },
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(is_loading)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_all(true, cx);
                })),
            )
    }

    /// Column header and body of sub-tab `tab`. The table swap renders the leaving tab too, with
    /// `live` false: that layer sits on top for `dur::LEAVE`, so it carries no handlers.
    fn render_table(
        &self,
        tab: SubTab,
        live: bool,
        lang: Lang,
        view: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let (head, body) = match tab {
            SubTab::Startup => {
                let head = EfTableHead::new(spaced_columns(
                    vec![
                        EfColumn::flex(tf(lang, "启动项 / 命令行", "ENTRY / COMMAND"), 1.0)
                            .sortable(),
                        EfColumn::fixed(tf(lang, "位置", "LOCATION"), COL_ST_LOC).sortable(),
                        EfColumn::fixed(tf(lang, "文件位置", "LOCATION"), COL_ST_REVEAL),
                        EfColumn::fixed(tf(lang, "开关状态", "STATE"), COL_ST_TOG)
                            .right()
                            .sortable(),
                    ],
                    ST_GAP,
                ))
                .id("svc-startup-head")
                .sorted(head_index(self.startup_sort.column()), self.startup_sort_asc)
                .when(live, |head| {
                    let sort_view = view.clone();
                    head.on_sort(move |ix, _, cx| {
                        if let Some(col) = column_of_head(ix).and_then(StartupSort::from_column) {
                            sort_view.update(cx, |this, cx| this.toggle_startup_sort(col, cx));
                        }
                    })
                });
                let body = if self.filtered_startup.is_empty() {
                    EfEmpty::new(if self.loading_startup {
                        tf(lang, "正在读取注册表与启动目录…", "Loading startup entries…")
                    } else {
                        tf(lang, "无匹配启动项", "No matching startup entries")
                    })
                    .into_any_element()
                } else {
                    div()
                        .relative()
                        .size_full()
                        .child(
                            v_virtual_list(
                                view.clone(),
                                "nexus-startup-vlist",
                                self.startup_sizes.clone(),
                                move |view, visible_range, window, cx| {
                                    let now = cx.background_executor().now();
                                    visible_range
                                        .map(|ix| {
                                            view.render_startup_row(ix, lang, live, now, window, cx)
                                        })
                                        .collect()
                                },
                            )
                            .track_scroll(&self.startup_scroll),
                        )
                        .child(Scrollbar::vertical(&self.startup_scroll))
                        .into_any_element()
                };
                (head, body)
            }
            SubTab::Services => {
                let head = EfTableHead::new(spaced_columns(
                    vec![
                        EfColumn::fixed(tf(lang, "服务名称", "SERVICE"), COL_SVC_NAME).sortable(),
                        EfColumn::fixed("PID", COL_SVC_PID).right().sortable(),
                        EfColumn::flex(tf(lang, "服务描述", "DESCRIPTION"), 1.0),
                        EfColumn::fixed(tf(lang, "状态", "STATUS"), COL_SVC_STATUS).sortable(),
                        EfColumn::fixed(tf(lang, "组", "GROUP"), COL_SVC_GROUP).sortable(),
                        EfColumn::fixed(tf(lang, "控制", "CONTROL"), COL_SVC_CTRL).right(),
                    ],
                    SVC_GAP,
                ))
                .id("svc-services-head")
                .sorted(head_index(self.service_sort.column()), self.service_sort_asc)
                .when(live, |head| {
                    let sort_view = view.clone();
                    head.on_sort(move |ix, _, cx| {
                        if let Some(col) = column_of_head(ix).and_then(ServiceSort::from_column) {
                            sort_view.update(cx, |this, cx| this.toggle_service_sort(col, cx));
                        }
                    })
                });
                // Only the shown filter has rows to draw, so the leaving filter mounts nothing.
                let filter = self.svc_filter.index() as u64;
                let body = motion::swap(
                    "svc-filter-body",
                    filter,
                    self.filter_dir,
                    |key, _, _| (key == filter).then(|| self.render_service_body(live, lang, view)),
                    window,
                    cx,
                );
                (head, body)
            }
        };

        v_flex()
            .size_full()
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .pr(px(SCROLLBAR_GUTTER_PX))
                    .child(head),
            )
            .child(div().relative().flex_1().min_h_0().w_full().child(body))
            .into_any_element()
    }

    fn render_service_body(&self, live: bool, lang: Lang, view: &Entity<Self>) -> AnyElement {
        if self.filtered_services.is_empty() {
            return EfEmpty::new(if self.loading_services {
                tf(lang, "正在枚举 Windows SCM 服务…", "Enumerating SCM services…")
            } else {
                tf(lang, "无匹配系统服务", "No matching services")
            })
            .into_any_element();
        }
        div()
            .relative()
            .size_full()
            .child(
                v_virtual_list(
                    view.clone(),
                    "nexus-services-vlist",
                    self.service_sizes.clone(),
                    move |view, visible_range, window, cx| {
                        let now = cx.background_executor().now();
                        visible_range
                            .map(|ix| view.render_service_row(ix, lang, live, now, window, cx))
                            .collect()
                    },
                )
                .track_scroll(&self.service_scroll),
            )
            .child(Scrollbar::vertical(&self.service_scroll))
            .into_any_element()
    }

    fn render_startup_row(
        &self,
        vis_ix: usize,
        lang: Lang,
        live: bool,
        now: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self
            .filtered_startup
            .get(vis_ix)
            .and_then(|&ix| self.startup.get(ix))
        else {
            return div().h(px(ROW_HEIGHT_PX)).into_any_element();
        };
        let alpha = self.flicker_alpha(&row.key, now, window, cx);
        let dy = self
            .startup_reflow
            .as_ref()
            .map_or(0.0, |reflow| reflow.offset(vis_ix, now));
        let ef = Ef::of(cx);
        let is_busy_toggle = self.busy_startup.contains(&row.key);
        let is_busy_reveal = self.busy_reveal.as_ref() == Some(&row.key);

        let loc_label = match row.item.location.as_str() {
            "hkcu_run" => tf(lang, "当前用户", "HKCU"),
            "hklm_run" => tf(lang, "系统全局", "HKLM"),
            "startup_folder" => tf(lang, "启动目录", "Folder"),
            _ => tf(lang, "其他", "Other"),
        };
        let (on_label, off_label) = if is_busy_toggle {
            ("…", "…")
        } else {
            (tf(lang, "启用", "ON"), tf(lang, "禁用", "OFF"))
        };

        let toggle = EfToggle::new(row.tog_id.clone(), row.item.enabled)
            .labels(on_label, off_label)
            .disabled(is_busy_toggle)
            .when(live, |toggle| {
                let view = cx.entity();
                let key = row.key.clone();
                toggle.on_change(move |next, _window, cx| {
                    view.update(cx, |this, cx| this.toggle_startup_item(&key, next, cx));
                })
            });

        let locate = EfButton::new(
            row.rev_id.clone(),
            tf(lang, "定位目录", "Locate"),
            ButtonKind::Secondary,
        )
        .size(ButtonSize::Small)
        .busy(is_busy_reveal)
        .disabled(row.reveal_path.is_none())
        .when(live, |button| {
            let key = row.key.clone();
            let path = row.reveal_path.clone();
            button.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(path) = path.clone() {
                    this.reveal_startup_path(key.clone(), path, cx);
                }
            }))
        });

        let cells = h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(ST_GAP))
            .child(two_line(row.name.clone(), row.command.clone(), ef, cx).flex_1())
            .child(
                div()
                    .flex_none()
                    .w(px(COL_ST_LOC))
                    .flex()
                    .child(EfChip::new("startup-loc", loc_label, ChipKind::Code)),
            )
            .child(div().flex_none().w(px(COL_ST_REVEAL)).flex().child(locate))
            .child(
                h_flex()
                    .flex_none()
                    .w(px(COL_ST_TOG))
                    .justify_end()
                    .child(div().flex_none().opacity(alpha).child(toggle)),
            );

        row_slot(
            EfTableRow::new(row.row_id.clone())
                .height(ROW_HEIGHT_PX)
                .child(cells),
            dy,
        )
    }

    fn render_service_row(
        &self,
        vis_ix: usize,
        lang: Lang,
        live: bool,
        now: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self
            .filtered_services
            .get(vis_ix)
            .and_then(|&ix| self.services.get(ix))
        else {
            return div().h(px(ROW_HEIGHT_PX)).into_any_element();
        };
        let alpha = self.flicker_alpha(&row.name, now, window, cx);
        let dy = self
            .service_reflow
            .as_ref()
            .map_or(0.0, |reflow| reflow.offset(vis_ix, now));
        let ef = Ef::of(cx);
        let is_running = row.item.status == "running";
        let busy_act = self.busy_service.get(&row.name).copied();
        let any_row_busy = busy_act.is_some();

        let status_label = match row.item.status.as_str() {
            "running" => tf(lang, "运行中", "RUNNING"),
            "stopped" => tf(lang, "已停止", "STOPPED"),
            "paused" => tf(lang, "已暂停", "PAUSED"),
            _ => tf(lang, "其他", "OTHER"),
        };
        let status = EfChip::new("svc-status", status_label, ChipKind::Status)
            .tone(service_tone(&row.item.status));

        let controls = h_flex()
            .flex_none()
            .w(px(COL_SVC_CTRL))
            .justify_end()
            .gap(px(SVC_CTRL_GAP))
            .when(!is_running, |controls| {
                let start_busy = busy_act == Some("start");
                controls.child(
                    EfButton::new(
                        row.start_id.clone(),
                        tf(lang, "启动", "Start"),
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .busy(start_busy)
                    .disabled(any_row_busy && !start_busy)
                    .when(live, |button| {
                        let (name, display) = (row.name.clone(), row.display.clone());
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.run_service_action(name.clone(), display.clone(), "start", cx);
                        }))
                    }),
                )
            })
            .when(is_running, |controls| {
                let stop_busy = busy_act == Some("stop");
                let rst_busy = busy_act == Some("restart");
                controls
                    .child(
                        EfButton::new(
                            row.stop_id.clone(),
                            tf(lang, "停止", "Stop"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .busy(stop_busy)
                        .disabled(any_row_busy && !stop_busy)
                        .when(live, |button| {
                            let (name, display) = (row.name.clone(), row.display.clone());
                            button.on_click(cx.listener(move |this, _, _, cx| {
                                this.pending_confirm.set(Some(PendingServiceAction {
                                    name: name.clone(),
                                    display: display.clone(),
                                    action: "stop",
                                }));
                                cx.notify();
                            }))
                        }),
                    )
                    .child(
                        EfButton::new(
                            row.rst_id.clone(),
                            tf(lang, "重启", "Restart"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .busy(rst_busy)
                        .disabled(any_row_busy && !rst_busy)
                        .when(live, |button| {
                            let (name, display) = (row.name.clone(), row.display.clone());
                            button.on_click(cx.listener(move |this, _, _, cx| {
                                this.pending_confirm.set(Some(PendingServiceAction {
                                    name: name.clone(),
                                    display: display.clone(),
                                    action: "restart",
                                }));
                                cx.notify();
                            }))
                        }),
                    )
            });

        let cells = h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(SVC_GAP))
            .child(
                two_line(row.display.clone(), row.name.clone(), ef, cx)
                    .flex_none()
                    .w(px(COL_SVC_NAME)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(COL_SVC_PID))
                    .justify_end()
                    .child(ef_text(EfText::Body, row.pid.clone(), ef.ink, cx)),
            )
            .child(div().flex_1().min_w_0().child(
                ef_text(EfText::Caption, row.description.clone(), ef.ink_secondary, cx).truncate(),
            ))
            .child(
                div()
                    .flex_none()
                    .w(px(COL_SVC_STATUS))
                    .flex()
                    .child(div().flex_none().opacity(alpha).child(status)),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(COL_SVC_GROUP))
                    .child(ef_text(EfText::Caption, row.group.clone(), ef.ink_body, cx).truncate()),
            )
            .child(controls);

        row_slot(
            EfTableRow::new(row.row_id.clone())
                .height(ROW_HEIGHT_PX)
                .child(cells),
            dy,
        )
    }
}

impl Render for NexusServicesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let tab = self.tab;
        let now = cx.background_executor().now();
        let sliding = settle(&mut self.startup_reflow, tab == SubTab::Startup, now)
            | settle(&mut self.service_reflow, tab == SubTab::Services, now);
        if sliding {
            window.request_animation_frame();
        }
        let view = cx.entity();

        let feedback_t = motion::leaving(
            "svc-feedback-presence",
            self.feedback.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if feedback_t.is_none() && !self.feedback.shown() {
            self.feedback.clear();
        }
        let feedback = feedback_t.zip(self.feedback.get().cloned());
        let confirm_t = motion::leaving(
            "services-confirm-bar-presence",
            self.pending_confirm.shown(),
            dur::BAND_OUT,
            window,
            cx,
        );
        if confirm_t.is_none() && !self.pending_confirm.shown() {
            self.pending_confirm.clear();
        }
        let confirm = confirm_t.zip(self.pending_confirm.get().cloned());

        let toolbar = self.render_toolbar(lang, cx);
        let table = motion::swap(
            "svc-table",
            tab.index() as u64,
            self.tab_dir,
            |key, window, cx| {
                let shown = SubTab::from_key(key)?;
                Some(self.render_table(shown, shown == tab, lang, &view, window, cx))
            },
            window,
            cx,
        );

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .size_full()
                    .gap(px(8.))
                    .child(toolbar)
                    .when_some(feedback, |col, (t, (msg, ok))| {
                        col.child(
                            EfHazardBanner::new("svc-feedback", msg)
                                .tone(if ok { EfTone::Ok } else { EfTone::Danger })
                                .presence(t)
                                .collapse(true)
                                .on_dismiss(cx.listener(|this, _, _, cx| {
                                    this.feedback.set(None);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().flex_1().min_h_0().w_full().child(table)),
            )
            .when_some(confirm, |root, (t, pending)| {
                let stop = pending.action == "stop";
                let title = format!(
                    "{} \"{}\" ({}) ?",
                    if stop {
                        tf(lang, "确认停止系统服务", "Stop Windows service")
                    } else {
                        tf(lang, "确认重启系统服务", "Restart Windows service")
                    },
                    pending.display,
                    pending.name
                );
                let confirm_label = if stop {
                    tf(lang, "停止服务", "Stop")
                } else {
                    tf(lang, "重启服务", "Restart")
                };
                root.child(
                    EfScrim::new("services-confirm-scrim")
                        .free()
                        .presence(t)
                        .on_click(cx.listener(Self::cancel_confirm))
                        .child(
                            EfConfirmBar::new("services-confirm-bar", title)
                                .presence(t)
                                .desc(tf(
                                    lang,
                                    "关键系统底层服务（RPC/DCOM/LSM/Power/SAM/WMI）已内置保护，操作在后台 SCM 线程执行。",
                                    "Protected core Windows services (RPC/DCOM/LSM/Power/SAM/WMI) are automatically safeguarded.",
                                ))
                                .danger(true)
                                .cancel_label(tf(lang, "取消", "Cancel"))
                                .confirm_label(confirm_label)
                                .on_cancel(cx.listener(Self::cancel_confirm))
                                .on_confirm(cx.listener(|this, _, _, cx| {
                                    if !this.pending_confirm.shown() {
                                        return;
                                    }
                                    if let Some(p) = this.pending_confirm.get().cloned() {
                                        this.pending_confirm.set(None);
                                        this.run_service_action(p.name, p.display, p.action, cx);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}

/// Whether a list load that just ended queues the refresh toast (A4): the refresh was started by
/// `svc-refresh-btn` (`by_user`), neither list is still loading, and no load of it failed (a
/// failure is already on the feedback banner).
const fn refresh_toast_due(
    by_user: bool,
    loading_startup: bool,
    loading_services: bool,
    failed: bool,
) -> bool {
    by_user && !loading_startup && !loading_services && !failed
}

/// Drops `reflow` once settled or when its table is not shown; true while it still slides.
fn settle(reflow: &mut Option<Reflow>, shown: bool, now: Instant) -> bool {
    if reflow
        .as_ref()
        .is_some_and(|r| !shown || r.remain(now) <= 0.0)
    {
        *reflow = None;
    }
    reflow.is_some()
}

/// Per new display position, how many rows lower the item sat before the re-sort
/// (`old position - new position`); `before` and `after` hold the same item indices.
fn reflow_shift(before: &[usize], after: &[usize]) -> Vec<i32> {
    let old_pos: HashMap<usize, usize> = before
        .iter()
        .enumerate()
        .map(|(pos, &ix)| (ix, pos))
        .collect();
    after
        .iter()
        .enumerate()
        .map(|(pos, ix)| old_pos.get(ix).map_or(0, |&old| old as i32 - pos as i32))
        .collect()
}

/// Two-line name cell: title in `Body` / `ink` over a sub line in `RowSub` / `ink_secondary`.
fn two_line(title: SharedString, sub: SharedString, ef: &Ef, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(2.))
        .child(ef_text(EfText::Body, title, ef.ink, cx).truncate())
        .child(ef_text(EfText::RowSub, sub, ef.ink_secondary, cx).truncate())
}

/// Virtual-list slot: the row plus the scrollbar gutter, offset `dy` px while a sort reflow slides.
fn row_slot(row: EfTableRow, dy: f32) -> AnyElement {
    div()
        .relative()
        .top(px(dy))
        .w_full()
        .pr(px(SCROLLBAR_GUTTER_PX))
        .child(row)
        .into_any_element()
}

fn row_id(prefix: &str, key: &str) -> ElementId {
    ElementId::Name(SharedString::from(format!("{prefix}-{key}")))
}

/// `text`, or `"—"` when it is empty.
fn dash(text: &str) -> SharedString {
    if text.is_empty() {
        SharedString::new_static("—")
    } else {
        SharedString::from(text.to_owned())
    }
}

/// Interleaves `gap`-wide unlabeled spacer columns so `EfTableHead` (which has no gap of its own)
/// lines up with rows whose cells sit `gap` apart. Data column `i` lands at head index `2 * i`.
fn spaced_columns(columns: Vec<EfColumn>, gap: f32) -> Vec<EfColumn> {
    let mut out = Vec::with_capacity(columns.len() * 2);
    for (ix, column) in columns.into_iter().enumerate() {
        if ix > 0 {
            out.push(EfColumn::fixed("", gap));
        }
        out.push(column);
    }
    out
}

/// Head index of data column `column` in a [`spaced_columns`] header.
const fn head_index(column: usize) -> usize {
    column * 2
}

/// Data column of head index `head` in a [`spaced_columns`] header (`None` for spacers).
fn column_of_head(head: usize) -> Option<usize> {
    head.is_multiple_of(2).then_some(head / 2)
}

/// Status chip tone: running is healthy, stopped is neutral, anything else (paused, pending) needs
/// attention.
fn service_tone(status: &str) -> EfTone {
    match status {
        "running" => EfTone::Ok,
        "stopped" => EfTone::Neutral,
        _ => EfTone::Notice,
    }
}

/// True when a refresh moved a status chip from Ok into an alert tone (G3 threshold crossing).
fn tone_crossed(before: &str, after: &str) -> bool {
    service_tone(before) == EfTone::Ok
        && matches!(service_tone(after), EfTone::Notice | EfTone::Danger)
}

fn startup_row_key(location: &str, name: &str, command: &str) -> String {
    format!("{location}:{name}:{command}")
}

fn status_rank(status: &str) -> u8 {
    match status {
        "running" => 0,
        "paused" => 1,
        "stopped" => 2,
        _ => 3,
    }
}

/// Extracts the executable/target path from a Windows Run command string (quoted or unquoted).
fn extract_command_path(cmd: &str) -> Option<String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").trim().to_string()
    } else {
        // Unquoted path: try cutting at common executable extensions first so paths with spaces work.
        let lower = trimmed.to_ascii_lowercase();
        let mut found = None;
        for ext in [".exe", ".lnk", ".bat", ".cmd", ".msc", ".vbs", ".ps1"] {
            if let Some(pos) = lower.find(ext) {
                found = Some(trimmed[..pos + ext.len()].trim().to_string());
                break;
            }
        }
        found.unwrap_or_else(|| trimmed.split_whitespace().next().unwrap_or("").to_string())
    };
    if candidate.is_empty() {
        return None;
    }
    // Accept absolute drive / UNC / env-var paths.
    if candidate.contains('\\') || candidate.contains('/') {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaced_columns_interleave_gap_spacers() {
        let cols = spaced_columns(
            vec![
                EfColumn::flex("A", 1.0).sortable(),
                EfColumn::fixed("B", 40.0),
                EfColumn::fixed("C", 20.0).right(),
            ],
            8.0,
        );
        assert_eq!(cols.len(), 5);
        assert_eq!(cols[0].label.as_ref(), "A");
        assert_eq!(cols[1].label.as_ref(), "");
        assert_eq!(cols[1].width, Some(8.0));
        assert!(!cols[1].sortable);
        assert_eq!(cols[2].label.as_ref(), "B");
        assert_eq!(cols[3].width, Some(8.0));
        assert_eq!(cols[4].label.as_ref(), "C");
        assert!(spaced_columns(Vec::new(), 8.0).is_empty());
    }

    #[test]
    fn head_index_round_trips_and_skips_spacers() {
        for column in 0..6 {
            assert_eq!(column_of_head(head_index(column)), Some(column));
        }
        assert_eq!(column_of_head(1), None);
        assert_eq!(column_of_head(7), None);
    }

    #[test]
    fn sort_keys_map_to_their_columns() {
        for sort in [StartupSort::Name, StartupSort::Location, StartupSort::Enabled] {
            assert_eq!(StartupSort::from_column(sort.column()), Some(sort));
        }
        assert_eq!(StartupSort::from_column(2), None);
        for sort in [
            ServiceSort::Display,
            ServiceSort::Pid,
            ServiceSort::Status,
            ServiceSort::Group,
        ] {
            assert_eq!(ServiceSort::from_column(sort.column()), Some(sort));
        }
        assert_eq!(ServiceSort::from_column(2), None);
        assert_eq!(ServiceSort::from_column(5), None);
    }

    #[test]
    fn service_tone_by_status() {
        assert_eq!(service_tone("running"), EfTone::Ok);
        assert_eq!(service_tone("stopped"), EfTone::Neutral);
        assert_eq!(service_tone("paused"), EfTone::Notice);
        assert_eq!(service_tone("other"), EfTone::Notice);
    }

    #[test]
    fn tone_crossing_is_ok_into_alert_only() {
        assert!(tone_crossed("running", "paused"));
        assert!(tone_crossed("running", "other"));
        assert!(!tone_crossed("running", "stopped"));
        assert!(!tone_crossed("stopped", "paused"));
        assert!(!tone_crossed("paused", "other"));
    }

    #[test]
    fn sub_tab_indices_round_trip_through_swap_keys() {
        assert_eq!(SubTab::Startup.index(), 0);
        assert_eq!(SubTab::Services.index(), 1);
        for tab in [SubTab::Startup, SubTab::Services] {
            assert_eq!(SubTab::from_key(tab.index() as u64), Some(tab));
        }
        assert_eq!(SubTab::from_key(2), None);
    }

    #[test]
    fn service_filter_indices_round_trip() {
        for filter in [
            ServiceFilter::All,
            ServiceFilter::Running,
            ServiceFilter::Stopped,
        ] {
            assert_eq!(ServiceFilter::from_index(filter.index()), filter);
        }
    }

    #[test]
    fn startup_keys_tell_same_stem_entries_apart() {
        assert_ne!(
            startup_row_key("startup_folder", "foo", r"C:\Startup\foo.lnk"),
            startup_row_key("startup_folder", "foo", r"C:\Startup\foo.bat"),
        );
    }

    #[test]
    fn reflow_slides_each_slot_from_its_old_position_and_settles() {
        assert_eq!(reflow_shift(&[0, 1, 2], &[2, 0, 1]), vec![2, -1, -1]);
        assert_eq!(reflow_shift(&[4, 7], &[4, 7]), vec![0, 0]);

        let at = Instant::now();
        let mut reflow = Some(Reflow {
            shift: vec![2, -1],
            at,
        });
        let r = reflow.as_ref().map(|r| (r.offset(0, at), r.offset(1, at), r.offset(5, at)));
        assert_eq!(r, Some((2.0 * ROW_HEIGHT_PX, -ROW_HEIGHT_PX, 0.0)));
        assert!(settle(&mut reflow, true, at));
        assert!(!settle(&mut reflow, true, at + SLIDE));
        assert!(reflow.is_none());

        let mut hidden = Some(Reflow { shift: vec![1], at });
        assert!(!settle(&mut hidden, false, at));
    }

    #[test]
    fn refresh_toast_only_ends_a_clean_button_refresh() {
        assert!(refresh_toast_due(true, false, false, false));
        // The first load (`ensure_loaded`) queues nothing.
        assert!(!refresh_toast_due(false, false, false, false));
        // Not ended while either list still loads.
        assert!(!refresh_toast_due(true, true, false, false));
        assert!(!refresh_toast_due(true, false, true, false));
        assert!(!refresh_toast_due(true, true, true, false));
        // A failed load already set the feedback banner.
        assert!(!refresh_toast_due(true, false, false, true));
    }

    #[test]
    fn completion_flicker_ends_lit() {
        assert_eq!(motion::flick(0.0, 0.0, FLICKER_BLINKS), 0.0);
        assert_eq!(
            motion::flick(FLICKER.as_secs_f32(), 0.0, FLICKER_BLINKS),
            1.0
        );
    }
}
