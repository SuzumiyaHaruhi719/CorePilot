//! Storage Topography: 3D storage terrain landing and the realtime NTFS `$MFT` treemap workspace.
//!
//! Landing: the terrain canvas (one tower per volume, the focused one lifted on springs), a dock of
//! volume bands with parallel-scan checkboxes, and a capacity inspector with the scan CTA.
//! Workspace: one wedge tab per scanned volume, a toolbar (crumbs, metric, color mode, detail
//! level, pause, rail, maximize), the cached squarified treemap and the sector inspector rail.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use corepilot_core::disk_scan::{
    self, FLAG_AGGREGATED, FLAG_DENIED, FLAG_HIDDEN, FLAG_IS_DIR, FLAG_REPARSE, FLAG_SYSTEM,
    ItemRow, ScanProgress, TreeNode, TreeView, VolumeInfo,
};
use corepilot_core::{CoreEvent, win_util};
use corepilot_theme::ef::motion::{self, SwapDir, dur};
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChamberHeader, EfCheckbox, EfChip,
    EfDataBand, EfDialog, EfDivider, EfEmpty, EfHazardBanner, EfHue, EfIconButton, EfKeyValue,
    EfMenu, EfMenuItem, EfMicroTag, EfNumeral, EfPanel, EfProgress, EfReadout, EfSegmented,
    EfSlider, EfStage, EfStat, EfTab, EfTabs, EfTagPair, EfText, EfTone,
    EfTooltip, IconButtonKind, ProgressKind, StageKind, TabsKind, WEDGE_ROW_H, ef_text, shape,
    spaced,
};
use corepilot_theme::{
    Camera3D, CubicBezier, EndfieldFonts, EndfieldIcon, FxTier, Lang, Vec3, ef_spring,
    orbital_spring, paint_hatched_zone, paint_perspective_ellipse, snap_spring, telemetry_spring,
    tf, tf_string,
};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, ContentMask, Context, CursorStyle, Div,
    ElementId, Entity, FocusHandle, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, NavigationDirection, ParentElement as _, PathBuilder, Pixels,
    Point, Render, ShapedLine, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    Task, TextAlign, TextRun, Window, canvas, div, fill, point, px, size,
};

use crate::app_model::CorePilotGlobal;
use crate::model_assets::{
    ModelAssetId, ModelCacheGlobal, StorageTowerState, compute_anchored_sprite_bounds,
    paint_anchored_sprite, storage_meta,
};

/// Cancels an underlying Tokio background bridge task automatically when dropped.
struct BgGuard(Option<Box<dyn FnOnce()>>);

impl Drop for BgGuard {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

const LOD_MIN: u8 = 1;
const LOD_MAX: u8 = 17;
const LOD_DEFAULT: u8 = 3;
const SIDE_ROW_HEIGHT: f32 = 42.0;
const SIDE_TOP_LIMIT: u32 = 80;
/// Chamber header height (`EfChamberHeader`), collapsed while maximized.
const CHAMBER_HEADER_H: f32 = 81.0;
const INSPECTOR_W: f32 = 420.0;
const MODAL_W: f32 = 980.0;
const MODAL_STAGE_H: f32 = 440.0;
const DOCK_CHIP_W: f32 = 216.0;
/// Unsupported (non-NTFS) volume chips use the disabled alpha.
const UNSUPPORTED_OPACITY: f32 = 0.502;
const RAIL_W: f32 = 332.0;
const RAIL_GAP: f32 = 12.0;
const TOOLTIP_W: f32 = 248.0;
const SKIPPED_DRAWER_H: f32 = 120.0;
/// Entrance offset and base delay of the landing / workspace cascades.
const ENTER_FROM: (f32, f32) = (0.0, 14.0);
const ENTER_BASE_MS: u64 = 120;
/// G3 "insert list item" entrance offset, used for items that appear under a condition.
const INSERT_FROM: (f32, f32) = (0.0, 8.0);
/// Hue tile fills at 0x64 / 0x4C / 0x26 alpha over the dark treemap band.
const HUE_FILL_A: f32 = 0.392;
const HUE_FILL_A_SOFT: f32 = 0.298;
const DIR_DEEP_A: f32 = 0.149;
/// Survey-frame padding around the squarified treemap layout area (left/top for rulers, right/bottom for strip).
const LAYOUT_PAD_LT: f32 = 14.0;
const LAYOUT_PAD_RB: f32 = 8.0;

/// Absolute LOD floor: `1 => 0 (全部)`, `2 => 128 KB`, `3 => 256 KB` … `17 => 4 GB`.
#[inline]
fn lod_min_bytes(lod: u8) -> u64 {
    let d = lod.clamp(LOD_MIN, LOD_MAX);
    if d <= 1 {
        0
    } else {
        (64 * 1024_u64) << (d - 1)
    }
}

fn lod_floor_label(lod: u8, lang: Lang) -> SharedString {
    let min_b = lod_min_bytes(lod);
    if min_b == 0 {
        format!("≥ {}", tf(lang, "全部", "all")).into()
    } else {
        format!("≥ {}", format_bytes_compact(min_b)).into()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum SizeMetric {
    #[default]
    Alloc,
    Logical,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum ColorMode {
    #[default]
    Group,
    FileType,
    Cushion,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum SideListMode {
    #[default]
    ThisFolder,
    LargestFiles,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TileKind {
    Dir,
    File,
    Agg,
    Pending,
    Rest,
}

#[derive(Clone)]
struct ScanTabState {
    scan_id: String,
    letter: String,
    label: String,
    root: String,
    used_bytes: u64,
    progress: Option<ScanProgress>,
    tree: Option<Arc<TreeView>>,
    /// Identity of `tree` (0 = no tree); the treemap layout cache is keyed by it.
    tree_seq: u64,
    top_items: Vec<ItemRow>,
    focus_path: Option<String>,
    drill_stack: Vec<String>,
    selected_node: Option<u32>,
    selected_path: Option<String>,
    expanded_dir: Option<u32>,
    last_pulled_gen: u64,
    last_ui_tick: Option<Instant>,
    tree_in_flight: bool,
}

impl ScanTabState {
    fn from_volume(vol: &VolumeInfo) -> Self {
        let used_bytes = vol.total.saturating_sub(vol.free);
        Self {
            scan_id: vol.scan_id.clone(),
            letter: vol.letter.clone(),
            label: vol.label.clone(),
            root: vol.root.clone(),
            used_bytes,
            progress: None,
            tree: None,
            tree_seq: 0,
            top_items: Vec::new(),
            focus_path: None,
            drill_stack: Vec::new(),
            selected_node: None,
            selected_path: None,
            expanded_dir: None,
            last_pulled_gen: 0,
            last_ui_tick: None,
            tree_in_flight: false,
        }
    }

    /// True once the pulled tree is the folder the tab asks for (a drill's tree has arrived).
    fn tree_matches_focus(&self) -> bool {
        let want = self.focus_path.as_deref().unwrap_or(&self.root);
        self.tree.as_ref().is_some_and(|tv| {
            tv.focus_path
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(want.trim_end_matches('\\'))
        })
    }

    fn current_path_display(&self) -> String {
        if let Some(ref p) = self.focus_path {
            p.clone()
        } else if let Some(ref t) = self.tree {
            t.focus_path.clone()
        } else {
            self.root.clone()
        }
    }

    fn is_scanning(&self) -> bool {
        self.progress
            .as_ref()
            .is_none_or(|p| p.status == "scanning")
    }

    fn pending_bytes(&self) -> u64 {
        if !self.is_scanning() || self.focus_path.is_some() {
            return 0;
        }
        let scanned = self.progress.as_ref().map(|p| p.bytes_alloc).unwrap_or(0);
        self.used_bytes.saturating_sub(scanned)
    }
}

/// What a cached treemap layout shows: the tree snapshot it was built from and every input that
/// changes its tiles.
#[derive(Clone, PartialEq, Eq)]
struct TileSpec {
    tree_seq: u64,
    metric: SizeMetric,
    color_mode: ColorMode,
    is_dark: bool,
    expanded_dir: Option<u32>,
    pending_bucket: u64,
}

/// Key of one cached squarified layout: the tiles at one canvas size.
#[derive(Clone, PartialEq, Eq)]
struct LayoutKey {
    tiles: TileSpec,
    width_px: u32,
    height_px: u32,
}

/// One precomputed, pruned (`>= 2×2px`) treemap tile ready for O(1) GPU paint & hit-test.
#[derive(Clone)]
struct TreemapRect {
    node_id: u32,
    kind: TileKind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    is_dir: bool,
    base_color: Hsla,
    label: SharedString,
    size_text: SharedString,
    /// `size_text` in the `EfText::Label` spacing, built with the layout instead of per paint.
    size_line: SharedString,
    /// Centered `EfText::Label` line of pending ("Scanning…") and "smaller items" tiles.
    center_line: SharedString,
    header_h: f32,
    size_bytes: u64,
    file_count: u32,
    target_path: Option<String>,
    of_path: Option<String>,
    /// Top-level group (size rank under the shown folder); new tiles power on group by group.
    group: u16,
}

/// Geometry-only copy of a tile of the layout that is leaving (no labels are drawn for it).
#[derive(Clone, Copy)]
struct GhostRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: Hsla,
    hatch: bool,
}

struct PendingZoom {
    /// +1 = into a child folder, -1 = out to a parent.
    dir: f32,
    /// In: the clicked tile in the OLD layout's space. Out: resolved later from `from_path`.
    anchor: Option<[f32; 4]>,
    /// Out: the folder we are leaving; its tile in the NEW layout becomes the anchor.
    from_path: String,
    ghosts: Rc<[GhostRect]>,
    ghost_size: (f32, f32),
}

struct ZoomAnim {
    dir: f32,
    /// In: rect in the old layout space. Out: rect in the new layout space.
    anchor: [f32; 4],
    ghosts: Rc<[GhostRect]>,
    ghost_size: (f32, f32),
    started: Instant,
}

/// Layout-landing morph: per new rect, where it starts (`None` = new tile, flickers on).
struct Morph {
    from: Rc<[Option<[f32; 4]>]>,
    appear_at: Rc<[f32]>,
    started: Instant,
}

#[derive(Default)]
struct TreemapLayoutCache {
    key: Option<LayoutKey>,
    in_flight_key: Option<LayoutKey>,
    /// The running background layout; replacing it drops a superseded one.
    task: Option<Task<()>>,
    last_bounds: Bounds<Pixels>,
    /// Canvas size the rects were laid out for (they are stretched to the canvas while it animates).
    size: (f32, f32),
    rects: Vec<TreemapRect>,
    root_total_bytes: u64,
}

/// One cached row for the virtualized side rail (`此目录` / `最大文件`, up to 80 rows).
#[derive(Clone)]
struct SideListRow {
    /// Element-id key derived from the row's item, so per-row motion state follows the item.
    key: u64,
    /// Tree node of a "this folder" row.
    node_id: Option<u32>,
    name: SharedString,
    path: Option<String>,
    size_text: SharedString,
    is_dir: bool,
    is_agg: bool,
    color: Hsla,
    bar_frac: f32,
}

/// Floating Endfield right-click context menu state for treemap tiles & side-list rows.
#[derive(Clone)]
struct StorageContextMenu {
    pos: Point<Pixels>,
    target_path: Option<String>,
    is_dir: bool,
    can_drill: bool,
    is_agg: bool,
    from_treemap: bool,
}

/// Projected 3D tower + callout hit box stored during terrain paint for O(N<=12) click/hover.
#[derive(Clone)]
struct TerrainHitRegion {
    scan_id: String,
    bounds: Bounds<Pixels>,
}

/// Landing scan call-to-action: targets, button label and queue summary line.
struct ScanCta {
    targets: Vec<VolumeInfo>,
    label: SharedString,
    queue: SharedString,
}

/// One context-menu entry's effect.
#[derive(Clone)]
enum CtxAction {
    Open(String),
    Up,
    Explorer(String, bool),
    Copy(String),
    Rescan(String),
}

/// Storage Topography — 3D Topographic Storage Terrain & Interactive MFT Treemap.
pub struct StorageTopoView {
    active: bool,
    focus_handle: FocusHandle,
    volumes: Vec<VolumeInfo>,
    volumes_loading: bool,
    volumes_error: motion::Lingering<SharedString>,
    focused_volume_id: Option<String>,
    hovered_volume_id: Option<String>,
    selected_volumes: HashSet<String>,
    show_add_modal: bool,
    pending_auto_scan: bool,
    starting_scan: bool,
    activation: u64,
    /// Direction of a treemap drill waiting for its new tree to be laid out.
    pending_drill: Option<f32>,
    /// Treemap drill zoom waiting for the new folder's layout (captured on click).
    pending_zoom: Option<PendingZoom>,
    /// Running treemap drill zoom.
    zoom: Option<ZoomAnim>,
    /// Layout-landing morph: per new rect, where it starts (None = new tile, flickers on).
    morph: Option<Morph>,
    next_tree_seq: u64,
    menu_seq: u64,
    toast_seq: u64,

    terrain_hits: Rc<RefCell<Vec<TerrainHitRegion>>>,

    tabs: Vec<ScanTabState>,
    active_scan_id: Option<String>,

    metric: SizeMetric,
    color_mode: ColorMode,
    lod: u8,
    pause_refresh: bool,
    skipped_drawer_open: bool,

    // Workspace layout & side rail state
    side_mode: SideListMode,
    side_rows: Vec<SideListRow>,
    side_sizes: Rc<Vec<Size<Pixels>>>,
    side_scroll: VirtualListScrollHandle,
    rail_open: bool,
    maximized: bool,

    // Hover tooltip + context menu state
    hovered_node: Option<u32>,
    hovered_rect: Option<TreemapRect>,
    hover_pos: Option<Point<Pixels>>,
    context_menu: motion::Lingering<StorageContextMenu>,

    layout_cache: Rc<RefCell<TreemapLayoutCache>>,
    status_toast: motion::Lingering<SharedString>,
    /// The active tab's scan error, kept while its banner leaves.
    scan_err_shown: motion::Lingering<SharedString>,

    _event_task: Task<()>,
    _volumes_task: Option<Task<()>>,
    _scan_task: Option<Task<()>>,
    _tree_task: Option<Task<()>>,
    _top_task: Option<Task<()>>,
    _action_task: Option<Task<()>>,
}

impl StorageTopoView {
    pub fn new(auto_scan_system: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let focus_handle = cx.focus_handle();
        let (tx, rx) = async_channel::bounded::<CoreEvent>(64);
        let mut bcast = rt.subscribe_events();
        let bg_handle = rt.spawn_bg(async move {
            loop {
                match bcast.recv().await {
                    Ok(ev @ CoreEvent::DiskScanProgress(_)) => {
                        if tx.is_closed() {
                            break;
                        }
                        let _ = tx.try_send(ev);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        if e.to_string().contains("closed") {
                            break;
                        }
                    }
                }
            }
        });
        let bg_guard = BgGuard(Some(Box::new(move || bg_handle.abort())));

        let event_task = cx.spawn_in(window, async move |this, cx| {
            let _keep = bg_guard;
            while let Ok(ev) = rx.recv().await {
                if let CoreEvent::DiskScanProgress(prog) = ev {
                    let ok = this.update_in(cx, |view, window, cx| {
                        view.on_scan_progress(prog, window, cx);
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }
        });

        let mut view = Self {
            active: true,
            focus_handle,
            volumes: Vec::new(),
            volumes_loading: true,
            volumes_error: motion::Lingering::new(),
            focused_volume_id: None,
            hovered_volume_id: None,
            selected_volumes: HashSet::new(),
            show_add_modal: false,
            pending_auto_scan: auto_scan_system,
            starting_scan: false,
            activation: 0,
            pending_drill: None,
            pending_zoom: None,
            zoom: None,
            morph: None,
            next_tree_seq: 0,
            menu_seq: 0,
            toast_seq: 0,
            terrain_hits: Rc::new(RefCell::new(Vec::with_capacity(12))),
            tabs: Vec::new(),
            active_scan_id: None,
            metric: SizeMetric::Alloc,
            color_mode: ColorMode::Group,
            lod: LOD_DEFAULT,
            pause_refresh: false,
            skipped_drawer_open: false,
            side_mode: SideListMode::ThisFolder,
            side_rows: Vec::new(),
            side_sizes: Rc::new(Vec::new()),
            side_scroll: VirtualListScrollHandle::new(),
            rail_open: true,
            maximized: false,
            hovered_node: None,
            hovered_rect: None,
            hover_pos: None,
            context_menu: motion::Lingering::new(),
            layout_cache: Rc::new(RefCell::new(TreemapLayoutCache::default())),
            status_toast: motion::Lingering::new(),
            scan_err_shown: motion::Lingering::new(),
            _event_task: event_task,
            _volumes_task: None,
            _scan_task: None,
            _tree_task: None,
            _top_task: None,
            _action_task: None,
        };
        view.refresh_volumes(window, cx);
        view
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            self.activation = self.activation.wrapping_add(1);
            cx.notify();
        }
    }

    pub fn trigger_system_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.volumes.is_empty() {
            self.pending_auto_scan = true;
            if !self.volumes_loading {
                self.refresh_volumes(window, cx);
            }
            return;
        }
        self.pending_auto_scan = false;
        let target = self
            .volumes
            .iter()
            .find(|v| v.supported && v.letter.eq_ignore_ascii_case(system_drive()))
            .or_else(|| self.volumes.iter().find(|v| v.supported))
            .cloned();
        if let Some(vol) = target {
            self.focused_volume_id = Some(vol.scan_id.clone());
            self.start_scans(vec![vol], window, cx);
        }
    }

    fn default_focused_volume(&self) -> Option<&VolumeInfo> {
        if let Some(ref fid) = self.focused_volume_id {
            if let Some(v) = self.volumes.iter().find(|v| &v.scan_id == fid) {
                return Some(v);
            }
        }
        self.volumes
            .iter()
            .find(|v| v.letter.eq_ignore_ascii_case(system_drive()))
            .or_else(|| self.volumes.first())
    }

    /// Clears a pending treemap drill gate (content that needs no layout: first scan, empty, scan start).
    fn swap_drill_now(&mut self, _dir: f32) {
        self.pending_drill = None;
    }

    /// Gates a treemap drill until the active tab's new tree is laid out, so the zoom starts once
    /// the new folder's tiles are ready.
    fn swap_drill_when_ready(&mut self, dir: f32) {
        self.pending_drill = Some(dir);
    }

    /// Snapshots the current treemap tiles before a drill so the canvas can zoom into or out of them.
    fn capture_zoom(&mut self, dir: f32, target: &str, cx: &App) {
        let cache = self.layout_cache.borrow();
        if !motion::motion_on(cx) || cache.rects.is_empty() {
            drop(cache);
            self.pending_zoom = None;
            return;
        }
        let ghosts: Rc<[GhostRect]> = cache
            .rects
            .iter()
            .map(|r| GhostRect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
                color: r.base_color,
                hatch: matches!(r.kind, TileKind::Agg | TileKind::Rest | TileKind::Pending),
            })
            .collect();
        let ghost_size = cache.size;
        let (anchor, from_path) = if dir > 0.0 {
            (
                Some(find_dir_anchor(&cache.rects, ghost_size, target)),
                String::new(),
            )
        } else {
            (None, target.to_string())
        };
        drop(cache);
        self.pending_zoom = Some(PendingZoom {
            dir,
            anchor,
            from_path,
            ghosts,
            ghost_size,
        });
    }

    /// Resolves the leaving folder's tile in the newly laid out parent treemap.
    fn find_out_anchor(&self, from_path: &str) -> [f32; 4] {
        let cache = self.layout_cache.borrow();
        find_dir_anchor(&cache.rects, cache.size, from_path)
    }

    /// Starts a pending treemap zoom once the new folder's layout is on screen (called at top of render).
    fn settle_pending_drill(&mut self) {
        let Some(dir) = self.pending_drill else {
            return;
        };
        let shown = self.layout_cache.borrow().key.as_ref().map(|k| k.tiles.tree_seq);
        let ready = self.active_tab().is_none_or(|tab| {
            tab.tree.is_none() || (shown == Some(tab.tree_seq) && tab.tree_matches_focus())
        });
        if ready {
            self.swap_drill_now(dir);
            if let Some(p) = self.pending_zoom.take() {
                let anchor = match p.anchor {
                    Some(a) => a,
                    None => self.find_out_anchor(&p.from_path),
                };
                self.morph = None;
                self.zoom = Some(ZoomAnim {
                    dir: p.dir,
                    anchor,
                    ghosts: p.ghosts,
                    ghost_size: p.ghost_size,
                    started: Instant::now(),
                });
            } else {
                // Tab switch (or a drill with nothing to zoom from): the landed tiles power on staggered.
                // render drops this right away when motion is off.
                let cache = self.layout_cache.borrow();
                self.morph = (!cache.rects.is_empty())
                    .then(|| build_layout_morph(&[], cache.size, &cache.rects, cache.size));
            }
        }
    }

    /// Shows the dismissible status banner; every new message replays its wipe.
    fn show_status(&mut self, msg: impl Into<SharedString>) {
        self.status_toast.set(Some(msg.into()));
        self.toast_seq = self.toast_seq.wrapping_add(1);
    }

    fn refresh_volumes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.volumes_loading = true;
        self.volumes_error.set(None);
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(disk_scan::disk_list_volumes()).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.volumes_loading = false;
                match res {
                    Ok(Ok(vols)) => {
                        view.volumes = vols;
                        if view
                            .focused_volume_id
                            .as_ref()
                            .is_none_or(|fid| !view.volumes.iter().any(|v| &v.scan_id == fid))
                        {
                            view.focused_volume_id =
                                view.default_focused_volume().map(|v| v.scan_id.clone());
                        }
                        if view.pending_auto_scan && view.tabs.is_empty() {
                            view.trigger_system_scan(window, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        view.volumes_error.set(Some(SharedString::from(e.to_string())));
                    }
                    Err(e) => {
                        view.volumes_error.set(Some(SharedString::from(e.to_string())));
                    }
                }
                cx.notify();
            });
        });
        self._volumes_task = Some(task);
        cx.notify();
    }

    fn start_scans(&mut self, vols: Vec<VolumeInfo>, window: &mut Window, cx: &mut Context<Self>) {
        if vols.is_empty() {
            return;
        }
        let mut ids_to_start = Vec::with_capacity(vols.len());
        let mut first_id: Option<String> = None;

        for vol in vols {
            if !vol.supported {
                continue;
            }
            if first_id.is_none() {
                first_id = Some(vol.scan_id.clone());
            }
            ids_to_start.push(vol.scan_id.clone());
            if let Some(existing) = self.tabs.iter_mut().find(|t| t.scan_id == vol.scan_id) {
                existing.progress = None;
                existing.last_pulled_gen = 0;
                existing.focus_path = None;
                existing.drill_stack.clear();
                existing.selected_node = None;
                existing.selected_path = None;
                existing.expanded_dir = None;
                existing.last_ui_tick = None;
            } else {
                self.tabs.push(ScanTabState::from_volume(&vol));
            }
        }

        if ids_to_start.is_empty() {
            return;
        }
        if std::mem::take(&mut self.show_add_modal) {
            window.focus(&self.focus_handle, cx);
        }
        self.selected_volumes.clear();
        self.context_menu.set(None);
        if let Some(fid) = first_id {
            self.active_scan_id = Some(fid);
        }
        self.swap_drill_now(1.0);
        self.pending_zoom = None;
        self.zoom = None;
        self.morph = None;
        self.hovered_node = None;
        self.hovered_rect = None;
        self.hover_pos = None;
        self.starting_scan = true;
        self.rebuild_side_rows(cx);

        // Rule-2: NEVER invoke synchronous disk_scan_start / Win32 volume setup on the GPUI thread.
        let rt = CorePilotGlobal::runtime(cx);
        let handle = rt.tokio_handle();
        let ids_bg = ids_to_start.clone();
        let scan_task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    handle
                        .spawn_blocking(move || {
                            disk_scan::disk_scan_start(ids_bg.clone())?;
                            let mut progs = Vec::with_capacity(ids_bg.len());
                            for id in ids_bg {
                                if let Ok(prog) = disk_scan::disk_scan_status(id.clone()) {
                                    progs.push((id, prog));
                                }
                            }
                            Ok::<_, corepilot_core::error::CoreError>(progs)
                        })
                        .await
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.starting_scan = false;
                match res {
                    Ok(Ok(Ok(progs))) => {
                        for (id, prog) in progs {
                            if let Some(tab) = view.tabs.iter_mut().find(|t| t.scan_id == id) {
                                tab.progress = Some(prog);
                            }
                        }
                        view.pull_active_tree(window, cx, true);
                    }
                    Ok(Ok(Err(e))) => view.show_status(e.to_string()),
                    Ok(Err(e)) => view.show_status(e.to_string()),
                    Err(e) => view.show_status(e.to_string()),
                }
                cx.notify();
            });
        });
        self._scan_task = Some(scan_task);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn rescan_tab(&mut self, scan_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu.set(None);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.scan_id == scan_id) {
            tab.progress = None;
            tab.tree = None;
            tab.tree_seq = 0;
            tab.top_items.clear();
            tab.focus_path = None;
            tab.drill_stack.clear();
            tab.selected_node = None;
            tab.selected_path = None;
            tab.expanded_dir = None;
            tab.last_pulled_gen = 0;
            tab.last_ui_tick = None;
        }
        self.pending_zoom = None;
        self.zoom = None;
        self.morph = None;
        self.hovered_node = None;
        self.hovered_rect = None;
        self.hover_pos = None;
        self.starting_scan = true;
        self.rebuild_side_rows(cx);

        // Rule-2: cancel + restart off the GPUI foreground thread.
        let rt = CorePilotGlobal::runtime(cx);
        let handle = rt.tokio_handle();
        let scan_id_bg = scan_id.clone();
        let scan_task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    handle
                        .spawn_blocking(move || {
                            let _ = disk_scan::disk_scan_cancel(scan_id_bg.clone());
                            disk_scan::disk_scan_start(vec![scan_id_bg.clone()])?;
                            let prog = disk_scan::disk_scan_status(scan_id_bg.clone()).ok();
                            Ok::<_, corepilot_core::error::CoreError>((scan_id_bg, prog))
                        })
                        .await
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.starting_scan = false;
                match res {
                    Ok(Ok(Ok((sid, prog)))) => {
                        if let Some(prog) = prog {
                            if let Some(tab) = view.tabs.iter_mut().find(|t| t.scan_id == sid) {
                                tab.progress = Some(prog);
                            }
                        }
                        view.pull_active_tree(window, cx, true);
                    }
                    Ok(Ok(Err(e))) => view.show_status(e.to_string()),
                    Ok(Err(e)) => view.show_status(e.to_string()),
                    Err(e) => view.show_status(e.to_string()),
                }
                cx.notify();
            });
        });
        self._scan_task = Some(scan_task);
        cx.notify();
    }

    fn cancel_scan_bg(&self, scan_id: String, cx: &Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let handle = rt.tokio_handle();
        rt.spawn_bg(async move {
            let _ = handle
                .spawn_blocking(move || disk_scan::disk_scan_cancel(scan_id))
                .await;
        });
    }

    fn close_tab(&mut self, scan_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu.set(None);
        self.cancel_scan_bg(scan_id.to_string(), cx);
        let old_ix = self.tabs.iter().position(|t| t.scan_id == scan_id).unwrap_or(0);
        // The tab that takes over is the first remaining one; its index before the removal gives
        // the swap direction.
        let next_ix = self.tabs.iter().position(|t| t.scan_id != scan_id).unwrap_or(0);
        self.tabs.retain(|t| t.scan_id != scan_id);
        if self.active_scan_id.as_deref() == Some(scan_id) {
            self.active_scan_id = self.tabs.first().map(|t| t.scan_id.clone());
            self.pending_zoom = None;
            self.zoom = None;
            self.morph = None;
            self.hovered_node = None;
            self.hovered_rect = None;
            self.hover_pos = None;
            if self.active_scan_id.is_none() {
                self.maximized = false;
            }
            self.rebuild_side_rows(cx);
            if self.active_scan_id.is_some() {
                self.swap_drill_when_ready(if next_ix > old_ix { 1.0 } else { -1.0 });
                self.pull_active_tree(window, cx, true);
            }
        }
        cx.notify();
    }

    fn select_tab(&mut self, scan_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_scan_id.as_deref() == Some(scan_id.as_str()) {
            return;
        }
        let old_ix = self
            .active_scan_id
            .as_deref()
            .and_then(|id| self.tabs.iter().position(|t| t.scan_id == id))
            .unwrap_or(0);
        let new_ix = self
            .tabs
            .iter()
            .position(|t| t.scan_id == scan_id)
            .unwrap_or(old_ix);
        self.swap_drill_when_ready(if new_ix >= old_ix { 1.0 } else { -1.0 });
        self.pending_zoom = None;
        self.zoom = None;
        self.morph = None;
        self.active_scan_id = Some(scan_id);
        self.context_menu.set(None);
        self.hovered_node = None;
        self.hovered_rect = None;
        self.hover_pos = None;
        self.rebuild_side_rows(cx);
        self.pull_active_tree(window, cx, true);
        cx.notify();
    }

    fn set_lod(&mut self, next: u8, window: &mut Window, cx: &mut Context<Self>) {
        let clamped = next.clamp(LOD_MIN, LOD_MAX);
        if clamped == self.lod {
            return;
        }
        self.lod = clamped;
        self.pull_active_tree(window, cx, false);
        cx.notify();
    }

    fn on_scan_progress(&mut self, prog: ScanProgress, window: &mut Window, cx: &mut Context<Self>) {
        let is_active = self.active_scan_id.as_deref() == Some(prog.scan_id.as_str());
        let finished = prog.status != "scanning";
        let mut should_pull_tree = false;
        let mut should_notify = false;

        if let Some(tab) = self.tabs.iter_mut().find(|t| t.scan_id == prog.scan_id) {
            let now = Instant::now();
            // Throttle progress updates to ~3 Hz while scanning; always deliver terminal states immediately.
            let throttle_ok = finished
                || tab
                    .last_ui_tick
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(320));
            if !throttle_ok {
                return;
            }
            tab.last_ui_tick = Some(now);
            let gen_changed = prog.generation > tab.last_pulled_gen && prog.generation > 0;
            tab.progress = Some(prog);
            should_notify = true;

            if is_active && !self.pause_refresh && (gen_changed || finished) && !tab.tree_in_flight {
                should_pull_tree = true;
            }
        }

        // The terminal snapshot is pulled even while hidden: no later event would bring it.
        let visible = self.active && !corepilot_core::ui_visibility::ui_occluded();
        if should_pull_tree && (finished || visible) {
            self.pull_active_tree(window, cx, finished);
        }
        if should_notify && visible {
            cx.notify();
        }
    }

    fn lod_params(&self) -> (u8, u64, u32) {
        let min_bytes = lod_min_bytes(self.lod);
        (16, min_bytes, 9000)
    }

    fn pull_active_tree(&mut self, window: &mut Window, cx: &mut Context<Self>, include_top: bool) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let scan_id = tab.scan_id.clone();
        let focus_path = tab.focus_path.clone();
        // A pull started after the scan ended returns the final snapshot.
        let started_final = !tab.is_scanning();
        let (depth, min_bytes, max_nodes) = self.lod_params();
        if let Some(tab) = self.active_tab_mut() {
            tab.tree_in_flight = true;
        }

        let rt = CorePilotGlobal::runtime(cx);
        let scan_id_tree = scan_id.clone();
        let focus_tree = focus_path.clone();
        let tree_task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(disk_scan::disk_tree(
                    scan_id_tree.clone(),
                    focus_tree,
                    Some(depth),
                    Some(min_bytes),
                    Some(max_nodes),
                ))
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                let is_active = view.active_scan_id.as_deref() == Some(scan_id_tree.as_str());
                let mut first_tree = false;
                let mut missed_final = false;
                if let Some(tab) = view.tabs.iter_mut().find(|t| t.scan_id == scan_id_tree) {
                    tab.tree_in_flight = false;
                    // The scan ended while this pull ran: its terminal pull was skipped.
                    missed_final = !started_final && !tab.is_scanning();
                    if let Ok(Ok(tv)) = res {
                        first_tree = tab.tree.is_none();
                        view.next_tree_seq += 1;
                        tab.last_pulled_gen = tv.generation;
                        tab.tree = Some(Arc::new(tv));
                        tab.tree_seq = view.next_tree_seq;
                    }
                }
                if is_active && first_tree {
                    view.swap_drill_now(1.0);
                }
                view.rebuild_side_rows(cx);
                if is_active && missed_final && !view.pause_refresh {
                    view.pull_active_tree(window, cx, true);
                }
                cx.notify();
            });
        });
        self._tree_task = Some(tree_task);

        if include_top {
            let rt_top = CorePilotGlobal::runtime(cx);
            let scan_id_top = scan_id;
            let focus_top = focus_path;
            let top_task = cx.spawn_in(window, async move |this, cx| {
                let res = rt_top
                    .spawn_bg(disk_scan::disk_top_items(
                        scan_id_top.clone(),
                        focus_top,
                        Some(SIDE_TOP_LIMIT),
                    ))
                    .await;
                let _ = this.update_in(cx, |view, _window, cx| {
                    if let Ok(Ok(items)) = res {
                        if let Some(tab) = view.tabs.iter_mut().find(|t| t.scan_id == scan_id_top) {
                            tab.top_items = items;
                        }
                        view.rebuild_side_rows(cx);
                        cx.notify();
                    }
                });
            });
            self._top_task = Some(top_task);
        }
    }

    /// Rebuilds the cached virtualized side-rail list (`此目录` or `最大文件`, up to 80 rows).
    /// Runs ONLY when `tree`, `top_items`, `side_mode`, `metric`, or active tab changes — NEVER in `render()`.
    fn rebuild_side_rows(&mut self, cx: &Context<Self>) {
        let ef = Ef::of(cx);
        let metric = self.metric;
        let color_mode = self.color_mode;
        let Some(tab) = self.active_tab() else {
            self.side_rows.clear();
            self.side_sizes = Rc::new(Vec::new());
            return;
        };

        let mut rows: Vec<SideListRow> = Vec::with_capacity(SIDE_TOP_LIMIT as usize);
        match self.side_mode {
            SideListMode::ThisFolder => {
                if let Some(ref tv) = tab.tree {
                    let mut kids: Vec<&TreeNode> = tv
                        .nodes
                        .iter()
                        .filter(|n| n.parent == 0 && n.id != 0)
                        .collect();
                    kids.sort_unstable_by_key(|b| std::cmp::Reverse(node_size(b, metric)));
                    let max_sz = kids
                        .first()
                        .map(|n| node_size(n, metric).max(1))
                        .unwrap_or(1);
                    for (i, n) in kids.into_iter().take(SIDE_TOP_LIMIT as usize).enumerate() {
                        let is_dir = n.flags & FLAG_IS_DIR != 0;
                        let is_agg = n.flags & FLAG_AGGREGATED != 0;
                        let sz = node_size(n, metric);
                        let path = if is_agg {
                            None
                        } else {
                            Some(reconstruct_node_path(tv, n.id))
                        };
                        rows.push(SideListRow {
                            key: row_key(&n.name, path.as_deref()),
                            node_id: Some(n.id),
                            name: SharedString::from(n.name.clone()),
                            path,
                            size_text: SharedString::from(format_bytes(sz)),
                            is_dir,
                            is_agg,
                            color: tile_fill(ef, &n.name, n.flags, 0, i as u16, color_mode),
                            bar_frac: (sz as f64 / max_sz as f64).clamp(0.02, 1.0) as f32,
                        });
                    }
                }
            }
            SideListMode::LargestFiles => {
                let file_mode = if color_mode == ColorMode::Group {
                    ColorMode::FileType
                } else {
                    color_mode
                };
                let files: Vec<&ItemRow> = tab
                    .top_items
                    .iter()
                    .filter(|r| r.flags & FLAG_IS_DIR == 0)
                    .take(SIDE_TOP_LIMIT as usize)
                    .collect();
                let max_sz = files
                    .first()
                    .map(|r| item_size(r, metric).max(1))
                    .unwrap_or(1);
                for item in files {
                    let is_agg = item.flags & FLAG_AGGREGATED != 0;
                    let sz = item_size(item, metric);
                    rows.push(SideListRow {
                        key: row_key(&item.name, Some(&item.path)),
                        node_id: None,
                        name: SharedString::from(item.name.clone()),
                        path: (!is_agg).then(|| item.path.clone()),
                        size_text: SharedString::from(format_bytes(sz)),
                        is_dir: false,
                        is_agg,
                        color: tile_fill(ef, &item.name, item.flags, 0, 0, file_mode),
                        bar_frac: (sz as f64 / max_sz as f64).clamp(0.02, 1.0) as f32,
                    });
                }
            }
        }

        let sizes = vec![size(px(280.), px(SIDE_ROW_HEIGHT)); rows.len()];
        self.side_rows = rows;
        self.side_sizes = Rc::new(sizes);
    }

    fn drill_into(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_zoom(1.0, &path, cx);
        let Some(tab) = self.active_tab_mut() else {
            self.pending_zoom = None;
            return;
        };
        let prev = tab.current_path_display();
        if prev.eq_ignore_ascii_case(&path) {
            self.pending_zoom = None;
            return;
        }
        tab.drill_stack.push(prev);
        tab.focus_path = Some(path);
        tab.selected_node = None;
        tab.selected_path = None;
        tab.expanded_dir = None;
        self.context_menu.set(None);
        self.swap_drill_when_ready(1.0);
        self.hovered_node = None;
        self.hovered_rect = None;
        self.hover_pos = None;
        self.side_scroll.set_offset(point(px(0.), px(0.)));
        self.pull_active_tree(window, cx, true);
        cx.notify();
    }

    fn jump_to_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let leaving = self
            .active_tab()
            .map(|t| t.current_path_display())
            .unwrap_or_default();
        self.capture_zoom(-1.0, &leaving, cx);
        let Some(tab) = self.active_tab_mut() else {
            self.pending_zoom = None;
            return;
        };
        let root_norm = tab.root.trim_end_matches('\\').to_string();
        let target_norm = path.trim_end_matches('\\');
        let is_root = target_norm.eq_ignore_ascii_case(&root_norm);
        let target_len = target_norm.len();
        if is_root {
            tab.focus_path = None;
            tab.drill_stack.clear();
        } else {
            tab.focus_path = Some(path);
            tab.drill_stack.retain(|p| p.len() < target_len);
        }
        tab.selected_node = None;
        tab.selected_path = None;
        tab.expanded_dir = None;
        self.context_menu.set(None);
        self.swap_drill_when_ready(-1.0);
        self.hovered_node = None;
        self.hovered_rect = None;
        self.hover_pos = None;
        self.side_scroll.set_offset(point(px(0.), px(0.)));
        self.pull_active_tree(window, cx, true);
        cx.notify();
    }

    fn navigate_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let leaving = self
            .active_tab()
            .map(|t| t.current_path_display())
            .unwrap_or_default();
        self.capture_zoom(-1.0, &leaving, cx);
        let Some(tab) = self.active_tab_mut() else {
            self.pending_zoom = None;
            return;
        };
        if let Some(prev) = tab.drill_stack.pop() {
            if prev
                .trim_end_matches('\\')
                .eq_ignore_ascii_case(tab.root.trim_end_matches('\\'))
            {
                tab.focus_path = None;
            } else {
                tab.focus_path = Some(prev);
            }
        } else if let Some(ref cur) = tab.focus_path {
            let trimmed = cur.trim_end_matches('\\');
            if let Some(pos) = trimmed.rfind('\\') {
                let parent = &trimmed[..=pos];
                if parent
                    .trim_end_matches('\\')
                    .eq_ignore_ascii_case(tab.root.trim_end_matches('\\'))
                {
                    tab.focus_path = None;
                } else {
                    tab.focus_path = Some(parent.to_string());
                }
            } else {
                tab.focus_path = None;
            }
        } else {
            self.pending_zoom = None;
            return;
        }
        tab.selected_node = None;
        tab.selected_path = None;
        tab.expanded_dir = None;
        self.context_menu.set(None);
        self.swap_drill_when_ready(-1.0);
        self.hovered_node = None;
        self.hovered_rect = None;
        self.hover_pos = None;
        self.side_scroll.set_offset(point(px(0.), px(0.)));
        self.pull_active_tree(window, cx, true);
        cx.notify();
    }

    fn reveal_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(win_util::reveal_in_explorer(path)).await;
            if let Ok(Err(e)) = res {
                let _ = this.update_in(cx, |view, _, cx| {
                    view.show_status(e.to_string());
                    cx.notify();
                });
            }
        });
        self._action_task = Some(task);
    }

    fn open_folder_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        let handle = rt.tokio_handle();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    handle
                        .spawn_blocking(move || open_folder_blocking(&path))
                        .await
                })
                .await;
            if let Ok(Ok(Err(err))) = res {
                let _ = this.update_in(cx, |view, _, cx| {
                    view.show_status(err);
                    cx.notify();
                });
            }
        });
        self._action_task = Some(task);
    }

    fn copy_path(&mut self, path: String, cx: &mut Context<Self>) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        self.show_status(format!("{}: {path}", tf(lang, "已复制路径", "Path copied")));
        cx.notify();
    }

    fn open_context_menu(&mut self, menu: StorageContextMenu, cx: &mut Context<Self>) {
        self.context_menu.set(Some(menu));
        self.menu_seq = self.menu_seq.wrapping_add(1);
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let mods = &ev.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        if key.eq_ignore_ascii_case("escape") {
            if self.context_menu.shown() {
                self.context_menu.set(None);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.show_add_modal {
                self.show_add_modal = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.maximized {
                self.maximized = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.active_tab().is_some_and(|t| t.focus_path.is_some()) {
                self.navigate_up(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.show_add_modal || self.active_scan_id.is_none() {
            return;
        }
        if key.eq_ignore_ascii_case("backspace") {
            if self.active_tab().is_some_and(|t| t.focus_path.is_some()) {
                self.navigate_up(window, cx);
                cx.stop_propagation();
            }
        } else if key.eq_ignore_ascii_case("f") {
            self.maximized = !self.maximized;
            self.context_menu.set(None);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_workspace_nav_back(
        &mut self,
        _ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_tab().is_some_and(|t| t.focus_path.is_some()) {
            self.navigate_up(window, cx);
            cx.stop_propagation();
        }
    }

    fn active_tab(&self) -> Option<&ScanTabState> {
        let id = self.active_scan_id.as_deref()?;
        self.tabs.iter().find(|t| t.scan_id == id)
    }

    fn active_tab_mut(&mut self) -> Option<&mut ScanTabState> {
        let id = self.active_scan_id.as_deref()?.to_string();
        self.tabs.iter_mut().find(|t| t.scan_id == id)
    }

    fn hit_test_terrain(&self, pos: Point<Pixels>) -> Option<String> {
        let hits = self.terrain_hits.borrow();
        // Traverse in reverse painter order so foreground towers/tags win.
        for reg in hits.iter().rev() {
            if pos.x >= reg.bounds.origin.x
                && pos.x <= reg.bounds.right()
                && pos.y >= reg.bounds.origin.y
                && pos.y <= reg.bounds.bottom()
            {
                return Some(reg.scan_id.clone());
            }
        }
        None
    }

    fn on_terrain_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hit = self.hit_test_terrain(ev.position);
        if hit != self.hovered_volume_id {
            self.hovered_volume_id = hit;
            cx.notify();
        }
    }

    fn on_terrain_left_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hit_id) = self.hit_test_terrain(ev.position) else {
            return;
        };
        let double = ev.click_count >= 2;
        if self.focused_volume_id.as_deref() != Some(hit_id.as_str()) {
            self.focused_volume_id = Some(hit_id.clone());
            cx.notify();
        }
        if double {
            if let Some(vol) = self
                .volumes
                .iter()
                .find(|v| v.scan_id == hit_id && v.supported)
                .cloned()
            {
                self.start_scans(vec![vol], window, cx);
            }
        }
    }

    fn hit_test_treemap_rect(&self, window_pos: Point<Pixels>) -> Option<(TreemapRect, Point<Pixels>)> {
        let cache = self.layout_cache.borrow();
        let b = cache.last_bounds;
        let lx: f32 = (window_pos.x - b.origin.x).into();
        let ly: f32 = (window_pos.y - b.origin.y).into();
        let bw: f32 = b.size.width.into();
        let bh: f32 = b.size.height.into();
        if lx < 0.0 || ly < 0.0 || lx > bw || ly > bh {
            return None;
        }
        // The rects may be stretched to a canvas that is still animating: test in layout space.
        let (lw, lh) = cache.size;
        let (ux, uy) = (lx * lw / bw.max(1.0), ly * lh / bh.max(1.0));
        // Traverse in reverse paint order so deeply nested children win over enclosing dirs.
        for rect in cache.rects.iter().rev() {
            if rect.kind == TileKind::Pending {
                continue;
            }
            if ux >= rect.x
                && ux <= rect.x + rect.w
                && uy >= rect.y
                && uy <= rect.y + rect.h
            {
                return Some((rect.clone(), point(px(lx), px(ly))));
            }
        }
        None
    }

    fn on_treemap_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context_menu.shown() {
            return;
        }
        let hit = self.hit_test_treemap_rect(ev.position);
        match hit {
            Some((rect, local_pos)) => {
                let next_id = if rect.kind == TileKind::Rest {
                    None
                } else {
                    Some(rect.node_id)
                };
                let moved = self.hover_pos != Some(local_pos);
                let changed = next_id != self.hovered_node
                    || self.hovered_rect.as_ref().map(|r| (r.node_id, r.kind))
                        != Some((rect.node_id, rect.kind));
                if changed || moved {
                    self.hovered_node = next_id;
                    self.hovered_rect = Some(rect);
                    self.hover_pos = Some(local_pos);
                    cx.notify();
                }
            }
            None => {
                if self.hovered_node.is_some() || self.hovered_rect.is_some() || self.hover_pos.is_some() {
                    self.hovered_node = None;
                    self.hovered_rect = None;
                    self.hover_pos = None;
                    cx.notify();
                }
            }
        }
    }

    fn on_treemap_left_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if self.context_menu.shown() {
            self.context_menu.set(None);
            cx.notify();
            return;
        }
        let Some((rect, _)) = self.hit_test_treemap_rect(ev.position) else {
            return;
        };
        if rect.kind == TileKind::Rest {
            if let Some(parent_path) = rect.of_path {
                self.drill_into(parent_path, window, cx);
            }
            return;
        }
        let full_path = rect.target_path.clone().unwrap_or_else(|| {
            self.active_tab()
                .and_then(|t| t.tree.as_ref())
                .map(|tv| reconstruct_node_path(tv, rect.node_id))
                .unwrap_or_default()
        });

        if ev.click_count >= 2 {
            if rect.is_dir && !full_path.is_empty() {
                self.drill_into(full_path, window, cx);
            } else if rect.kind != TileKind::Agg && !full_path.is_empty() {
                self.reveal_path(full_path, window, cx);
            }
            return;
        }

        if let Some(tab) = self.active_tab_mut() {
            tab.selected_node = Some(rect.node_id);
            tab.selected_path = (!full_path.is_empty()).then_some(full_path);
            if rect.is_dir {
                tab.expanded_dir = if tab.expanded_dir == Some(rect.node_id) {
                    None
                } else {
                    Some(rect.node_id)
                };
            }
        }
        cx.notify();
    }

    fn on_treemap_right_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let hit = self.hit_test_treemap_rect(ev.position);
        let (target_path, is_dir, can_drill, is_agg) = match hit {
            Some((rect, _)) if rect.kind != TileKind::Rest => {
                let p = rect.target_path.clone().or_else(|| {
                    self.active_tab()
                        .and_then(|t| t.tree.as_ref())
                        .map(|tv| reconstruct_node_path(tv, rect.node_id))
                        .filter(|s| !s.is_empty())
                });
                if let Some(tab) = self.active_tab_mut() {
                    tab.selected_node = Some(rect.node_id);
                    tab.selected_path = p.clone();
                }
                let is_agg = rect.kind == TileKind::Agg;
                let can_drill = rect.is_dir && p.is_some();
                (p, rect.is_dir, can_drill, is_agg)
            }
            _ => (None, false, false, false),
        };
        self.open_context_menu(
            StorageContextMenu {
                pos: ev.position,
                target_path,
                is_dir,
                can_drill,
                is_agg,
                from_treemap: true,
            },
            cx,
        );
    }

    // =========================================================================
    // Rendering
    // =========================================================================

    /// Spring-driven camera pan/yaw, survey-zone glide and per-tower focus/hover/fill for one stage.
    /// Zero frames in `FxTier::Eco` / reduce-motion; settles to 0 FPS when idle.
    fn terrain_anim_frame(
        &self,
        focused_id: Option<&str>,
        is_modal: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> TerrainAnimFrame {
        let fx_tier = FxTier::current(cx);
        let hovered_id = self.hovered_volume_id.as_deref();
        let count = self.volumes.len().min(12);
        let focused_ix = focused_id
            .and_then(|fid| self.volumes[..count].iter().position(|v| v.scan_id == fid))
            .unwrap_or(0);
        let (target_fwx, target_fwz) = if count > 0 {
            volume_world_position(focused_ix, count)
        } else {
            (0.0, 0.0)
        };
        let scope_ix = usize::from(is_modal);
        let cam_pan_x = ef_spring(
            ElementId::from(("stor-cam-pan-x", scope_ix)),
            target_fwx * 14.0,
            orbital_spring(),
            fx_tier,
            window,
            cx,
        ) * 0.01;
        let cam_d_yaw = ef_spring(
            ElementId::from(("stor-cam-yaw", scope_ix)),
            -target_fwx * 2.5,
            orbital_spring(),
            fx_tier,
            window,
            cx,
        )
        .to_radians();
        let zone_cx = ef_spring(
            ElementId::from(("stor-zone-x", scope_ix)),
            target_fwx * 100.0,
            orbital_spring(),
            fx_tier,
            window,
            cx,
        ) * 0.01;
        let zone_cz = ef_spring(
            ElementId::from(("stor-zone-z", scope_ix)),
            target_fwz * 100.0,
            orbital_spring(),
            fx_tier,
            window,
            cx,
        ) * 0.01;

        let mut towers: Vec<TowerAnimState> = Vec::with_capacity(count);
        for (i, vol) in self.volumes.iter().take(count).enumerate() {
            let is_focused = focused_id == Some(vol.scan_id.as_str()) || (focused_id.is_none() && i == 0);
            let is_hovered = hovered_id == Some(vol.scan_id.as_str());
            let used = vol.total.saturating_sub(vol.free);
            let frac = volume_used_fraction(vol.total, used);
            let tw_key = scope_ix * 16 + i;
            let focus_t = (ef_spring(
                ElementId::from(("stor-tw-foc", tw_key)),
                if is_focused { 100.0_f32 } else { 0.0_f32 },
                snap_spring(),
                fx_tier,
                window,
                cx,
            ) * 0.01)
                .clamp(0.0, 1.0);
            let hover_t = (ef_spring(
                ElementId::from(("stor-tw-hov", tw_key)),
                if is_hovered { 100.0_f32 } else { 0.0_f32 },
                snap_spring(),
                fx_tier,
                window,
                cx,
            ) * 0.01)
                .clamp(0.0, 1.0);
            let fill_frac = (ef_spring(
                ElementId::from(("stor-tw-fill", tw_key)),
                frac * 100.0,
                telemetry_spring(),
                fx_tier,
                window,
                cx,
            ) * 0.01)
                .clamp(0.0, 1.0);
            towers.push(TowerAnimState {
                focus_t,
                hover_t,
                fill_frac,
            });
        }
        TerrainAnimFrame {
            cam_pan_x,
            cam_d_yaw,
            zone_cx,
            zone_cz,
            towers,
        }
    }

    /// Scan targets (checked volumes, else the focused one), CTA label and queue line.
    fn scan_cta(&self, focused: Option<&VolumeInfo>, lang: Lang) -> ScanCta {
        let selected_vols: Vec<VolumeInfo> = self
            .volumes
            .iter()
            .filter(|v| v.supported && self.selected_volumes.contains(&v.scan_id))
            .cloned()
            .collect();
        let selected_count = selected_vols.len();
        let targets: Vec<VolumeInfo> = if !selected_vols.is_empty() {
            selected_vols.clone()
        } else {
            focused.iter().filter(|v| v.supported).map(|v| (*v).clone()).collect()
        };
        let label: SharedString = if selected_count > 1 {
            tf_string(
                lang,
                format!("并行 MFT 扫描 ({selected_count} 卷)"),
                format!("PARALLEL MFT SCAN ({selected_count})"),
            )
        } else if let Some(target) = targets.first() {
            tf_string(
                lang,
                format!("开始 MFT 极速扫描 ({})", target.letter),
                format!("START MFT SCAN ({})", target.letter),
            )
        } else {
            SharedString::from(tf(lang, "开始 MFT 极速扫描", "START MFT FAST SCAN"))
        };
        let queue: SharedString = if selected_count > 0 {
            let letters: Vec<&str> = selected_vols.iter().map(|v| v.letter.as_str()).collect();
            tf_string(
                lang,
                format!("并行扫描队列 · 已选 {selected_count} 卷 ({})", letters.join(" + ")),
                format!("PARALLEL QUEUE · {selected_count} VOLS ({})", letters.join(" + ")),
            )
        } else if let Some(fvol) = focused {
            let lbl = if fvol.label.is_empty() {
                tf(lang, "本地卷", "LOCAL VOLUME")
            } else {
                fvol.label.as_str()
            };
            tf_string(
                lang,
                format!("当前聚焦目标 · {} {} (双击柱体直达)", fvol.root, lbl),
                format!("ACTIVE TARGET · {} {} (DBL-CLICK TO SCAN)", fvol.root, lbl),
            )
        } else {
            SharedString::from(tf(lang, "正在探测本地存储卷…", "PROBING LOCAL VOLUMES…"))
        };
        ScanCta {
            targets,
            label,
            queue,
        }
    }

    /// T header: chamber header with the add-disk action in the workspace.
    fn render_header(&self, tab: Option<&ScanTabState>, lang: Lang, cx: &Context<Self>) -> EfChamberHeader {
        let last_crumb: SharedString = match tab {
            Some(t) => t.letter.clone().into(),
            None => "VOLUMES".into(),
        };
        let header = EfChamberHeader::new("storage-header", tf(lang, "存储地形", "STORAGE TOPOGRAPHY"))
            .crumbs([SharedString::from("COREPILOT"), SharedString::from("STORAGE"), last_crumb])
            .code("STO-03")
            .subtitle("STORAGE TOPOGRAPHY")
            .counter(format!("{:02} VOLS", self.volumes.len()))
            .epoch(self.activation);
        if tab.is_none() {
            return header;
        }
        header.action(
            EfButton::new("stor-add-disk", tf(lang, "添加磁盘", "ADD DISK"), ButtonKind::Secondary)
                .size(ButtonSize::Small)
                .icon(EndfieldIcon::Plus)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.show_add_modal = true;
                    this.refresh_volumes(window, cx);
                    cx.notify();
                })),
        )
    }

    /// T1: terrain stage (canvas, `$MFT` tag, probe state, volume dock) beside the inspector.
    /// Built on `App` so the `stor-state` swap can rebuild it as its leaving layer.
    fn render_landing(
        &self,
        lang: Lang,
        is_modal: bool,
        view: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let focused_vol = self.default_focused_volume().cloned();
        let focused_id = focused_vol.as_ref().map(|v| v.scan_id.clone());
        let anim = self.terrain_anim_frame(focused_id.as_deref(), is_modal, window, cx);
        let scene = TerrainScene {
            ef,
            fonts: EndfieldFonts::try_global(cx).cloned().unwrap_or_default(),
            volumes: self.volumes.clone(),
            focused_id: focused_id.clone(),
            hovered_id: self.hovered_volume_id.clone(),
            anim,
            free_word: tf(lang, "可用", "FREE").into(),
            local_vol_word: tf(lang, "本地卷", "LOCAL").into(),
            hits: self.terrain_hits.clone(),
        };
        let cursor = if self.hovered_volume_id.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::Crosshair
        };
        let probing = (self.volumes_loading && self.volumes.is_empty()).then(|| {
            v_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(div().w(px(160.)).child(EfProgress::new(
                    "stor-probe",
                    0.0,
                    ProgressKind::Indeterminate,
                )))
                .child(ef_text(
                    EfText::Caption,
                    tf(lang, "正在探测本地存储卷拓扑…", "PROBING LOCAL STORAGE TOPOGRAPHY…"),
                    ef.ink_secondary,
                    cx,
                ))
        });
        let dock = (!self.volumes.is_empty())
            .then(|| self.render_dock(focused_id.as_deref(), lang, is_modal, view, window, cx));
        let stage = div()
            .id(SharedString::from(format!("stor-terrain-stage-{is_modal}")))
            .relative()
            .flex_1()
            .min_w_0()
            .map(|d| if is_modal { d.h(px(MODAL_STAGE_H)) } else { d.h_full() })
            .cursor(cursor)
            .on_mouse_move(window.listener_for(view, Self::on_terrain_mouse_move))
            .on_mouse_down(MouseButton::Left, window.listener_for(view, Self::on_terrain_left_down))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| paint_storage_terrain_3d(window, bounds, &scene, cx),
                )
                .size_full(),
            )
            .child(div().absolute().top_0().left_0().child(EfMicroTag::new("NTFS $MFT")))
            .children(probing)
            .children(dock);

        let inspector = self.render_inspector(focused_vol.as_ref(), lang, view, window, cx);
        let vol_err_t = motion::leaving(
            "stor-vol-err-presence",
            self.volumes_error.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        let right = v_flex()
            .flex_none()
            .w(px(INSPECTOR_W))
            .gap(px(10.))
            .when_some(vol_err_t.zip(self.volumes_error.get().cloned()), |col, (t, err)| {
                col.child(
                    EfHazardBanner::new(
                        "stor-vol-err",
                        tf(lang, "磁盘卷枚举失败", "VOLUME ENUMERATION FAILED"),
                    )
                    .tone(EfTone::Danger)
                    .desc(err)
                    .presence(t)
                    .collapse(true),
                )
            })
            .child(inspector);

        let epoch = self.activation;
        h_flex()
            .w_full()
            .gap(px(16.))
            .when(!is_modal, |row| row.h_full())
            .child(motion::enter_staggered(stage, ("stor-land-stage", epoch), 0, ENTER_FROM, ENTER_BASE_MS, cx))
            .child(motion::enter_staggered(right, ("stor-land-insp", epoch), 1, ENTER_FROM, ENTER_BASE_MS, cx))
            .into_any_element()
    }

    /// T1 dock: pool summary head row and one band per volume with its parallel-scan checkbox.
    fn render_dock(
        &self,
        focused_id: Option<&str>,
        lang: Lang,
        is_modal: bool,
        view: &Entity<Self>,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let total_all_bytes: u64 = self.volumes.iter().map(|v| v.total).sum();
        let free_all_bytes: u64 = self.volumes.iter().map(|v| v.free).sum();
        let pool_summary = tf_string(
            lang,
            format!(
                "总容量 {} · 合计可用 {}",
                format_bytes(total_all_bytes),
                format_bytes(free_all_bytes)
            ),
            format!(
                "POOL {} · FREE {}",
                format_bytes(total_all_bytes),
                format_bytes(free_all_bytes)
            ),
        );
        let selected_count = self
            .volumes
            .iter()
            .filter(|v| v.supported && self.selected_volumes.contains(&v.scan_id))
            .count();

        let chips: Vec<AnyElement> = self
            .volumes
            .iter()
            .enumerate()
            .map(|(i, vol)| {
                let scan_id_focus = vol.scan_id.clone();
                let scan_id_chk = vol.scan_id.clone();
                let is_focused = focused_id == Some(vol.scan_id.as_str());
                let is_checked = self.selected_volumes.contains(&vol.scan_id);
                let already_open = self.tabs.iter().any(|t| t.scan_id == vol.scan_id);
                let used = vol.total.saturating_sub(vol.free);
                let frac = volume_used_fraction(vol.total, used);
                let label = if vol.label.is_empty() {
                    tf(lang, "本地卷", "LOCAL")
                } else {
                    vol.label.as_str()
                };
                // Capacity unreadable (empty bay, locked volume): no value, no meter.
                let known = vol.total > 0;
                let mut band = EfDataBand::new(
                    SharedString::from(format!("stor-dock-chip-{}-{is_modal}", vol.scan_id)),
                    format!("{} {label}", vol.letter),
                )
                .bar(if frac >= 0.90 { ef.danger } else { ef.hue(EfHue::Disk) })
                .value(if already_open {
                    "OPEN".to_string()
                } else if known {
                    format!("{:.0}%", frac * 100.0)
                } else {
                    "—".to_string()
                })
                .selected(is_focused)
                .on_click(window.listener_for(view, move |this, _: &ClickEvent, _, cx| {
                    if this.focused_volume_id.as_deref() != Some(scan_id_focus.as_str()) {
                        this.focused_volume_id = Some(scan_id_focus.clone());
                        cx.notify();
                    }
                }))
                .index(i);
                if known {
                    band = band.meter(frac);
                }
                if vol.supported {
                    let toggle = window.listener_for(view, move |this, _: &bool, _, cx| {
                        cx.stop_propagation();
                        if !this.selected_volumes.remove(&scan_id_chk) {
                            this.selected_volumes.insert(scan_id_chk.clone());
                        }
                        if this.focused_volume_id.as_deref() != Some(scan_id_chk.as_str()) {
                            this.focused_volume_id = Some(scan_id_chk.clone());
                        }
                        cx.notify();
                    });
                    band = band.trailing(
                        EfCheckbox::new(
                            SharedString::from(format!("stor-dock-chk-{}-{is_modal}", vol.scan_id)),
                            is_checked,
                        )
                        .on_change(move |checked, window, cx| toggle(&checked, window, cx)),
                    );
                }
                div()
                    .flex_none()
                    .w(px(DOCK_CHIP_W))
                    .when(!vol.supported, |d| d.opacity(UNSUPPORTED_OPACITY))
                    .child(band)
                    .into_any_element()
            })
            .collect();

        let head = h_flex()
            .w_full()
            .gap(px(12.))
            .child(ef_text(
                EfText::LabelCjk,
                tf(
                    lang,
                    "存储卷阵列 · 单击聚焦 · 勾选并行扫描",
                    "VOLUME ARRAY · CLICK TO FOCUS · CHECK FOR PARALLEL SCAN",
                ),
                ef.ink_secondary,
                cx,
            ))
            .child(div().flex_1())
            .child(ef_text(EfText::Caption, pool_summary, ef.ink_body, cx))
            .when(selected_count > 0, |row| {
                let clear = EfButton::new(
                    SharedString::from(format!("stor-clear-sel-{is_modal}")),
                    tf(lang, "清空多选", "CLEAR"),
                    ButtonKind::Text,
                )
                .size(ButtonSize::Small)
                .on_click(window.listener_for(view, |this, _: &ClickEvent, _, cx| {
                    this.selected_volumes.clear();
                    cx.notify();
                }));
                row.child(motion::enter(div().child(clear), "stor-clear-in", INSERT_FROM, 0, cx))
            });

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .gap(px(8.))
                    .child(head)
                    .child(h_flex().w_full().flex_wrap().gap(px(6.)).children(chips)),
            )
    }

    /// T1 inspector: the panel titled by the focused volume; its body swaps (Up) per volume.
    fn render_inspector(
        &self,
        focused: Option<&VolumeInfo>,
        lang: Lang,
        view: &Entity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let (drive_title, fs_tag) = match focused {
            Some(vol) => {
                let label = if vol.label.is_empty() {
                    tf(lang, "本地卷", "LOCAL VOLUME")
                } else {
                    vol.label.as_str()
                };
                let fs = if vol.file_system.is_empty() {
                    "—".to_string()
                } else {
                    vol.file_system.clone()
                };
                (format!("{} {}", vol.root, label), fs)
            }
            None => (
                tf(lang, "未检测到存储卷", "NO VOLUME DETECTED").to_string(),
                "—".to_string(),
            ),
        };
        let key = focused
            .and_then(|f| self.volumes.iter().position(|v| v.scan_id == f.scan_id))
            .unwrap_or(0) as u64;
        let body = motion::swap(
            "stor-inspector",
            key,
            SwapDir::Up,
            |k, window, cx| {
                let vol = if k == key {
                    focused
                } else {
                    Some(self.volumes.get(usize::try_from(k).ok()?)?)
                };
                Some(self.inspector_body(vol, lang, view, window, cx))
            },
            window,
            cx,
        );
        EfPanel::new().title(drive_title).code(fs_tag).child(body)
    }

    /// T1 inspector body for one volume (`None`: nothing detected): capacity numeral, segmented
    /// gauge, totals, scan queue and the CTA.
    fn inspector_body(
        &self,
        focused: Option<&VolumeInfo>,
        lang: Lang,
        view: &Entity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let (total_bytes, used_bytes, free_bytes, frac, already_open, supported) = match focused {
            Some(vol) => {
                let used = vol.total.saturating_sub(vol.free);
                (
                    vol.total,
                    used,
                    vol.free,
                    volume_used_fraction(vol.total, used),
                    self.tabs.iter().any(|t| t.scan_id == vol.scan_id),
                    vol.supported,
                )
            }
            None => (0, 0, 0, 0.0, false, false),
        };
        // A volume whose capacity cannot be read reports total 0: its values are unavailable.
        let known = focused.is_some_and(|v| v.total > 0);
        let low_space = frac >= 0.90;
        let split = |bytes: u64| {
            if known {
                split_bytes_num_unit(bytes)
            } else {
                ("—".to_string(), "")
            }
        };
        let (free_num, free_unit) = split(free_bytes);
        let (total_num, total_unit) = split(total_bytes);
        let (used_num, used_unit) = split(used_bytes);
        let pct_value_str = if known {
            format!("{:.1}", frac * 100.0)
        } else {
            "—".to_string()
        };
        let (hazard_text, hazard_tone) = if low_space {
            (tf(lang, "剩余空间不足 10%", "LOW FREE SPACE < 10%"), EfTone::Danger)
        } else if !supported && focused.is_some() {
            (tf(lang, "非 NTFS 卷暂不支持 $MFT", "NON-NTFS UNSUPPORTED"), EfTone::Notice)
        } else {
            ("40-CELL CAPACITY ARRAY", EfTone::Neutral)
        };
        let free_tone = if low_space { EfTone::Danger } else { EfTone::Neutral };
        let ScanCta {
            targets: cta_targets,
            label: cta_label,
            queue: queue_summary,
        } = self.scan_cta(focused, lang);

        let stat_cell = |stat: EfStat| div().flex_1().min_w_0().child(stat);
        v_flex()
            .gap(px(12.))
            .child(
                h_flex()
                    .w_full()
                    .items_end()
                    .child(
                        EfNumeral::new(free_num.clone())
                            .unit(free_unit)
                            .label(tf(lang, "可用空间", "AVAILABLE SPACE"))
                            .underline(true),
                    )
                    .child(div().flex_1())
                    .child(
                        EfStat::new(tf(lang, "已用占比", "USED"), pct_value_str)
                            .unit("%")
                            .tone(free_tone)
                            .glide("stor-insp-pct"),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        EfProgress::new("stor-capacity", frac, ProgressKind::Segmented(40))
                            .height(10.0)
                            .danger_at(0.9),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .child(ef_text(EfText::Label, "0%", ef.ink_secondary, cx))
                            .child(div().flex_1())
                            .child(EfChip::new("stor-capacity-state", hazard_text, ChipKind::Status).tone(hazard_tone))
                            .child(div().flex_1())
                            .child(ef_text(EfText::Label, "100%", ef.ink_secondary, cx)),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(32.))
                    .child(stat_cell(
                        EfStat::new(tf(lang, "总容量", "TOTAL"), total_num)
                            .unit(total_unit)
                            .glide("stor-insp-total"),
                    ))
                    .child(stat_cell(
                        EfStat::new(tf(lang, "已用空间", "USED"), used_num)
                            .unit(used_unit)
                            .glide("stor-insp-used"),
                    ))
                    .child(stat_cell(
                        EfStat::new(tf(lang, "可用空间", "FREE"), free_num)
                            .unit(free_unit)
                            .tone(free_tone)
                            .glide("stor-insp-free"),
                    )),
            )
            .child(EfDivider::new())
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.))
                            .child(ef_text(EfText::Body, queue_summary, ef.ink, cx).flex_1().min_w_0().truncate())
                            .when(already_open, |row| {
                                row.child(motion::enter(
                                    div().child(EfChip::new("stor-open", "OPEN", ChipKind::Status).tone(EfTone::Ok)),
                                    "stor-open-in",
                                    INSERT_FROM,
                                    0,
                                    cx,
                                ))
                            }),
                    )
                    .child(ef_text(
                        EfText::Caption,
                        tf(
                            lang,
                            "直接读取 NTFS $MFT 主文件表 · 百万文件秒级空间成像",
                            "DIRECT NTFS $MFT BULK READ · REALTIME SPATIAL TREEMAP",
                        ),
                        ef.ink_secondary,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        EfIconButton::new("stor-refresh-vols", EndfieldIcon::Refresh, IconButtonKind::Dark)
                            .disabled(self.volumes_loading)
                            .on_click(window.listener_for(view, |this, _: &ClickEvent, window, cx| {
                                this.refresh_volumes(window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        EfButton::new("stor-start-scan", cta_label, ButtonKind::Primary)
                            .size(ButtonSize::Large)
                            .disabled(cta_targets.is_empty())
                            .busy(self.starting_scan)
                            .on_click(window.listener_for(view, move |this, _: &ClickEvent, window, cx| {
                                this.start_scans(cta_targets.clone(), window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// T2: tab strip, toolbar, banners and the treemap + collapsing sector rail. `settling`: the
    /// chamber header is mid-animation, so the treemap stretches its last layout meanwhile.
    /// `(scan_err_t, toast_t)` are the presences of the banners `stor-scan-error` and `stor-toast`.
    fn render_workspace(
        &self,
        tab: &ScanTabState,
        lang: Lang,
        settling: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        (scan_err_t, toast_t): (Option<f32>, Option<f32>),
    ) -> AnyElement {
        let tabs_h = motion::expand("stor-tabs-h", !self.maximized, WEDGE_ROW_H, window, cx);
        let show_rail = self.rail_open && !self.maximized;
        let rail_t = motion::toward("stor-rail-w", show_rail, dur::PAGE, window, cx);
        let resizing = settling || (rail_t > 0.0 && rail_t < 1.0) || (tabs_h > 0.0 && tabs_h < WEDGE_ROW_H);

        let epoch = self.activation;
        let tab_strip = (tabs_h > 0.0).then(|| {
            let strip = div()
                .flex_none()
                .w_full()
                .h(px(tabs_h))
                .overflow_hidden()
                .child(self.render_tab_strip(lang, cx));
            motion::enter_staggered(strip, ("stor-ws-tabs", epoch), 0, ENTER_FROM, ENTER_BASE_MS, cx)
        });
        let toolbar = self.render_toolbar(tab, lang, cx);
        let disconnected = tab.progress.as_ref().is_some_and(|p| p.disconnected);
        let truncated = tab.progress.as_ref().is_some_and(|p| p.truncated);
        let disconnected_t = motion::leaving("stor-disconnected-presence", disconnected, dur::LEAVE, window, cx);
        let truncated_t = motion::leaving(
            "stor-truncated-presence",
            truncated && !disconnected,
            dur::LEAVE,
            window,
            cx,
        );
        let banners = self.render_banners(lang, cx, [disconnected_t, truncated_t, scan_err_t, toast_t]);
        let content = if tab.tree.is_none() && tab.is_scanning() {
            self.render_first_scan(tab, lang, window, cx)
        } else {
            self.render_treemap(tab, lang, resizing, window, cx)
        };
        // ponytail: the main-row gap lives inside the collapsing box so the rail slides out to 0;
        // a literal h_flex gap would snap 12 px when the rail mounts or unmounts.
        let rail = (rail_t > 0.0).then(|| {
            let panel = self.render_rail(tab, lang, window, cx);
            div()
                .flex_none()
                .h_full()
                .w(px((RAIL_W + RAIL_GAP) * rail_t))
                .overflow_hidden()
                .child(
                    h_flex()
                        .flex_none()
                        .h_full()
                        .w(px(RAIL_W + RAIL_GAP))
                        .pl(px(RAIL_GAP))
                        .child(panel),
                )
        });
        let main = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(div().flex_1().min_w_0().h_full().child(content))
            .children(rail);

        v_flex()
            .size_full()
            .gap(px(8.))
            .children(tab_strip)
            .child(motion::enter_staggered(toolbar, ("stor-ws-toolbar", epoch), 1, ENTER_FROM, ENTER_BASE_MS, cx))
            .children(banners)
            .child(motion::enter_staggered(main, ("stor-ws-main", epoch), 2, ENTER_FROM, ENTER_BASE_MS, cx))
            .into_any_element()
    }

    /// T2.1: one wedge tab per scanned volume plus rescan / close for the active one.
    fn render_tab_strip(&self, lang: Lang, cx: &Context<Self>) -> impl IntoElement {
        let active_ix = self
            .active_scan_id
            .as_deref()
            .and_then(|id| self.tabs.iter().position(|t| t.scan_id == id))
            .unwrap_or(0);
        let items: Vec<EfTab> = self
            .tabs
            .iter()
            .map(|tab| {
                let name = if tab.label.is_empty() {
                    tab.letter.clone()
                } else {
                    format!("{} {}", tab.letter, tab.label)
                };
                EfTab::new(name)
                    .icon(EndfieldIcon::HardDrive)
                    .badge(tab_badge_text(tab))
            })
            .collect();
        let tab_ids: Vec<String> = self.tabs.iter().map(|t| t.scan_id.clone()).collect();
        let select = cx.listener(move |this, ix: &usize, window, cx| {
            if let Some(id) = tab_ids.get(*ix) {
                this.select_tab(id.clone(), window, cx);
            }
        });
        let rescan_id = self.active_scan_id.clone();
        let close_id = self.active_scan_id.clone();
        h_flex()
            .w_full()
            .gap(px(8.))
            .items_end()
            .child(
                div().flex_1().min_w_0().child(
                    EfTabs::new("stor-tabs", TabsKind::Wedge, items, active_ix)
                        .on_select(move |ix, window, cx| select(&ix, window, cx)),
                ),
            )
            .child(
                EfIconButton::new("stor-rescan", EndfieldIcon::Refresh, IconButtonKind::Dark)
                    .tooltip(tf(lang, "重新扫描", "RESCAN"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if let Some(id) = rescan_id.clone() {
                            this.rescan_tab(id, window, cx);
                        }
                    })),
            )
            .child(
                EfIconButton::new("stor-close-tab", EndfieldIcon::Close, IconButtonKind::Dark)
                    .tooltip(tf(lang, "关闭标签", "CLOSE TAB"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if let Some(id) = close_id.clone() {
                            this.close_tab(&id, window, cx);
                        }
                    })),
            )
    }

    /// T2.2: up, crumbs, scan state, metric / color / detail controls, pause, rail and maximize.
    fn render_toolbar(&self, tab: &ScanTabState, lang: Lang, cx: &Context<Self>) -> Div {
        let ef = Ef::of(cx);
        let cur_path = tab.current_path_display();
        let can_up = tab.focus_path.is_some();
        let crumbs = split_breadcrumbs(&tab.root, &cur_path);
        let last = crumbs.len().saturating_sub(1);
        let mut crumb_els: Vec<AnyElement> = Vec::with_capacity(crumbs.len() * 2);
        for (ix, (label, full)) in crumbs.into_iter().enumerate() {
            if ix > 0 {
                crumb_els.push(crumb_separator(ef.ink_muted).into_any_element());
            }
            if ix == last {
                crumb_els.push(ef_text(EfText::ButtonSm, label, ef.ink, cx).into_any_element());
            } else {
                crumb_els.push(
                    EfButton::new(("stor-crumb", ix), label, ButtonKind::Text)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.jump_to_path(full.clone(), window, cx);
                        }))
                        .into_any_element(),
                );
            }
        }

        let progress = tab.progress.as_ref().map(|p| {
            let secs = (p.elapsed_ms as f64 / 1000.0).max(0.05);
            let rate = (p.files_seen as f64 / secs) as u64;
            let (state_tag, state_tone) = match p.status.as_str() {
                "scanning" => (tf(lang, "扫描中", "SCANNING"), EfTone::Notice),
                "done" => (tf(lang, "完成", "READY"), EfTone::Ok),
                "cancelled" => (tf(lang, "已中止", "CANCELLED"), EfTone::Neutral),
                _ => (tf(lang, "错误", "ERROR"), EfTone::Danger),
            };
            h_flex()
                .gap(px(8.))
                .child(EfChip::new("stor-scan-state", state_tag, ChipKind::Status).tone(state_tone))
                .child(ef_text(
                    EfText::Counter,
                    format!(
                        "{} {} · {}/s · {:.1}s",
                        format_count(p.files_seen),
                        tf(lang, "文件", "files"),
                        format_count(rate),
                        secs
                    ),
                    ef.ink_body,
                    cx,
                ))
                .when(p.skipped > 0, |row| {
                    row.child(motion::enter(
                        div().child(EfChip::new(
                            "stor-scan-skip",
                            tf_string(
                                lang,
                                format!("跳过 {}", p.skipped),
                                format!("SKIP {}", p.skipped),
                            ),
                            ChipKind::Code,
                        )),
                        "stor-skip-in",
                        INSERT_FROM,
                        0,
                        cx,
                    ))
                })
        });

        let metric_ix = usize::from(self.metric == SizeMetric::Logical);
        let color_ix = match self.color_mode {
            ColorMode::Group => 0,
            ColorMode::FileType => 1,
            ColorMode::Cushion => 2,
        };
        let on_metric = cx.listener(|this, ix: &usize, _, cx| {
            let next = if *ix == 1 {
                SizeMetric::Logical
            } else {
                SizeMetric::Alloc
            };
            if this.metric != next {
                this.metric = next;
                this.rebuild_side_rows(cx);
                cx.notify();
            }
        });
        let on_color = cx.listener(|this, ix: &usize, _, cx| {
            let next = match *ix {
                1 => ColorMode::FileType,
                2 => ColorMode::Cushion,
                _ => ColorMode::Group,
            };
            if this.color_mode != next {
                this.color_mode = next;
                this.rebuild_side_rows(cx);
                cx.notify();
            }
        });
        let on_lod_change = cx.listener(|this, value: &f32, _, cx| {
            let next = lod_from_slider(*value);
            if next != this.lod {
                this.lod = next;
                cx.notify();
            }
        });
        let on_lod_commit = cx.listener(|this, value: &f32, window, cx| {
            this.lod = lod_from_slider(*value);
            this.pull_active_tree(window, cx, false);
            cx.notify();
        });

        h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(8.))
            .child(
                EfIconButton::new("stor-up", EndfieldIcon::ChevronLeft, IconButtonKind::Dark)
                    .tooltip(tf(lang, "返回上级", "UP"))
                    .disabled(!can_up)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.navigate_up(window, cx);
                    })),
            )
            .child(h_flex().min_w_0().gap(px(4.)).children(crumb_els))
            .children(progress)
            .child(div().flex_1())
            .child(
                EfSegmented::new(
                    "stor-metric-seg",
                    vec![
                        SharedString::from(tf(lang, "占用空间", "ALLOC")),
                        SharedString::from(tf(lang, "逻辑大小", "LOGICAL")),
                    ],
                    metric_ix,
                )
                .on_change(move |ix, window, cx| on_metric(&ix, window, cx)),
            )
            .child(
                EfSegmented::new(
                    "stor-color-seg",
                    vec![
                        SharedString::from(tf(lang, "按分区", "GROUP")),
                        SharedString::from(tf(lang, "按类型", "TYPE")),
                        SharedString::from(tf(lang, "矿物暖色", "MINERAL")),
                    ],
                    color_ix,
                )
                .on_change(move |ix, window, cx| on_color(&ix, window, cx)),
            )
            .child(ef_text(EfText::LabelCjk, tf(lang, "细节密度", "DETAIL"), ef.ink_secondary, cx))
            .child(
                EfIconButton::new("stor-lod-minus", EndfieldIcon::Minus, IconButtonKind::Dark)
                    .disabled(self.lod <= LOD_MIN)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.set_lod(this.lod.saturating_sub(1), window, cx);
                    })),
            )
            .child(
                EfSlider::new("stor-lod", f32::from(self.lod), f32::from(LOD_MIN), f32::from(LOD_MAX))
                    .step(1.0)
                    .width(120.0)
                    .on_change(move |value, window, cx| on_lod_change(&value, window, cx))
                    .on_commit(move |value, window, cx| on_lod_commit(&value, window, cx)),
            )
            .child(
                EfIconButton::new("stor-lod-plus", EndfieldIcon::Plus, IconButtonKind::Dark)
                    .disabled(self.lod >= LOD_MAX)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.set_lod(this.lod.saturating_add(1), window, cx);
                    })),
            )
            .child(EfReadout::new(lod_floor_label(self.lod, lang)))
            .child(
                EfChip::new(
                    "stor-pause",
                    if self.pause_refresh {
                        tf(lang, "已暂停", "PAUSED")
                    } else {
                        tf(lang, "暂停刷新", "PAUSE")
                    },
                    ChipKind::Filter,
                )
                .selected(self.pause_refresh)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.pause_refresh = !this.pause_refresh;
                    if !this.pause_refresh {
                        this.pull_active_tree(window, cx, true);
                    }
                    cx.notify();
                })),
            )
            .when(!self.maximized, |row| {
                row.child(
                    EfIconButton::new(
                        "stor-rail",
                        if self.rail_open {
                            EndfieldIcon::ChevronRight
                        } else {
                            EndfieldIcon::ChevronLeft
                        },
                        IconButtonKind::Dark,
                    )
                    .tooltip(if self.rail_open {
                        tf(lang, "收起侧栏", "HIDE RAIL")
                    } else {
                        tf(lang, "展开侧栏", "SHOW RAIL")
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.rail_open = !this.rail_open;
                        cx.notify();
                    })),
                )
            })
            .child(
                EfIconButton::new(
                    "stor-max",
                    EndfieldIcon::ExternalLink,
                    if self.maximized {
                        IconButtonKind::On
                    } else {
                        IconButtonKind::Dark
                    },
                )
                .tooltip(if self.maximized {
                    tf(lang, "还原 (Esc)", "RESTORE")
                } else {
                    tf(lang, "放大 (F)", "MAXIMIZE")
                })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.maximized = !this.maximized;
                    this.context_menu.set(None);
                    cx.notify();
                })),
            )
    }

    /// T2.3: disconnected / truncated / scan-error banners and the dismissible status toast, each
    /// drawn while its presence (in that order) is `Some`.
    fn render_banners(
        &self,
        lang: Lang,
        cx: &Context<Self>,
        [disconnected_t, truncated_t, scan_err_t, toast_t]: [Option<f32>; 4],
    ) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        if let Some(t) = disconnected_t {
            out.push(
                EfHazardBanner::new(
                    "stor-disconnected",
                    tf(lang, "磁盘已断开连接", "VOLUME DISCONNECTED"),
                )
                .tone(EfTone::Danger)
                .desc(tf(
                    lang,
                    "连续 I/O 错误已中止本次扫描，保留已采集的部分拓扑。",
                    "Sustained I/O errors stopped the scan; partial topography kept.",
                ))
                .presence(t)
                .collapse(true)
                .into_any_element(),
            );
        }
        if let Some(t) = truncated_t {
            out.push(
                EfHazardBanner::new(
                    "stor-truncated",
                    tf(lang, "已达节点上限（部分折叠）", "NODE CAP REACHED (TRUNCATED)"),
                )
                .tone(EfTone::Notice)
                .desc(tf(
                    lang,
                    "卷内条目极多，可双击目录逐层下钻查看完整细节。",
                    "Volume exceeded node ceiling; double-click directories to inspect deeper.",
                ))
                .presence(t)
                .collapse(true)
                .into_any_element(),
            );
        }
        if let Some((t, err)) = scan_err_t.zip(self.scan_err_shown.get().cloned()) {
            out.push(
                EfHazardBanner::new("stor-scan-error", tf(lang, "扫描错误", "SCAN ERROR"))
                    .tone(EfTone::Danger)
                    .desc(err)
                    .presence(t)
                    .collapse(true)
                    .into_any_element(),
            );
        }
        if let Some((t, msg)) = toast_t.zip(self.status_toast.get().cloned()) {
            // Keyed by message number: a new message replays the banner entrance.
            out.push(
                div()
                    .id(("stor-toast-at", self.toast_seq))
                    .child(
                        EfHazardBanner::new("stor-toast", msg)
                            .presence(t)
                            .collapse(true)
                            .on_dismiss(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.status_toast.set(None);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// T2b: first scan of a volume, before any tree snapshot exists.
    fn render_first_scan(
        &self,
        tab: &ScanTabState,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let scan_id_cancel = tab.scan_id.clone();
        // Before the first progress event the values are missing ("—"); the fraction also needs
        // the volume's used bytes.
        let (alloc_num, alloc_unit, files_text, rate_text, pct_frac) = match tab.progress.as_ref() {
            Some(p) => {
                let secs = (p.elapsed_ms as f64 / 1000.0).max(0.05);
                let rate = (p.files_seen as f64 / secs) as u64;
                let (alloc_val, alloc_ix) = bytes_in_unit(p.bytes_alloc);
                let alloc_val = glide_shown(("stor-fs-alloc", alloc_ix), alloc_val, window, cx);
                let files_k = glide_shown("stor-fs-files", p.files_seen as f64 / 1000.0, window, cx);
                let frac = (tab.used_bytes > 0)
                    .then(|| (p.bytes_alloc as f64 / tab.used_bytes as f64).clamp(0.03, 0.99) as f32);
                (
                    unit_num_text(alloc_val, alloc_ix),
                    BYTE_UNITS[alloc_ix],
                    format_count((files_k * 1000.0).round() as u64),
                    format!("{}/s · {secs:.1}s", format_count(rate)),
                    frac,
                )
            }
            None => ("—".to_string(), "", "—".to_string(), "—".to_string(), None),
        };
        let readout = match pct_frac {
            Some(frac) => format!(
                "SCANNING {:.0}%",
                glide_shown("stor-fs-pct", f64::from(frac) * 100.0, window, cx)
            ),
            None => "SCANNING —".to_string(),
        };
        let title = format!(
            "{} {}",
            tab.root,
            if tab.label.is_empty() {
                tf(lang, "正在读取 $MFT…", "READING $MFT…")
            } else {
                tab.label.as_str()
            }
        );
        let column = v_flex()
            .w(px(INSPECTOR_W))
            .gap(px(12.))
            .items_start()
            .child(EfMicroTag::new("NTFS $MFT"))
            .child(ef_text(EfText::ModuleTitle, title, ef.ink, cx))
            .child(ef_text(
                EfText::Caption,
                tf(
                    lang,
                    "实时枚举主文件表 · 正在构建空间地形",
                    "STREAMING $MFT RECORDS · BUILDING TOPOGRAPHY",
                ),
                ef.ink_secondary,
                cx,
            ))
            .child(
                EfNumeral::new(alloc_num)
                    .unit(alloc_unit)
                    .label(tf(lang, "已索引空间", "INDEXED ALLOCATION")),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .items_baseline()
                    .child(ef_text(
                        EfText::StatValue,
                        format!("{files_text} {}", tf(lang, "文件", "FILES")),
                        ef.ink,
                        cx,
                    ))
                    .child(ef_text(EfText::Counter, rate_text, ef.ink_secondary, cx)),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(
                        EfProgress::new("stor-scan-cells", pct_frac.unwrap_or(0.0), ProgressKind::Segmented(40))
                            .height(10.0),
                    ))
                    .child(EfReadout::new(readout)),
            )
            .child(
                EfButton::new(
                    "stor-cancel-live-scan",
                    tf(lang, "中止扫描", "CANCEL SCAN"),
                    ButtonKind::Danger,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.close_tab(&scan_id_cancel, window, cx);
                })),
            );
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(motion::enter(
                column,
                SharedString::from(format!("stor-first-scan-{}", tab.scan_id)),
                ENTER_FROM,
                0,
                cx,
            ))
            .into_any_element()
    }

    /// T2a: cached squarified treemap surface with hover tooltip, scan strip and live pill.
    /// `resizing`: the surface is animating its size, so the last layout is stretched meanwhile.
    fn render_treemap(
        &self,
        tab: &ScanTabState,
        lang: Lang,
        resizing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();
        let tree_opt = tab.tree.clone();
        let metric = self.metric;
        let color_mode = self.color_mode;
        let expanded_dir = tab.expanded_dir;
        let hovered_node = self.hovered_node;
        let hovered_rect_key = self
            .hovered_rect
            .as_ref()
            .map(|r| (r.node_id, r.kind, r.x.to_bits(), r.y.to_bits()));
        let selected_node = tab.selected_node;
        let cache = self.layout_cache.clone();
        let is_scanning = tab.is_scanning();
        let pending_bytes = tab.pending_bytes();
        // Quantize pending remainder into ~2% buckets so layout stays steady while streaming.
        let pending_bucket = if pending_bytes == 0 {
            0
        } else {
            let step = (tab.used_bytes / 50).max(1);
            pending_bytes / step + 1
        };
        // The fraction needs a progress event and the volume's used bytes; without them it is "—".
        let scan_pct_frac = tab
            .progress
            .as_ref()
            .filter(|_| tab.used_bytes > 0)
            .map(|p| (p.bytes_alloc as f64 / tab.used_bytes as f64).clamp(0.05, 0.99) as f32);
        // Glided in percent: the telemetry glide settles within 0.35 of its unit.
        let strip_frac = scan_pct_frac.filter(|_| is_scanning).map(|frac| {
            (motion::glide(
                SharedString::from(format!("stor-scan-strip-{}", tab.scan_id)),
                frac * 100.0,
                window,
                cx,
            ) / 100.0)
                .clamp(0.0, 1.0)
        });
        let pill_files = tab.progress.as_ref().map_or_else(
            || "—".to_string(),
            |p| format!("{} {}", format_count(p.files_seen), tf(lang, "文件", "FILES")),
        );
        let pill_indexed = match (tab.progress.as_ref(), scan_pct_frac) {
            (Some(p), Some(frac)) => format!("{} · {:.0}%", format_bytes(p.bytes_alloc), frac * 100.0),
            (Some(p), None) => format!("{} · —", format_bytes(p.bytes_alloc)),
            (None, _) => "—".to_string(),
        };
        let tiles = TileSpec {
            tree_seq: tab.tree_seq,
            metric,
            color_mode,
            is_dark: ef.dark,
            expanded_dir,
            pending_bucket,
        };

        let empty_msg: SharedString = if is_scanning {
            tf(
                lang,
                "正在读取 $MFT 构建空间拓扑…",
                "READING $MFT & BUILDING TOPOGRAPHY…",
            )
            .into()
        } else {
            tf(lang, "当前目录为空或无可见项目", "DIRECTORY IS EMPTY").into()
        };

        let sel_secs = motion::clock(
            "stor-sel-marks",
            selected_node.map_or(0, |id| u64::from(id) + 1),
            dur::SELECT,
            window,
            cx,
        );
        let sel_outset = 12.0
            - 8.0 * motion::seg(
                sel_secs,
                0.0,
                dur::SELECT as f32 / 1000.0,
                CubicBezier::DECELERATE,
            );
        let hover_epoch = self.hovered_rect.as_ref().map_or(0, |r| {
            ((u64::from(r.node_id) << 32) | u64::from(r.x.to_bits() ^ r.y.to_bits()))
                .wrapping_add(1)
        });
        let hover_t = motion::seg(
            motion::clock("stor-hover", hover_epoch, dur::HOVER_COLOR, window, cx),
            0.0,
            dur::HOVER_COLOR as f32 / 1000.0,
            CubicBezier::STANDARD,
        );
        let zoom = self.zoom.as_ref().map(|z| {
            let secs = z.started.elapsed().as_secs_f32();
            window.request_animation_frame();
            (z.dir, z.anchor, Rc::clone(&z.ghosts), z.ghost_size, secs)
        });
        let morph = if zoom.is_none() {
            self.morph.as_ref().map(|m| {
                let secs = m.started.elapsed().as_secs_f32();
                if secs < 0.30 + 0.564 + 0.05 {
                    window.request_animation_frame();
                }
                (Rc::clone(&m.from), Rc::clone(&m.appear_at), secs)
            })
        } else {
            None
        };

        // Snapshot hover tooltip info if pointer is over a tile, no zoom is running and no context menu is open.
        let tooltip_info: Option<(TreemapRect, f32, f32, u64)> =
            if zoom.is_none() && !self.context_menu.shown() {
                if let (Some(rect), Some(pos)) = (self.hovered_rect.as_ref(), self.hover_pos) {
                    let c = self.layout_cache.borrow();
                    let bw: f32 = c.last_bounds.size.width.into();
                    let bh: f32 = c.last_bounds.size.height.into();
                    let tip_w = TOOLTIP_W;
                    let tip_h = 84.0_f32;
                    let px_x: f32 = pos.x.into();
                    let px_y: f32 = pos.y.into();
                    let tx = if px_x + 16.0 + tip_w <= bw - 8.0 {
                        px_x + 16.0
                    } else {
                        (px_x - tip_w - 14.0).max(8.0)
                    };
                    let ty = if px_y + 18.0 + tip_h <= bh - 8.0 {
                        px_y + 18.0
                    } else {
                        (px_y - tip_h - 12.0).max(8.0)
                    };
                    Some((rect.clone(), tx, ty, c.root_total_bytes.max(1)))
                } else {
                    None
                }
            } else {
                None
            };

        div()
            .id("stor-treemap-surface")
            .size_full()
            .relative()
            .bg(ef.band)
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .on_mouse_move(cx.listener(Self::on_treemap_mouse_move))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered
                    && (this.hovered_node.is_some()
                        || this.hovered_rect.is_some()
                        || this.hover_pos.is_some())
                {
                    this.hovered_node = None;
                    this.hovered_rect = None;
                    this.hover_pos = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_treemap_left_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_treemap_right_down))
            .child({
                let view_entity = cx.entity().clone();
                canvas(
                    move |bounds, _window, cx| {
                        let w_f: f32 = bounds.size.width.into();
                        let h_f: f32 = bounds.size.height.into();
                        let mut c = cache.borrow_mut();
                        c.last_bounds = bounds;
                        if w_f > 4.0 && h_f > 4.0 {
                            let desired_key = LayoutKey {
                                tiles: tiles.clone(),
                                width_px: w_f.round() as u32,
                                height_px: h_f.round() as u32,
                            };
                            // While the surface animates its size the shown tiles are stretched;
                            // the layout for the final size runs once it settles.
                            let stretch = resizing && c.key.as_ref().is_some_and(|k| k.tiles == tiles);
                            if !stretch
                                && c.key.as_ref() != Some(&desired_key)
                                && c.in_flight_key.as_ref() != Some(&desired_key)
                            {
                                if let Some(ref tv) = tree_opt {
                                    // Keep previous rects visible until background layout finishes (0 flicker, 0 UI thread block!)
                                    c.in_flight_key = Some(desired_key.clone());
                                    let tv_bg = Arc::clone(tv);
                                    let bg_key = desired_key;
                                    let opts = LayoutOpts {
                                        metric,
                                        color_mode,
                                        ef,
                                        expanded_dir,
                                        pending_bytes,
                                        lang,
                                    };
                                    let view_weak = view_entity.downgrade();
                                    c.task = Some(cx.spawn(async move |cx| {
                                        let (root_bytes, rects) = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let root_total = tv_bg
                                                    .nodes
                                                    .first()
                                                    .map(|r| node_size(r, metric))
                                                    .unwrap_or(0);
                                                let mut out = Vec::with_capacity(
                                                    tv_bg.nodes.len().min(512),
                                                );
                                                compute_squarified_layout(&tv_bg, w_f, h_f, opts, &mut out);
                                                (root_total, out)
                                            })
                                            .await;
                                        let _ = view_weak.update(cx, |view, cx| {
                                            let allow_morph = motion::motion_on(cx)
                                                && view.pending_drill.is_none()
                                                && view.pending_zoom.is_none()
                                                && view.zoom.is_none();
                                            let mut c = view.layout_cache.borrow_mut();
                                            if c.in_flight_key.as_ref() == Some(&bg_key) {
                                                let next_morph = if allow_morph && !rects.is_empty() {
                                                    Some(build_layout_morph(
                                                        &c.rects,
                                                        c.size,
                                                        &rects,
                                                        (w_f, h_f),
                                                    ))
                                                } else {
                                                    None
                                                };
                                                c.root_total_bytes = root_bytes;
                                                c.rects = rects;
                                                c.size = (w_f, h_f);
                                                c.key = Some(bg_key);
                                                c.in_flight_key = None;
                                                drop(c);
                                                view.morph = next_morph;
                                                cx.notify();
                                            }
                                        });
                                    }));
                                } else {
                                    c.rects.clear();
                                    c.root_total_bytes = 0;
                                    c.size = (w_f, h_f);
                                    c.key = Some(desired_key);
                                    c.in_flight_key = None;
                                    c.task = None;
                                }
                            }
                        }
                        cache.clone()
                    },
                    move |bounds, cache, window, cx| {
                        let ox: f32 = bounds.origin.x.into();
                        let oy: f32 = bounds.origin.y.into();
                        let w: f32 = bounds.size.width.into();
                        let h: f32 = bounds.size.height.into();
                        if !w.is_finite() || !h.is_finite() || w <= 4.0 || h <= 4.0 {
                            return;
                        }

                        let c = cache.borrow();
                        // Rects laid out for another size (mid-resize) are stretched to the canvas.
                        let (sx, sy) = match c.size {
                            (lw, lh) if lw > 0.0 && lh > 0.0 => (w / lw, h / lh),
                            _ => (1.0, 1.0),
                        };
                        let (lw, lh) = match c.size {
                            (cw, ch) if cw > 0.0 && ch > 0.0 => (cw, ch),
                            _ => (w, h),
                        };
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            // Endfield survey frame: corner brackets, 5%/25% top & left rulers, bottom-right tri-strip.
                            let lx = ox + LAYOUT_PAD_LT * sx;
                            let ly = oy + LAYOUT_PAD_LT * sy;
                            let lw_px = (lw - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(0.0) * sx;
                            let lh_px = (lh - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(0.0) * sy;
                            let frame_bounds =
                                Bounds::new(point(px(lx), px(ly)), size(px(lw_px), px(lh_px)));
                            shape::paint_corner_marks(
                                window,
                                frame_bounds,
                                10.0,
                                1.5,
                                3.0,
                                ef.ring_line,
                            );
                            shape::paint_ticks(
                                window,
                                Bounds::new(point(px(lx), px(ly - 5.0)), size(px(lw_px), px(4.0))),
                                21,
                                ef.tick,
                            );
                            shape::paint_ticks(
                                window,
                                Bounds::new(point(px(lx), px(ly - 8.0)), size(px(lw_px), px(7.0))),
                                5,
                                ef.ring_line,
                            );
                            if lh_px >= 1.0 {
                                for i in 0..=20usize {
                                    let ty = ly + lh_px * i as f32 / 20.0;
                                    let (tx, len, color) = if i.is_multiple_of(5) {
                                        (lx - 8.0, 7.0, ef.ring_line)
                                    } else {
                                        (lx - 5.0, 4.0, ef.tick)
                                    };
                                    window.paint_quad(fill(
                                        Bounds::new(point(px(tx), px(ty)), size(px(len), px(1.0))),
                                        color,
                                    ));
                                }
                            }
                            shape::paint_tri_strip(
                                window,
                                Bounds::new(
                                    point(px(lx + lw_px - 24.0), px(ly + lh_px + 3.0)),
                                    size(px(24.0), px(3.0)),
                                ),
                                ef,
                            );

                            let mut painter = TilePainter {
                                fonts: &fonts,
                                ef,
                                labels_painted: 0,
                            };

                            if let Some((dir, anchor, ghosts, ghost_size, secs)) = zoom {
                                let l_new = [
                                    LAYOUT_PAD_LT,
                                    LAYOUT_PAD_LT,
                                    (lw - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(1.0),
                                    (lh - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(1.0),
                                ];
                                let (gw, gh) = match ghost_size {
                                    (gw, gh) if gw > 0.0 && gh > 0.0 => (gw, gh),
                                    _ => (lw, lh),
                                };
                                let l_old = [
                                    LAYOUT_PAD_LT,
                                    LAYOUT_PAD_LT,
                                    (gw - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(1.0),
                                    (gh - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(1.0),
                                ];
                                let e = motion::seg(secs, 0.0, 0.38, CubicBezier::DECELERATE);
                                let draw_labels = motion::flick(secs, 0.30, 2) >= 1.0;
                                let to_screen = |r: [f32; 4]| {
                                    Bounds::new(
                                        point(px(ox + r[0] * sx), px(oy + r[1] * sy)),
                                        size(px(r[2] * sx), px(r[3] * sy)),
                                    )
                                };
                                let on_canvas = |b: Bounds<Pixels>| {
                                    let bx: f32 = b.origin.x.into();
                                    let by: f32 = b.origin.y.into();
                                    let bw: f32 = b.size.width.into();
                                    let bh: f32 = b.size.height.into();
                                    bw >= 0.5
                                        && bh >= 0.5
                                        && bx + bw > ox
                                        && bx < ox + w
                                        && by + bh > oy
                                        && by < oy + h
                                };

                                if dir > 0.0 {
                                    let v = lerp4(l_old, anchor, e);
                                    let a_old = 1.0 - motion::seg(secs, 0.10, 0.32, CubicBezier::STANDARD);
                                    if a_old > 0.002 {
                                        for g in ghosts.iter() {
                                            let gb = to_screen(map([g.x, g.y, g.w, g.h], v, l_new));
                                            if !on_canvas(gb) {
                                                continue;
                                            }
                                            window.paint_quad(fill(gb, g.color.alpha(g.color.a * a_old)));
                                            if g.hatch {
                                                shape::paint_hatch(
                                                    window,
                                                    gb,
                                                    ef.chart_grid.alpha(ef.chart_grid.a * a_old),
                                                );
                                            }
                                        }
                                    }
                                    let r_box = map(anchor, v, l_new);
                                    let a_new = motion::seg(secs, 0.0, 0.20, CubicBezier::STANDARD);
                                    if a_new > 0.002 {
                                        if let Some(mask) = clip_bounds(to_screen(r_box), bounds) {
                                            window.with_content_mask(
                                                Some(ContentMask { bounds: mask }),
                                                |window| {
                                                    for rect in &c.rects {
                                                        let tb = to_screen(map(
                                                            [rect.x, rect.y, rect.w, rect.h],
                                                            l_new,
                                                            r_box,
                                                        ));
                                                        if !on_canvas(tb) {
                                                            continue;
                                                        }
                                                        painter.paint_tile(
                                                            window,
                                                            cx,
                                                            rect,
                                                            tb,
                                                            a_new,
                                                            draw_labels,
                                                        );
                                                    }
                                                },
                                            );
                                        }
                                    }
                                } else {
                                    let v = lerp4(anchor, l_new, e);
                                    for rect in &c.rects {
                                        let tb = to_screen(map([rect.x, rect.y, rect.w, rect.h], v, l_new));
                                        if !on_canvas(tb) {
                                            continue;
                                        }
                                        painter.paint_tile(window, cx, rect, tb, 1.0, draw_labels);
                                    }
                                    let r_box = map(anchor, v, l_new);
                                    let a_old = 1.0 - motion::seg(secs, 0.06, 0.30, CubicBezier::STANDARD);
                                    if a_old > 0.002 {
                                        if let Some(mask) = clip_bounds(to_screen(r_box), bounds) {
                                            window.with_content_mask(
                                                Some(ContentMask { bounds: mask }),
                                                |window| {
                                                    for g in ghosts.iter() {
                                                        let gb = to_screen(map(
                                                            [g.x, g.y, g.w, g.h],
                                                            l_old,
                                                            r_box,
                                                        ));
                                                        if !on_canvas(gb) {
                                                            continue;
                                                        }
                                                        window.paint_quad(fill(
                                                            gb,
                                                            g.color.alpha(g.color.a * a_old),
                                                        ));
                                                        if g.hatch {
                                                            shape::paint_hatch(
                                                                window,
                                                                gb,
                                                                ef.chart_grid
                                                                    .alpha(ef.chart_grid.a * a_old),
                                                            );
                                                        }
                                                    }
                                                },
                                            );
                                        }
                                    }
                                }
                            } else {
                                if c.rects.is_empty() {
                                    let shaped = shape_ef_text(
                                        window,
                                        &fonts,
                                        EfText::Caption,
                                        empty_msg.clone(),
                                        ef.on_dark_secondary,
                                    );
                                    let tw: f32 = shaped.width.into();
                                    let lh_txt = ef_line_height(EfText::Caption);
                                    let _ = shaped.paint(
                                        point(
                                            px(ox + ((w - tw) * 0.5).max(8.0)),
                                            px(oy + (h - lh_txt) * 0.5),
                                        ),
                                        px(lh_txt),
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                }

                                let active_morph = morph.as_ref().filter(|(from, appear_at, _)| {
                                    from.len() == c.rects.len() && appear_at.len() == c.rects.len()
                                });
                                let morph_t = active_morph.map_or(1.0, |(_, _, secs)| {
                                    motion::seg(*secs, 0.0, 0.30, CubicBezier::DECELERATE)
                                });
                                let mut hovered_box: Option<Bounds<Pixels>> = None;
                                let mut selected_box: Option<Bounds<Pixels>> = None;

                                for (i, rect) in c.rects.iter().enumerate() {
                                    let [lx_r, ly_r, lw_r, lh_r] =
                                        if let Some((from, appear_at, secs)) = active_morph {
                                            if let Some(old_pos) = from[i] {
                                                lerp4(
                                                    old_pos,
                                                    [rect.x, rect.y, rect.w, rect.h],
                                                    morph_t,
                                                )
                                            } else {
                                                let on = motion::flick(*secs, appear_at[i], 2);
                                                if on < 1.0 {
                                                    continue;
                                                }
                                                [rect.x, rect.y, rect.w, rect.h]
                                            }
                                        } else {
                                            [rect.x, rect.y, rect.w, rect.h]
                                        };
                                    let tile_bounds = Bounds::new(
                                        point(px(ox + lx_r * sx), px(oy + ly_r * sy)),
                                        size(px(lw_r * sx), px(lh_r * sy)),
                                    );
                                    painter.paint_tile(window, cx, rect, tile_bounds, 1.0, true);

                                    let rect_key = Some((
                                        rect.node_id,
                                        rect.kind,
                                        rect.x.to_bits(),
                                        rect.y.to_bits(),
                                    ));
                                    if matches!(rect.kind, TileKind::Pending | TileKind::Rest) {
                                        if hovered_rect_key == rect_key {
                                            hovered_box = Some(tile_bounds);
                                        }
                                    } else {
                                        if hovered_node == Some(rect.node_id)
                                            && hovered_rect_key == rect_key
                                        {
                                            hovered_box = Some(tile_bounds);
                                        }
                                        if selected_node == Some(rect.node_id) {
                                            selected_box = Some(tile_bounds);
                                        }
                                    }
                                }

                                if let Some(sb) = selected_box {
                                    paint_rect_outline(window, sb, 1.0, ef.yellow_line);
                                    shape::paint_corner_marks(
                                        window,
                                        sb,
                                        8.0,
                                        1.5,
                                        sel_outset,
                                        ef.yellow_line,
                                    );
                                }
                                if let Some(hb) = hovered_box {
                                    window.paint_quad(fill(hb, ef.on_dark.alpha(0.08 * hover_t)));
                                    paint_rect_outline(
                                        window,
                                        hb,
                                        1.0,
                                        ef.on_dark.alpha(hover_t.max(0.35)),
                                    );
                                }
                            }
                            if let Some(frac) = strip_frac {
                                window.paint_quad(fill(
                                    Bounds::new(point(px(ox), px(oy)), size(px(w * frac), px(2.0))),
                                    ef.yellow_bar,
                                ));
                            }
                        });
                    },
                )
                .size_full()
            })
            .when_some(tooltip_info, |surface, (rect, tx, ty, root_total)| {
                let pct = (rect.size_bytes as f64 / root_total as f64 * 100.0).clamp(0.0, 100.0);
                let hint = match rect.kind {
                    TileKind::Rest => tf(
                        lang,
                        "单击放大所属目录，或调低细节密度查看",
                        "Click to zoom into folder, or lower Detail",
                    ),
                    TileKind::Dir => tf(
                        lang,
                        "双击进入 · 单击展开 · 右键菜单",
                        "Double-click to open · Right-click for menu",
                    ),
                    TileKind::Agg => tf(
                        lang,
                        "已合并的小项目 · 右键重新扫描",
                        "Aggregated small items · Right-click for menu",
                    ),
                    _ => tf(
                        lang,
                        "双击在资源管理器中显示 · 右键菜单",
                        "Double-click to reveal · Right-click for menu",
                    ),
                };
                let mut detail = format!("{} · {pct:.1}%", rect.size_text);
                if rect.kind != TileKind::File && rect.kind != TileKind::Rest && rect.file_count > 0 {
                    detail.push_str(&format!(
                        " · {} {}",
                        format_count(u64::from(rect.file_count)),
                        tf(lang, "文件", "files")
                    ));
                }
                surface.child(
                    div()
                        .absolute()
                        .left(px(tx))
                        .top(px(ty))
                        .w(px(TOOLTIP_W))
                        .child(EfTooltip::new(rect.label).detail(detail).hint(hint)),
                )
            })
            .when(is_scanning, |surface| {
                surface.child(
                    h_flex()
                        .absolute()
                        .left(px(12.))
                        .bottom(px(12.))
                        .gap(px(6.))
                        .child(EfTagPair::new("$MFT LIVE", pill_files))
                        .child(EfTagPair::new(tf(lang, "已索引", "INDEXED"), pill_indexed)),
                )
            })
            .into_any_element()
    }

    /// T2c: sector inspector rail (selection summary, side list, skipped drawer).
    fn render_rail(
        &self,
        tab: &ScanTabState,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let view = cx.entity();
        // G3: the summary swaps per selection within one tree focus; hovering another tile updates
        // the current generation in place (inspection priority: hovered > selected > focus root).
        let focus_ctx = tab.tree.as_ref().map_or(0, |tv| {
            let mut h = DefaultHasher::new();
            tab.scan_id.hash(&mut h);
            tv.focus_path.hash(&mut h);
            h.finish() & 0xFFFF_FFFF
        });
        let key = (focus_ctx << 32) | u64::from(tab.selected_node.unwrap_or(0));
        let shown = self.hovered_node.or(tab.selected_node).unwrap_or(0);
        let summary = motion::swap(
            "stor-detail",
            key,
            SwapDir::Up,
            |k, window, cx| {
                let node = if k == key {
                    shown
                } else if k >> 32 == focus_ctx {
                    (k & 0xFFFF_FFFF) as u32
                } else {
                    return None;
                };
                Some(self.rail_summary(tab, node, lang, &view, window, cx))
            },
            window,
            cx,
        );
        let summary = div().flex_none().child(summary);

        let skipped_count = tab.progress.as_ref().map(|p| p.skipped).unwrap_or(0);

        let side_ix = usize::from(self.side_mode == SideListMode::LargestFiles);
        let side_count = self.side_rows.len();
        let side_sizes = Rc::clone(&self.side_sizes);
        let selected_path = tab.selected_path.clone();
        let root_size_str: SharedString = tab
            .tree
            .as_ref()
            .and_then(|tv| tv.nodes.first())
            .map(|r| format_bytes(node_size(r, self.metric)).into())
            .unwrap_or_else(|| "—".into());
        let lock_code = if self.hovered_node.is_some() {
            "LOCK-ON"
        } else if tab.selected_node.is_some() {
            "SELECTED"
        } else {
            "ROOT"
        };

        let on_side_mode = cx.listener(|this, ix: &usize, _, cx| {
            let next = if *ix == 1 {
                SideListMode::LargestFiles
            } else {
                SideListMode::ThisFolder
            };
            if this.side_mode != next {
                this.side_mode = next;
                this.side_scroll.set_offset(point(px(0.), px(0.)));
                this.rebuild_side_rows(cx);
                cx.notify();
            }
        });
        let side_head = h_flex()
            .flex_none()
            .w_full()
            .gap(px(8.))
            .child(
                EfSegmented::new(
                    "stor-side-mode-seg",
                    vec![
                        SharedString::from(tf(lang, "此目录", "This Folder")),
                        SharedString::from(tf(lang, "最大文件", "Largest Files")),
                    ],
                    side_ix,
                )
                .on_change(move |ix, window, cx| on_side_mode(&ix, window, cx)),
            )
            .child(div().flex_1())
            .child(ef_text(
                EfText::Counter,
                format!("{root_size_str} · {side_count}"),
                ef.ink_secondary,
                cx,
            ));

        let mode = self.side_mode;
        let side_list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .when(side_count == 0, |list| {
                list.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(EfEmpty::new(tf(lang, "暂无条目", "No items"))),
                )
            })
            .when(side_count > 0, |list| {
                list.child(
                    v_virtual_list(
                        cx.entity().clone(),
                        "stor-side-vlist",
                        side_sizes,
                        move |this, visible_range, _window, cx| {
                            let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
                            visible_range
                                .filter_map(|ix| this.side_rows.get(ix).cloned())
                                .map(|row| {
                                    let is_sel = selected_path.as_deref().is_some_and(|sp| {
                                        row.path.as_deref().is_some_and(|rp| rp.eq_ignore_ascii_case(sp))
                                    });
                                    side_row(row, is_sel, mode, lang, cx)
                                })
                                .collect()
                        },
                    )
                    .track_scroll(&self.side_scroll)
                    .size_full(),
                )
                .child(Scrollbar::vertical(&self.side_scroll))
            });

        let drawer_h = motion::expand("stor-skipped-h", self.skipped_drawer_open, SKIPPED_DRAWER_H, window, cx);
        let skipped = v_flex()
            .flex_none()
            .gap(px(6.))
            .child(
                EfChip::new(
                    "stor-skipped",
                    tf_string(
                        lang,
                        format!("已跳过 {skipped_count} 项"),
                        format!("SKIPPED {skipped_count} ITEMS"),
                    ),
                    ChipKind::Filter,
                )
                .selected(self.skipped_drawer_open)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.skipped_drawer_open = !this.skipped_drawer_open;
                    cx.notify();
                })),
            )
            .when(drawer_h > 0.0, |col| {
                // The denied-path scan runs only while the drawer shows it.
                let denied_paths = tab.tree.as_ref().map_or_else(Vec::new, |tv| {
                    tv.nodes
                        .iter()
                        .filter(|n| n.flags & FLAG_DENIED != 0)
                        .take(16)
                        .map(|n| ef_text(EfText::Caption, reconstruct_node_path(tv, n.id), ef.ink_body, cx).truncate())
                        .collect()
                });
                let list = v_flex()
                    .id("stor-skipped-list")
                    .gap(px(4.))
                    .max_h(px(SKIPPED_DRAWER_H))
                    .overflow_y_scrollbar()
                    .child(ef_text(
                        EfText::Caption,
                        tf(
                            lang,
                            "包含受系统 ACL 保护目录、符号链接/联接点（自动防循环重复计数）及不可读条目。",
                            "Includes ACL-protected system dirs, reparse junctions (deduped), and unreadable entries.",
                        ),
                        ef.ink_secondary,
                        cx,
                    ))
                    .children(denied_paths);
                col.child(div().max_h(px(drawer_h)).overflow_hidden().child(motion::enter(
                    list,
                    "stor-skipped-body",
                    INSERT_FROM,
                    0,
                    cx,
                )))
            });

        v_flex().w(px(RAIL_W)).h_full().child(
            EfPanel::new()
                .title(tf(lang, "区域详情", "SECTOR INSPECTOR"))
                .code(lock_code)
                .fill()
                .child(
                    v_flex()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .gap(px(10.))
                        .child(summary)
                        .child(EfDivider::new())
                        .child(side_head)
                        .child(side_list)
                        .child(skipped),
                ),
        )
    }

    /// T2c.1 summary of `node_id` in the active tree (the focus root when it is gone).
    fn rail_summary(
        &self,
        tab: &ScanTabState,
        node_id: u32,
        lang: Lang,
        view: &Entity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let Some(tv) = tab.tree.as_ref() else {
            return EfEmpty::new(tf(lang, "等待扫描快照…", "AWAITING SNAPSHOT…")).into_any_element();
        };
        let Some(node) = tv.nodes.get(node_id as usize).or_else(|| tv.nodes.first()) else {
            return EfEmpty::new(tf(lang, "等待扫描快照…", "AWAITING SNAPSHOT…")).into_any_element();
        };
        let full_path = reconstruct_node_path(tv, node.id);
        let denom = if tab.used_bytes > 0 {
            tab.used_bytes as f64
        } else {
            tv.nodes.first().map(|r| r.alloc_size as f64).unwrap_or(1.0)
        }
        .max(1.0);
        let pct = (node.alloc_size as f64 / denom * 100.0).clamp(0.0, 100.0);
        let is_dir = node.flags & FLAG_IS_DIR != 0;
        let is_hidden = node.flags & FLAG_HIDDEN != 0;
        let is_sys = node.flags & FLAG_SYSTEM != 0;
        let is_denied = node.flags & FLAG_DENIED != 0;
        let is_agg = node.flags & FLAG_AGGREGATED != 0;
        let is_reparse = node.flags & FLAG_REPARSE != 0;
        let path_explorer = full_path.clone();
        let path_copy = full_path.clone();
        let path_drill = full_path.clone();
        let can_drill = is_dir && node.id != 0;
        let kind_code = if is_agg {
            "AGG"
        } else if is_dir {
            "DIR"
        } else {
            "FILE"
        };
        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        ef_text(EfText::Section, node.name.clone(), ef.ink, cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(EfChip::new("stor-detail-kind", kind_code, ChipKind::Code)),
            )
            .child(ef_text(EfText::Caption, full_path, ef.ink_secondary, cx).line_clamp(2))
            .when(is_hidden || is_sys || is_denied || is_reparse, |col| {
                let flags = h_flex()
                    .gap(px(4.))
                    .flex_wrap()
                    .when(is_denied, |r| {
                        r.child(
                            EfChip::new("stor-flag-denied", tf(lang, "拒绝访问", "ACCESS DENIED"), ChipKind::Status)
                                .tone(EfTone::Danger),
                        )
                    })
                    .when(is_hidden, |r| {
                        r.child(EfChip::new("stor-flag-hidden", tf(lang, "隐藏", "HIDDEN"), ChipKind::Code))
                    })
                    .when(is_sys, |r| {
                        r.child(EfChip::new("stor-flag-system", tf(lang, "系统", "SYSTEM"), ChipKind::Code))
                    })
                    .when(is_reparse, |r| {
                        r.child(EfChip::new("stor-flag-reparse", tf(lang, "链接", "REPARSE"), ChipKind::Code))
                    });
                col.child(motion::enter(flags, "stor-flags-in", INSERT_FROM, 0, cx))
            })
            .child(EfKeyValue::new(
                tf(lang, "占用 / 逻辑", "ALLOC / LOGICAL"),
                format!(
                    "{} / {}",
                    format_bytes(node.alloc_size),
                    format_bytes(node.logical_size)
                ),
            ))
            .child(EfKeyValue::new(
                tf(lang, "磁盘占比 · 文件", "SHARE · FILES"),
                format!("{pct:.2}% · {}", format_count(u64::from(node.file_count))),
            ))
            .child(
                h_flex()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(
                        EfButton::new(
                            "stor-reveal-selected",
                            if is_dir {
                                tf(lang, "打开文件夹", "Open Folder")
                            } else {
                                tf(lang, "在资源管理器中显示", "Show in Explorer")
                            },
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .disabled(is_agg)
                        .on_click(window.listener_for(view, move |this, _: &ClickEvent, window, cx| {
                            if is_dir {
                                this.open_folder_path(path_explorer.clone(), window, cx);
                            } else {
                                this.reveal_path(path_explorer.clone(), window, cx);
                            }
                        })),
                    )
                    .child(
                        EfButton::new("stor-copy-selected", tf(lang, "复制路径", "Copy Path"), ButtonKind::Secondary)
                            .size(ButtonSize::Small)
                            .disabled(is_agg)
                            .on_click(window.listener_for(view, move |this, _: &ClickEvent, _, cx| {
                                this.copy_path(path_copy.clone(), cx);
                            })),
                    )
                    .when(can_drill, |row| {
                        row.child(motion::enter(
                            div().child(
                                EfButton::new("stor-drill-selected", tf(lang, "进入目录", "Zoom In"), ButtonKind::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(window.listener_for(view, move |this, _: &ClickEvent, window, cx| {
                                        this.drill_into(path_drill.clone(), window, cx);
                                    })),
                            ),
                            "stor-drill-in",
                            INSERT_FROM,
                            0,
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    /// T3: right-click menu over a backdrop that closes it on any outside press; `t` is its
    /// presence, and a menu that is no longer `shown` (leaving) is inert. Up and Rescan follow
    /// the active tab.
    fn render_context_menu(
        &self,
        menu: &StorageContextMenu,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
        t: f32,
        shown: bool,
    ) -> impl IntoElement {
        let active_tab = self.active_tab();
        let can_up = active_tab.is_some_and(|tab| tab.focus_path.is_some());
        let active_scan_id = active_tab.map(|tab| tab.scan_id.clone());
        let vp = window.viewport_size();
        let vp_w: f32 = vp.width.into();
        let vp_h: f32 = vp.height.into();
        let mx_raw: f32 = menu.pos.x.into();
        let my_raw: f32 = menu.pos.y.into();
        let menu_w = 204.0_f32;
        let menu_h = 216.0_f32;
        let left = mx_raw.min((vp_w - menu_w - 12.0).max(8.0)).max(8.0);
        let top = (my_raw - 40.0).min((vp_h - menu_h - 48.0).max(8.0)).max(8.0);

        let has_path = menu.target_path.is_some() && !menu.is_agg;
        let is_dir = menu.is_dir;
        let can_drill = menu.can_drill && menu.target_path.is_some();
        let path = menu.target_path.clone().unwrap_or_default();

        let mut entries: Vec<(EfMenuItem, Option<CtxAction>)> = Vec::with_capacity(8);
        if can_drill {
            entries.push((
                EfMenuItem::new(tf(lang, "打开目录", "Open")).icon(EndfieldIcon::ChevronRight),
                Some(CtxAction::Open(path.clone())),
            ));
        }
        if can_up && menu.from_treemap {
            entries.push((
                EfMenuItem::new(tf(lang, "返回上级", "Up One Level"))
                    .icon(EndfieldIcon::ChevronLeft)
                    .shortcut("Esc"),
                Some(CtxAction::Up),
            ));
        }
        if (can_drill || (can_up && menu.from_treemap)) && has_path {
            entries.push((EfMenuItem::separator(), None));
        }
        if has_path {
            entries.push((
                EfMenuItem::new(if is_dir {
                    tf(lang, "在资源管理器中打开", "Open in Explorer")
                } else {
                    tf(lang, "在资源管理器中显示", "Show in Explorer")
                })
                .icon(EndfieldIcon::ExternalLink),
                Some(CtxAction::Explorer(path.clone(), is_dir)),
            ));
            entries.push((
                EfMenuItem::new(tf(lang, "复制路径", "Copy Path")).icon(EndfieldIcon::Layers),
                Some(CtxAction::Copy(path)),
            ));
        }
        if let Some(sid) = active_scan_id.filter(|_| menu.from_treemap) {
            entries.push((EfMenuItem::separator(), None));
            entries.push((
                EfMenuItem::new(tf(lang, "重新扫描", "Rescan")).icon(EndfieldIcon::Refresh),
                Some(CtxAction::Rescan(sid)),
            ));
        }
        let (items, actions): (Vec<EfMenuItem>, Vec<Option<CtxAction>>) = entries.into_iter().unzip();
        let pick = cx.listener(move |this, ix: &usize, window, cx| {
            if !shown || !this.context_menu.shown() {
                return;
            }
            let Some(Some(action)) = actions.get(*ix).cloned() else {
                return;
            };
            this.context_menu.set(None);
            match action {
                CtxAction::Open(p) => this.drill_into(p, window, cx),
                CtxAction::Up => this.navigate_up(window, cx),
                CtxAction::Explorer(p, true) => this.open_folder_path(p, window, cx),
                CtxAction::Explorer(p, false) => this.reveal_path(p, window, cx),
                CtxAction::Copy(p) => this.copy_path(p, cx),
                CtxAction::Rescan(sid) => this.rescan_tab(sid, window, cx),
            }
            cx.notify();
        });
        let close = |this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.context_menu.set(None);
            cx.notify();
        };

        div()
            .id("stor-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(MouseButton::Left, cx.listener(close))
            .on_mouse_down(MouseButton::Right, cx.listener(close))
            .child(
                // Keyed by open count: re-opening at another tile replays the menu entrance.
                div()
                    .id(("stor-ctx-at", self.menu_seq))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .child(
                        EfMenu::new("stor-ctx", items)
                            .width(menu_w)
                            .presence(t)
                            .inert(!shown)
                            .on_pick(move |ix, window, cx| pick(&ix, window, cx)),
                    ),
            )
    }

    /// T4: the landing composition inside a dialog, for adding volumes to an open workspace; `t`
    /// is its presence.
    fn render_add_modal(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>, t: f32) -> impl IntoElement {
        let body = self.render_landing(lang, true, &cx.entity(), window, cx);
        EfDialog::new("stor-add-modal", tf(lang, "添加磁盘", "ADD DISK"))
            .code("VOLUMES")
            .width(MODAL_W)
            .presence(t)
            .on_close(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.show_add_modal = false;
                // The dialog held focus; the page's key handling (Esc, F) needs it back.
                window.focus(&this.focus_handle, cx);
                cx.notify();
            }))
            .body(body)
    }
}

/// One virtualized side-rail row: drill or select on click, context menu on right press.
fn side_row(
    row: SideListRow,
    is_sel: bool,
    mode: SideListMode,
    lang: Lang,
    cx: &mut Context<StorageTopoView>,
) -> impl IntoElement {
    let click_path = row.path.clone();
    let ctx_path = row.path.clone();
    let node_id = row.node_id;
    let sel_name = row.name.clone();
    let is_dir = row.is_dir;
    let is_agg = row.is_agg;
    let can_drill = is_dir && mode == SideListMode::ThisFolder && click_path.is_some();
    let mut band = EfDataBand::new(("stor-side-row", row.key), row.name)
        .bar(row.color)
        .value(row.size_text)
        .meter(row.bar_frac)
        .selected(is_sel)
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            window.focus(&this.focus_handle, cx);
            this.context_menu.set(None);
            if can_drill {
                if let Some(ref p) = click_path {
                    this.drill_into(p.clone(), window, cx);
                    return;
                }
            }
            if let Some(tab) = this.active_tab_mut() {
                tab.selected_path = click_path.clone();
                if let (Some(p), Some(tv)) = (click_path.as_deref(), tab.tree.as_ref()) {
                    // "This folder" rows carry their node; a largest-file row is matched by name
                    // before its path is rebuilt.
                    tab.selected_node = node_id.or_else(|| {
                        tv.nodes
                            .iter()
                            .find(|n| {
                                n.name.eq_ignore_ascii_case(&sel_name)
                                    && reconstruct_node_path(tv, n.id).eq_ignore_ascii_case(p)
                            })
                            .map(|n| n.id)
                    });
                }
            }
            cx.notify();
        }));
    if let Some(p_btn) = row.path.filter(|_| !is_agg) {
        let tooltip = if is_dir {
            tf(lang, "打开文件夹", "Open Folder")
        } else {
            tf(lang, "在资源管理器中显示", "Show in Explorer")
        };
        band = band.trailing(
            EfIconButton::new(("stor-side-exp", row.key), EndfieldIcon::Folder, IconButtonKind::Dark)
                .tooltip(tooltip)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if is_dir {
                        this.open_folder_path(p_btn.clone(), window, cx);
                    } else {
                        this.reveal_path(p_btn.clone(), window, cx);
                    }
                })),
        );
    }
    div()
        .w_full()
        .h(px(SIDE_ROW_HEIGHT))
        .pr(px(12.))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.open_context_menu(
                    StorageContextMenu {
                        pos: ev.position,
                        target_path: ctx_path.clone(),
                        is_dir,
                        can_drill,
                        is_agg,
                        from_treemap: false,
                    },
                    cx,
                );
            }),
        )
        .child(band)
}

/// 5×8 play-triangle separator between breadcrumbs.
fn crumb_separator(color: Hsla) -> impl IntoElement {
    div().flex_none().w(px(5.)).h(px(8.)).child(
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

impl Render for StorageTopoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scan_err = self
            .active_tab()
            .and_then(|tab| tab.progress.as_ref())
            .and_then(|p| p.error.clone())
            .map(SharedString::from);
        self.scan_err_shown.set(scan_err);
        self.settle_pending_drill();
        if self.zoom.as_ref().is_some_and(|z| {
            !motion::motion_on(cx) || z.started.elapsed() >= Duration::from_millis(dur::ENTER)
        }) {
            self.zoom = None;
        }
        if self.morph.as_ref().is_some_and(|m| {
            !motion::motion_on(cx) || m.started.elapsed() >= Duration::from_secs(1)
        }) {
            self.morph = None;
        }
        let ef = Ef::of(cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        ModelCacheGlobal::prefetch(&ModelAssetId::storage_all_for(ef.dark), window, cx);
        let ctx_t = motion::leaving("stor-ctx-presence", self.context_menu.shown(), dur::LEAVE, window, cx);
        if ctx_t.is_none() && !self.context_menu.shown() {
            self.context_menu.clear();
        }
        let add_t = motion::leaving(
            "stor-add-modal-presence",
            self.show_add_modal && self.active_scan_id.is_some(),
            dur::LEAVE,
            window,
            cx,
        );
        let scan_err_t = motion::leaving(
            "stor-scan-error-presence",
            self.scan_err_shown.shown(),
            dur::LEAVE,
            window,
            cx,
        );
        if scan_err_t.is_none() && !self.scan_err_shown.shown() {
            self.scan_err_shown.clear();
        }
        let toast_t = motion::leaving("stor-toast-presence", self.status_toast.shown(), dur::LEAVE, window, cx);
        if toast_t.is_none() && !self.status_toast.shown() {
            self.status_toast.clear();
        }
        let active_tab = self.active_tab();

        let header_h = motion::expand("stor-header-h", !self.maximized, CHAMBER_HEADER_H, window, cx);
        let header_t = header_h / CHAMBER_HEADER_H;
        let header = (header_h > 0.0).then(|| {
            div()
                .flex_none()
                .w_full()
                .h(px(header_h))
                .overflow_hidden()
                .child(self.render_header(active_tab, lang, cx))
        });
        let in_workspace = active_tab.is_some();
        let settling = header_t > 0.0 && header_t < 1.0;
        let workspace = Cell::new(
            active_tab.map(|tab| self.render_workspace(tab, lang, settling, window, cx, (scan_err_t, toast_t))),
        );
        let view = cx.entity();
        // The landing can always be rendered again, so it also leaves; the workspace of a closed
        // last tab cannot.
        let body = motion::swap(
            "stor-state",
            u64::from(in_workspace),
            if in_workspace {
                SwapDir::Forward
            } else {
                SwapDir::Back
            },
            |k, window, cx| {
                if k == 0 {
                    Some(self.render_landing(lang, false, &view, window, cx))
                } else {
                    workspace.take()
                }
            },
            window,
            cx,
        );
        let ctx_shown = self.context_menu.shown();
        let menu = ctx_t.zip(self.context_menu.get()).map(|(t, menu)| {
            self.render_context_menu(menu, lang, window, cx, t, ctx_shown)
        });
        let modal = add_t.map(|t| self.render_add_modal(lang, window, cx, t));
        // Padding follows the header's collapse: (8, 8) maximized, (16, 24) otherwise.
        let (pad_y, pad_x) = (8.0 + 8.0 * header_t, 8.0 + 16.0 * header_t);

        div()
            .id("stor-topo-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(Self::on_workspace_nav_back),
            )
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                EfStage::new(StageKind::Contour).ghost("STORAGE").child(
                    v_flex()
                        .size_full()
                        .py(px(pad_y))
                        .px(px(pad_x))
                        .children(header)
                        .child(div().flex_1().min_h_0().w_full().child(body)),
                ),
            )
            .children(menu)
            .children(modal)
    }
}

// =============================================================================
// 3D Isometric Topographic Storage Terrain Painter (Zero Idle Spin, <= 0.35 ms)
// =============================================================================

#[inline]
fn volume_used_fraction(total: u64, used: u64) -> f32 {
    if total > 0 {
        (used as f64 / total as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

/// Computes symmetrically centered staggered 3D world `(wx, wz)` coordinates for up to 12 local
/// volumes around `x = 0.0` so projected screen X coordinates distribute evenly without overlap
/// or off-axis keystone leaning.
fn volume_world_position(index: usize, count: usize) -> (f32, f32) {
    match count {
        0 | 1 => (0.0, 0.0),
        2 => {
            let wx = (index as f32 - 0.5) * 2.10;
            let wz = if index == 0 { 0.25 } else { -0.25 };
            (wx, wz)
        }
        3 => {
            let wx = (index as f32 - 1.0) * 1.55;
            let wz = if index == 1 { -0.45 } else { 0.32 };
            (wx, wz)
        }
        4 => {
            let wx = (index as f32 - 1.5) * 1.44;
            let wz = if index.is_multiple_of(2) { 0.20 } else { -0.20 };
            (wx, wz)
        }
        _ => {
            let cols = count.div_ceil(2).max(2);
            let row = index / cols;
            let col = index % cols;
            let row_len = if row == 0 {
                cols
            } else {
                count.saturating_sub(cols).max(1)
            };
            let spacing = (4.2_f32 / (cols.saturating_sub(1).max(1) as f32)).min(1.42);
            let stagger = if row == 1 { 0.28 } else { -0.28 };
            let wx = (col as f32 - (row_len.saturating_sub(1) as f32) * 0.5) * spacing + stagger;
            let wz = if row == 0 { -0.76 } else { 0.76 };
            (wx, wz)
        }
    }
}

/// Single-source-of-truth telephoto architectural axonometric camera used by BOTH
/// 3D tower painting and projected tower/callout hit-region registration.
///
/// Using `perspective = 120.0` eliminates 3-point wide-angle keystone distortion on
/// off-center drive towers (`E:`, `G:`, etc.): every vertical edge `(x, y0, z) -> (x, y1, z)`
/// projects within `< 0.8°` of true vertical while retaining subtle architectural depth.
fn storage_terrain_camera(bounds: Bounds<Pixels>, anim: &TerrainAnimFrame) -> (Camera3D, f32) {
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();

    let origin = point(px(ox + w * 0.49), px(oy + h * 0.60));
    let scale = (w * 0.135).min(h * 0.174).clamp(58.0, 114.0);
    let mut cam = Camera3D::architectural(origin, scale).with_offset(
        0.06 + anim.cam_d_yaw,
        0.08,
        anim.cam_pan_x,
        0.0,
    );
    cam.perspective = 120.0;
    (cam, scale)
}

#[derive(Clone, Copy)]
struct TowerAnimState {
    /// Spring-interpolated focus weight (`0.0..=1.0`) driving active lift (`-14px`) & target ring radius.
    focus_t: f32,
    /// Spring-interpolated hover weight (`0.0..=1.0`) driving subtle magnetic hover lift (`-5px`).
    hover_t: f32,
    /// Spring-interpolated used capacity fraction (`0.0..=1.0`) for smooth tier height.
    fill_frac: f32,
}

#[derive(Clone)]
struct TerrainAnimFrame {
    cam_pan_x: f32,
    cam_d_yaw: f32,
    zone_cx: f32,
    zone_cz: f32,
    towers: Vec<TowerAnimState>,
}

/// Everything one terrain paint needs, captured at render time.
struct TerrainScene {
    ef: &'static Ef,
    fonts: EndfieldFonts,
    volumes: Vec<VolumeInfo>,
    focused_id: Option<String>,
    hovered_id: Option<String>,
    anim: TerrainAnimFrame,
    free_word: SharedString,
    local_vol_word: SharedString,
    hits: Rc<RefCell<Vec<TerrainHitRegion>>>,
}

fn paint_storage_terrain_3d(window: &mut Window, bounds: Bounds<Pixels>, scene: &TerrainScene, cx: &mut App) {
    let ef = scene.ef;
    let anim = &scene.anim;
    let focused_id = scene.focused_id.as_deref();
    let hovered_id = scene.hovered_id.as_deref();
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    if !w.is_finite() || !h.is_finite() || w < 80.0 || h < 80.0 {
        return;
    }
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();

    let mut hits = scene.hits.borrow_mut();
    hits.clear();

    // Shared telephoto camera for painting + hit regions.
    let (cam, scale) = storage_terrain_camera(bounds, anim);

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // Geometry first, then quads -> one path batch -> sprites -> tag quads -> text.
        let count = scene.volumes.len().min(12);

        struct PreparedTower<'a> {
            vol: &'a VolumeInfo,
            wx: f32,
            wz: f32,
            depth: f32,
            frac: f32,
            t_anim: TowerAnimState,
            tiers: usize,
            tower_state: StorageTowerState,
            base_pt: Point<Pixels>,
            bx: f32,
            by: f32,
            ell_rx: f32,
            ell_ry: f32,
            ring_col: Hsla,
        }
        struct CalloutSpec<'a> {
            vol: &'a VolumeInfo,
            frac: f32,
            /// Focus weight: anchor and tag bar blend toward yellow with the tower's lift.
            focus_t: f32,
            anchor: Point<Pixels>,
            wx: f32,
            wz: f32,
        }

        let count_scale_mul = match count {
            0..=2 => 0.78,
            3 => 0.68,
            4 => 0.56,
            _ => 0.50,
        };
        let sprite_scale = ((scale / 118.0) * count_scale_mul).clamp(0.42, 0.92);

        let mut prepared: Vec<PreparedTower<'_>> = Vec::with_capacity(count);
        for (i, vol) in scene.volumes.iter().take(count).enumerate() {
            let (wx, wz) = volume_world_position(i, count);
            let (_, _, depth) = cam.to_view(Vec3::new(wx, 0.0, wz));
            let is_focused =
                focused_id == Some(vol.scan_id.as_str()) || (focused_id.is_none() && i == 0);
            let is_hovered = hovered_id == Some(vol.scan_id.as_str());

            let used = vol.total.saturating_sub(vol.free);
            let frac = volume_used_fraction(vol.total, used);
            let t_anim = anim.towers.get(i).copied().unwrap_or(TowerAnimState {
                focus_t: if is_focused { 1.0 } else { 0.0 },
                hover_t: if is_hovered { 1.0 } else { 0.0 },
                fill_frac: frac,
            });

            let used_frac = t_anim.fill_frac.clamp(0.0, 1.0);
            let tiers: usize = (1 + (used_frac * 4.99).floor() as usize).clamp(1, 5);
            let tower_state = if is_focused {
                StorageTowerState::Active
            } else if frac >= 0.90 {
                StorageTowerState::Warn
            } else if is_hovered {
                StorageTowerState::Active
            } else {
                StorageTowerState::Idle
            };

            let base_pt = cam.project(Vec3::new(wx, 0.0, wz)).0;
            let bx: f32 = base_pt.x.into();
            let by: f32 = base_pt.y.into();
            let ell_rx = (165.0 * sprite_scale) * (0.94 + 0.16 * t_anim.focus_t);
            let ell_ry = ell_rx * 0.42;
            let ring_col = motion::mix(ef.ring_line, ef.yellow_line, t_anim.focus_t);

            prepared.push(PreparedTower {
                vol,
                wx,
                wz,
                depth,
                frac,
                t_anim,
                tiers,
                tower_state,
                base_pt,
                bx,
                by,
                ell_rx,
                ell_ry,
                ring_col,
            });
        }
        prepared.sort_by(|a, b| a.depth.partial_cmp(&b.depth).unwrap_or(std::cmp::Ordering::Equal));

        // Phase A (quads): corner coordinate crosshairs + focused cardinal ticks.
        for &(tx, ty) in &[
            (ox + w - 34.0, oy + 26.0),
            (ox + 26.0, oy + h - 108.0),
            (ox + w - 34.0, oy + h - 108.0),
        ] {
            window.paint_quad(fill(
                Bounds::new(point(px(tx - 6.0), px(ty)), size(px(13.0), px(1.0))),
                ef.ring_line,
            ));
            window.paint_quad(fill(
                Bounds::new(point(px(tx), px(ty - 6.0)), size(px(1.0), px(13.0))),
                ef.ring_line,
            ));
        }
        for spec in &prepared {
            if spec.t_anim.focus_t > 0.15 {
                let tick = 9.0_f32 * spec.t_anim.focus_t;
                for b in [
                    Bounds::new(
                        point(px(spec.bx - spec.ell_rx - tick), px(spec.by - 0.7)),
                        size(px(tick + 3.0), px(1.4)),
                    ),
                    Bounds::new(
                        point(px(spec.bx + spec.ell_rx - 3.0), px(spec.by - 0.7)),
                        size(px(tick + 3.0), px(1.4)),
                    ),
                    Bounds::new(
                        point(px(spec.bx - 0.7), px(spec.by - spec.ell_ry - tick * 0.6)),
                        size(px(1.4), px(tick * 0.6 + 2.0)),
                    ),
                    Bounds::new(
                        point(px(spec.bx - 0.7), px(spec.by + spec.ell_ry - 2.0)),
                        size(px(1.4), px(tick * 0.6 + 2.0)),
                    ),
                ] {
                    window.paint_quad(fill(b, ef.ring_line));
                }
            }
        }

        // Phase B (one path batch): survey grid, gliding hatched zone, plinth rings.
        for xi in -4..=4 {
            let x = xi as f32 * 0.95;
            let p0 = cam.project(Vec3::new(x, 0.0, -2.6)).0;
            let p1 = cam.project(Vec3::new(x, 0.0, 2.6)).0;
            stroke_line(window, p0, p1, 1.0, if xi == 0 { ef.grid_major } else { ef.grid_minor });
        }
        for zi in -3..=3 {
            let z = zi as f32 * 0.85;
            let p0 = cam.project(Vec3::new(-3.8, 0.0, z)).0;
            let p1 = cam.project(Vec3::new(3.8, 0.0, z)).0;
            stroke_line(window, p0, p1, 1.0, if zi == 0 { ef.grid_major } else { ef.grid_minor });
        }

        if prepared.is_empty() {
            return;
        }

        let fwx = anim.zone_cx;
        let fwz = anim.zone_cz;
        let rx_z = 1.18_f32;
        let rz_z = 1.02_f32;
        let cham = 0.38_f32;
        let zone_world = [
            Vec3::new(fwx - rx_z + cham, 0.0, fwz - rz_z),
            Vec3::new(fwx + rx_z, 0.0, fwz - rz_z),
            Vec3::new(fwx + rx_z, 0.0, fwz + rz_z - cham),
            Vec3::new(fwx + rx_z - cham, 0.0, fwz + rz_z),
            Vec3::new(fwx - rx_z, 0.0, fwz + rz_z),
            Vec3::new(fwx - rx_z, 0.0, fwz - rz_z + cham),
        ];
        let zone_screen: Vec<Point<Pixels>> = zone_world.iter().map(|&p| cam.project(p).0).collect();
        // Fill + hatch only: a fully transparent border is skipped by the painter.
        paint_hatched_zone(window, &zone_screen, ef.yellow_tint, ef.ring_line, ef.yellow_tint.alpha(0.0));

        for spec in &prepared {
            paint_perspective_ellipse(
                window,
                spec.base_pt,
                spec.ell_rx,
                spec.ell_ry,
                1.0 + 0.8 * spec.t_anim.focus_t,
                spec.ring_col,
                40,
            );
            paint_perspective_ellipse(
                window,
                spec.base_pt,
                spec.ell_rx * 0.78,
                spec.ell_ry * 0.78,
                0.9,
                spec.ring_col,
                32,
            );
        }

        // Phase C (sprites): pedestal, blade tiers and cap per tower.
        let meta = storage_meta();
        let ped_id = ModelAssetId::StoragePedestal(ef.dark);
        let ped_meta = meta.sprite_for(ped_id);
        let ped_img = ModelCacheGlobal::get_or_request(ped_id, window, cx);
        let mut callouts: Vec<CalloutSpec<'_>> = Vec::with_capacity(count);

        for spec in &prepared {
            let vol = spec.vol;
            // Spring focus/hover lift (-14 px focused, -5 px hovered).
            let lift_px =
                14.0 * spec.t_anim.focus_t + 5.0 * spec.t_anim.hover_t * (1.0 - spec.t_anim.focus_t);
            let tower_base_y = spec.by - lift_px;
            let tower_base_pt = point(px(spec.bx), px(tower_base_y));

            let blade_id = ModelAssetId::StorageBlade(spec.tower_state, ef.dark);
            let cap_id = ModelAssetId::StorageCap(spec.tower_state, ef.dark);
            let blade_meta = meta.sprite_for(blade_id);
            let cap_meta = meta.sprite_for(cap_id);
            let blade_img = ModelCacheGlobal::get_or_request(blade_id, window, cx);
            let cap_img = ModelCacheGlobal::get_or_request(cap_id, window, cx);

            if let (Some(pm), Some(pimg)) = (ped_meta, ped_img.as_ref()) {
                let _ = paint_anchored_sprite(
                    window,
                    tower_base_pt,
                    pm.origin_px,
                    [pm.w as f32, pm.h as f32],
                    sprite_scale,
                    pimg.clone(),
                );
            }

            if let (Some(bm), Some(bimg)) = (blade_meta, blade_img.as_ref()) {
                for t in 0..spec.tiers {
                    let blade_y = tower_base_y
                        - (meta.stack.pedestal_deck_dy_px + t as f32 * meta.stack.blade_pitch_dy_px)
                            * sprite_scale;
                    let _ = paint_anchored_sprite(
                        window,
                        point(px(spec.bx), px(blade_y)),
                        bm.origin_px,
                        [bm.w as f32, bm.h as f32],
                        sprite_scale,
                        bimg.clone(),
                    );
                }
            }

            let cap_anchor_y = tower_base_y
                - (meta.stack.pedestal_deck_dy_px + spec.tiers as f32 * meta.stack.blade_pitch_dy_px)
                    * sprite_scale;
            let cap_anchor_pt = point(px(spec.bx), px(cap_anchor_y));
            if let (Some(cm), Some(cimg)) = (cap_meta, cap_img.as_ref()) {
                let _ = paint_anchored_sprite(
                    window,
                    cap_anchor_pt,
                    cm.origin_px,
                    [cm.w as f32, cm.h as f32],
                    sprite_scale,
                    cimg.clone(),
                );
            }

            let cap_top_y = cap_anchor_y - meta.stack.cap_top_dy_px * sprite_scale;

            let cap_bounds = cap_meta.map(|cm| {
                compute_anchored_sprite_bounds(
                    cap_anchor_pt,
                    cm.origin_px,
                    [cm.w as f32, cm.h as f32],
                    sprite_scale,
                )
            });
            let blade_half_w = blade_meta
                .map(|bm| bm.w as f32 * 0.56 * sprite_scale)
                .unwrap_or(scale * 0.62)
                .max(36.0);
            let hit_left = spec.bx - blade_half_w;
            let hit_right = spec.bx + blade_half_w;
            let hit_top = cap_bounds
                .map(|b| f32::from(b.origin.y))
                .unwrap_or(cap_top_y)
                .min(cap_top_y)
                - 6.0;
            let hit_bottom = (spec.by + spec.ell_ry * 0.85).max(tower_base_y + 44.0 * sprite_scale);
            hits.push(TerrainHitRegion {
                scan_id: vol.scan_id.clone(),
                bounds: Bounds::new(
                    point(px(hit_left), px(hit_top)),
                    size(
                        px((hit_right - hit_left).max(24.0)),
                        px((hit_bottom - hit_top).max(24.0)),
                    ),
                ),
            });

            callouts.push(CalloutSpec {
                vol,
                frac: spec.frac,
                focus_t: spec.t_anim.focus_t,
                anchor: point(px(spec.bx), px(cap_top_y)),
                wx: spec.wx,
                wz: spec.wz,
            });
        }

        // Phase D & E: dotted leaders, anti-collision callout tags, then their text.
        let tag_w = 148.0_f32;
        let tag_h = 38.0_f32;
        let min_y_safe = oy + 104.0;
        let max_y_safe = (oy + h - 120.0 - tag_h).max(min_y_safe + 4.0);
        let mut placed_tags: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(count);

        struct PlacedCallout<'a> {
            spec: &'a CalloutSpec<'a>,
            tag_x: f32,
            tag_y: f32,
            tag_bounds: Bounds<Pixels>,
            elbow_y: f32,
            attach_x: f32,
        }
        let mut laid_out: Vec<PlacedCallout<'_>> = Vec::with_capacity(callouts.len());

        for c in &callouts {
            let lax: f32 = c.anchor.x.into();
            let lay: f32 = c.anchor.y.into();

            let bias_x = if c.wx < -0.2 {
                -tag_w * 0.62
            } else if c.wx > 0.2 {
                -tag_w * 0.38
            } else {
                -tag_w * 0.50
            };
            let tag_x = (lax + bias_x).clamp(ox + 12.0, ox + w - tag_w - 18.0);
            let desired_y = if c.wz > 0.2 {
                lay - tag_h - 24.0
            } else {
                lay - tag_h - 32.0
            };
            let mut tag_y = desired_y.clamp(min_y_safe, max_y_safe);

            for _ in 0..6 {
                let collides = placed_tags.iter().any(|&(px0, py0, px1, py1)| {
                    tag_x < px1 + 6.0
                        && tag_x + tag_w > px0 - 6.0
                        && tag_y < py1 + 6.0
                        && tag_y + tag_h > py0 - 6.0
                });
                if !collides {
                    break;
                }
                if tag_y - (tag_h + 8.0) >= min_y_safe {
                    tag_y -= tag_h + 8.0;
                } else {
                    tag_y = (tag_y + tag_h + 8.0).min(max_y_safe);
                }
            }
            placed_tags.push((tag_x, tag_y, tag_x + tag_w, tag_y + tag_h));

            let elbow_y = (tag_y + tag_h + 8.0).min(lay - 6.0);
            let attach_x = lax.clamp(tag_x + 12.0, tag_x + tag_w - 12.0);
            let tag_bounds = Bounds::new(point(px(tag_x), px(tag_y)), size(px(tag_w), px(tag_h)));

            hits.push(TerrainHitRegion {
                scan_id: c.vol.scan_id.clone(),
                bounds: tag_bounds,
            });
            laid_out.push(PlacedCallout {
                spec: c,
                tag_x,
                tag_y,
                tag_bounds,
                elbow_y,
                attach_x,
            });
        }

        for item in &laid_out {
            let c = item.spec;
            paint_dotted_leader(
                window,
                (c.anchor.x.into(), c.anchor.y.into()),
                item.elbow_y,
                (item.attach_x, item.tag_y + tag_h),
                ef.ring_line,
                motion::mix(ef.ink_secondary, ef.yellow, c.focus_t),
            );
            window.paint_quad(fill(item.tag_bounds, ef.band));
            window.paint_quad(fill(
                Bounds::new(point(px(item.tag_x), px(item.tag_y)), size(px(2.0), px(tag_h))),
                motion::mix(ef.tick, ef.yellow, c.focus_t),
            ));
        }

        for item in &laid_out {
            let c = item.spec;
            let tag_x = item.tag_x;
            let tag_y = item.tag_y;
            let short_lbl = if c.vol.label.is_empty() {
                scene.local_vol_word.as_ref()
            } else {
                c.vol.label.as_str()
            };
            let title_str = SharedString::from(format!("{} {}", c.vol.root, short_lbl));
            // A volume reporting total 0 has no readable capacity: its values are "—".
            let (pct_str, free_str) = if c.vol.total > 0 {
                (
                    format!("{:.1}%", c.frac * 100.0),
                    format!(
                        "{} {} · {}",
                        format_bytes(c.vol.free),
                        scene.free_word,
                        format_bytes(c.vol.total)
                    ),
                )
            } else {
                ("—".to_string(), format!("— {} · —", scene.free_word))
            };
            let (pct_str, free_str) = (SharedString::from(pct_str), SharedString::from(free_str));
            let pct_col = if c.frac >= 0.90 { ef.danger } else { ef.on_dark };

            let tag_clip = Bounds::new(
                point(px(tag_x + 7.0), px(tag_y + 2.0)),
                size(px(tag_w - 12.0), px(tag_h - 4.0)),
            );
            window.with_content_mask(Some(ContentMask { bounds: tag_clip }), |w| {
                let title = shape_ef_text(w, &scene.fonts, EfText::Tab, title_str, ef.on_dark);
                let _ = title.paint(
                    point(px(tag_x + 8.0), px(tag_y + 4.0)),
                    px(ef_line_height(EfText::Tab)),
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
                let pct = shape_ef_text(w, &scene.fonts, EfText::Tab, pct_str, pct_col);
                let pw: f32 = pct.width.into();
                let _ = pct.paint(
                    point(px(tag_x + tag_w - pw - 8.0), px(tag_y + 4.0)),
                    px(ef_line_height(EfText::Tab)),
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
                let free = shape_ef_text(w, &scene.fonts, EfText::Label, free_str, ef.on_dark_secondary);
                let _ = free.paint(
                    point(px(tag_x + 8.0), px(tag_y + 22.0)),
                    px(ef_line_height(EfText::Label)),
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
            });
        }
    });
}

fn stroke_line(
    window: &mut Window,
    p0: Point<Pixels>,
    p1: Point<Pixels>,
    width: f32,
    color: Hsla,
) {
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(p0);
    b.line_to(p1);
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// Hue of top-level group `g` (the g-th largest child of the shown folder); Endfield data hues only.
fn group_hue(ef: &Ef, g: u16) -> Hsla {
    [ef.data, ef.nature, ef.fire, ef.ice, ef.magenta, ef.powersave, ef.signal_green]
        [usize::from(g) % 7]
}

/// Treemap / side-rail fill: hazard and aggregate first, then mode-specific folder and file colors.
fn tile_fill(ef: &Ef, name: &str, flags: u8, depth: u8, group: u16, mode: ColorMode) -> Hsla {
    if flags & FLAG_DENIED != 0 {
        return ef.danger_deep;
    }
    if flags & FLAG_AGGREGATED != 0 {
        return ef.band_selected;
    }
    let even = depth.is_multiple_of(2);
    let is_dir = flags & FLAG_IS_DIR != 0;
    match mode {
        ColorMode::Group => {
            let alpha = if is_dir {
                if depth == 0 {
                    HUE_FILL_A_SOFT
                } else {
                    DIR_DEEP_A
                }
            } else if even {
                HUE_FILL_A
            } else {
                HUE_FILL_A_SOFT
            };
            group_hue(ef, group).alpha(alpha)
        }
        ColorMode::FileType | ColorMode::Cushion if is_dir => {
            if even {
                ef.band_selected
            } else {
                ef.control_pressed
            }
        }
        ColorMode::FileType => {
            let ext = name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            let hue = match ext.as_str() {
                "pak" | "vpk" | "bin" | "dat" | "iso" | "img" | "vhd" | "vhdx" => ef.powersave,
                "exe" | "dll" | "sys" | "msi" | "pdb" => ef.data,
                "zip" | "7z" | "rar" | "tar" | "gz" | "zst" => ef.notice,
                "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" => ef.ice,
                "png" | "jpg" | "jpeg" | "webp" | "psd" | "dds" | "tga" => ef.nature,
                "wav" | "mp3" | "flac" | "ogg" => ef.magenta,
                _ => return ef.control,
            };
            hue.alpha(HUE_FILL_A)
        }
        ColorMode::Cushion => match depth % 3 {
            0 => ef.powersave.alpha(HUE_FILL_A),
            1 => ef.notice.alpha(HUE_FILL_A_SOFT),
            _ => ef.fire.alpha(HUE_FILL_A_SOFT),
        },
    }
}

/// Shared tile fill, hatch and label painter for both the resting/morphing and zooming canvas paths.
struct TilePainter<'a> {
    fonts: &'a EndfieldFonts,
    ef: &'a Ef,
    labels_painted: usize,
}

impl TilePainter<'_> {
    fn paint_tile(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        rect: &TreemapRect,
        tile_bounds: Bounds<Pixels>,
        alpha_mul: f32,
        draw_labels: bool,
    ) {
        const MAX_LABELS: usize = 160;
        let rx: f32 = tile_bounds.origin.x.into();
        let ry: f32 = tile_bounds.origin.y.into();
        let rw: f32 = tile_bounds.size.width.into();
        let rh: f32 = tile_bounds.size.height.into();
        window.paint_quad(fill(
            tile_bounds,
            rect.base_color.alpha(rect.base_color.a * alpha_mul),
        ));
        if matches!(rect.kind, TileKind::Agg | TileKind::Rest | TileKind::Pending) {
            shape::paint_hatch(
                window,
                tile_bounds,
                self.ef.chart_grid.alpha(self.ef.chart_grid.a * alpha_mul),
            );
        }
        if !draw_labels {
            return;
        }

        // Pending (unscanned remainder) & Rest ("更小的项目"): centered label only.
        if matches!(rect.kind, TileKind::Pending | TileKind::Rest) {
            if self.labels_painted < MAX_LABELS && rw >= 58.0 && rh >= 20.0 {
                self.labels_painted += 1;
                let txt = if rect.kind == TileKind::Pending || (rw >= 132.0 && rh >= 28.0) {
                    rect.center_line.clone()
                } else {
                    rect.size_line.clone()
                };
                let shaped = shape_line(
                    window,
                    self.fonts,
                    EfText::Label,
                    txt,
                    self.ef.on_dark_secondary,
                );
                let tw: f32 = shaped.width.into();
                let lh = ef_line_height(EfText::Label);
                let tx = rx + ((rw - tw) * 0.5).max(4.0);
                let ty = ry + ((rh - lh) * 0.5).max(2.0);
                window.with_content_mask(Some(ContentMask { bounds: tile_bounds }), |w| {
                    let _ = shaped.paint(
                        point(px(tx), px(ty)),
                        px(lh),
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                });
            }
            return;
        }

        if self.labels_painted < MAX_LABELS && rw >= 54.0 && rh >= 18.0 {
            self.labels_painted += 1;
            let pad_x = if rect.is_dir && rect.header_h >= 14.0 {
                6.0
            } else {
                5.0
            };
            let clip = Bounds::new(
                point(px(rx + 2.0), px(ry + 1.0)),
                size(px((rw - 4.0).max(1.0)), px((rh - 2.0).max(1.0))),
            );
            window.with_content_mask(Some(ContentMask { bounds: clip }), |w| {
                let shaped = shape_ef_text(
                    w,
                    self.fonts,
                    EfText::Caption,
                    rect.label.clone(),
                    self.ef.on_dark,
                );
                let _ = shaped.paint(
                    point(px(rx + pad_x), px(ry + 2.0)),
                    px(ef_line_height(EfText::Caption)),
                    TextAlign::Left,
                    None,
                    w,
                    cx,
                );
                if !rect.is_dir && rh >= 34.0 && rw >= 64.0 {
                    let sized = shape_line(
                        w,
                        self.fonts,
                        EfText::Label,
                        rect.size_line.clone(),
                        self.ef.on_dark_secondary,
                    );
                    let _ = sized.paint(
                        point(px(rx + pad_x), px(ry + 17.0)),
                        px(ef_line_height(EfText::Label)),
                        TextAlign::Left,
                        None,
                        w,
                        cx,
                    );
                }
            });
        }
    }
}

/// Component-wise linear interpolation of two `[x, y, w, h]` rectangles.
#[inline]
fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

/// Maps rectangle `p` from coordinate box `from` onto coordinate box `to`.
#[inline]
fn map(p: [f32; 4], from: [f32; 4], to: [f32; 4]) -> [f32; 4] {
    let sx = to[2] / from[2].max(1.0);
    let sy = to[3] / from[3].max(1.0);
    [
        to[0] + (p[0] - from[0]) * sx,
        to[1] + (p[1] - from[1]) * sy,
        p[2] * sx,
        p[3] * sy,
    ]
}

/// Case-insensitive Windows path equality ignoring trailing backslashes.
fn same_path(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\')
        .eq_ignore_ascii_case(b.trim_end_matches('\\'))
}

/// True when `ancestor` is a strict path-segment ancestor of `path` (case-insensitive).
fn is_path_ancestor(ancestor: &str, path: &str) -> bool {
    let anc = ancestor.trim_end_matches('\\');
    let p = path.trim_end_matches('\\');
    !anc.is_empty()
        && p.as_bytes().get(anc.len()) == Some(&b'\\')
        && p[..anc.len()].eq_ignore_ascii_case(anc)
}

/// Finds the anchor tile for `target`: exact Dir match, else deepest Dir ancestor, else centered third.
fn find_dir_anchor(rects: &[TreemapRect], size: (f32, f32), target: &str) -> [f32; 4] {
    if let Some(r) = rects.iter().find(|r| {
        r.kind == TileKind::Dir && r.target_path.as_deref().is_some_and(|p| same_path(p, target))
    }) {
        return [r.x, r.y, r.w, r.h];
    }
    if let Some(r) = rects
        .iter()
        .filter(|r| {
            r.kind == TileKind::Dir
                && r.target_path
                    .as_deref()
                    .is_some_and(|p| is_path_ancestor(p, target))
        })
        .max_by_key(|r| {
            r.target_path
                .as_deref()
                .map_or(0, |p| p.trim_end_matches('\\').len())
        })
    {
        return [r.x, r.y, r.w, r.h];
    }
    [size.0 / 3.0, size.1 / 3.0, size.0 / 3.0, size.1 / 3.0]
}

/// Intersects two screen rects; `None` when empty or `< 1 px` on either axis.
fn clip_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let ax0: f32 = a.origin.x.into();
    let ay0: f32 = a.origin.y.into();
    let ax1 = ax0 + f32::from(a.size.width);
    let ay1 = ay0 + f32::from(a.size.height);
    let bx0: f32 = b.origin.x.into();
    let by0: f32 = b.origin.y.into();
    let bx1 = bx0 + f32::from(b.size.width);
    let by1 = by0 + f32::from(b.size.height);
    let x0 = ax0.max(bx0);
    let y0 = ay0.max(by0);
    let x1 = ax1.min(bx1);
    let y1 = ay1.min(by1);
    (x1 - x0 >= 1.0 && y1 - y0 >= 1.0)
        .then(|| Bounds::new(point(px(x0), px(y0)), size(px(x1 - x0), px(y1 - y0))))
}

/// Borrowing lookup key for matching tiles across layout landings without cloning strings.
fn morph_rect_key(r: &TreemapRect) -> (u8, &str, &str) {
    match r.kind {
        TileKind::Dir | TileKind::File => (r.kind as u8, r.target_path.as_deref().unwrap_or(""), ""),
        TileKind::Agg | TileKind::Rest => (
            r.kind as u8,
            r.of_path.as_deref().unwrap_or(""),
            r.label.as_ref(),
        ),
        TileKind::Pending => (r.kind as u8, "", ""),
    }
}

/// Builds a layout-landing morph from `old_rects` (at `old_size`) to `new_rects` (at `new_size`).
fn build_layout_morph(
    old_rects: &[TreemapRect],
    old_size: (f32, f32),
    new_rects: &[TreemapRect],
    new_size: (f32, f32),
) -> Morph {
    // ponytail: restarts from old targets, not mid-flight positions
    let (sx, sy) = if old_size.0 > 0.0
        && old_size.1 > 0.0
        && (old_size.0 != new_size.0 || old_size.1 != new_size.1)
    {
        (new_size.0 / old_size.0, new_size.1 / old_size.1)
    } else {
        (1.0, 1.0)
    };
    let mut old_map: HashMap<(u8, &str, &str), [f32; 4]> = HashMap::with_capacity(old_rects.len());
    for r in old_rects {
        old_map.insert(morph_rect_key(r), [r.x * sx, r.y * sy, r.w * sx, r.h * sy]);
    }
    let mut from = Vec::with_capacity(new_rects.len());
    let mut appear_at = Vec::with_capacity(new_rects.len());
    for r in new_rects {
        if let Some(&pos) = old_map.get(&morph_rect_key(r)) {
            from.push(Some(pos));
            appear_at.push(0.0);
        } else {
            // New tiles power on a whole group at a time, largest group first (60 ms + 36 ms a group).
            from.push(None);
            appear_at.push(motion::stagger_delay(usize::from(r.group)) as f32 / 1000.0);
        }
    }
    Morph {
        from: from.into(),
        appear_at: appear_at.into(),
        started: Instant::now(),
    }
}

/// Shapes one canvas text line in an `EfText` role (spaced roles are uppercased and tracked).
fn shape_ef_text(
    window: &mut Window,
    fonts: &EndfieldFonts,
    style: EfText,
    text: SharedString,
    color: Hsla,
) -> ShapedLine {
    let text = if style.is_spaced() { spaced(text.as_ref()) } else { text };
    shape_line(window, fonts, style, text, color)
}

/// Shapes `text` as given (already spaced where the role needs it) in an `EfText` role's font.
fn shape_line(
    window: &mut Window,
    fonts: &EndfieldFonts,
    style: EfText,
    text: SharedString,
    color: Hsla,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: fonts.sans_font(style.weight()),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text, px(style.size()), &[run], None)
}

/// Line box height in px of an `EfText` role.
fn ef_line_height(style: EfText) -> f32 {
    style.size() * style.line_height()
}

/// Dotted orthogonal leader `anchor -> elbow -> attach`: 2 px squares every 6 px plus a 5 px anchor square.
fn paint_dotted_leader(
    window: &mut Window,
    anchor: (f32, f32),
    elbow_y: f32,
    attach: (f32, f32),
    color: Hsla,
    anchor_color: Hsla,
) {
    let (ax, ay) = anchor;
    let (tx, ty) = attach;
    if ![ax, ay, elbow_y, tx, ty].iter().all(|v| v.is_finite()) {
        return;
    }
    for ((x0, y0), (x1, y1)) in [
        ((ax, ay), (ax, elbow_y)),
        ((ax, elbow_y), (tx, elbow_y)),
        ((tx, elbow_y), (tx, ty)),
    ] {
        let len = (x1 - x0).abs() + (y1 - y0).abs();
        if len <= 1.0 {
            continue;
        }
        let mut d = 0.0_f32;
        while d <= len {
            let t = d / len;
            let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
            window.paint_quad(fill(
                Bounds::new(point(px(x - 1.0), px(y - 1.0)), size(px(2.0), px(2.0))),
                color,
            ));
            d += 6.0;
        }
    }
    window.paint_quad(fill(
        Bounds::new(point(px(ax - 2.5), px(ay - 2.5)), size(px(5.0), px(5.0))),
        anchor_color,
    ));
}

/// Wedge-tab badge: scan percent (or K files) while scanning, allocated size once settled.
fn tab_badge_text(tab: &ScanTabState) -> String {
    let Some(p) = tab.progress.as_ref() else {
        return "…".to_string();
    };
    if p.status != "scanning" {
        return format_bytes(p.bytes_alloc);
    }
    if tab.used_bytes > 0 {
        let pct = (p.bytes_alloc as f64 / tab.used_bytes as f64 * 100.0).clamp(0.0, 99.0);
        format!("{pct:.0}%")
    } else {
        format!("{}K", p.files_seen / 1000)
    }
}

/// Slider value to a detail level step.
fn lod_from_slider(value: f32) -> u8 {
    (value.round().max(0.0) as u8).clamp(LOD_MIN, LOD_MAX)
}

// =============================================================================
// Squarified Nested Treemap Layout Engine (Prunes < 2×2px, O(N) over LOD slice)
// =============================================================================

const SYNTH_PENDING_ID: u32 = u32::MAX - 1;
const SYNTH_REST_ID: u32 = u32::MAX - 2;
const MIN_TILE_AREA_PX2: f64 = 400.0;

/// Treemap inputs that stay fixed across one recursive layout pass.
#[derive(Clone, Copy)]
struct LayoutOpts {
    metric: SizeMetric,
    color_mode: ColorMode,
    ef: &'static Ef,
    expanded_dir: Option<u32>,
    pending_bytes: u64,
    lang: Lang,
}

struct LayoutCtx<'a> {
    tv: &'a TreeView,
    children: &'a HashMap<u32, Vec<u32>>,
    opts: LayoutOpts,
}

fn compute_squarified_layout(
    tv: &TreeView,
    width: f32,
    height: f32,
    opts: LayoutOpts,
    out: &mut Vec<TreemapRect>,
) {
    if tv.nodes.is_empty() || width < 4.0 || height < 4.0 {
        return;
    }
    let metric = opts.metric;
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for node in &tv.nodes {
        if node.id != 0 {
            children.entry(node.parent).or_default().push(node.id);
        }
    }
    for kids in children.values_mut() {
        kids.sort_unstable_by(|&a, &b| {
            node_size(&tv.nodes[b as usize], metric).cmp(&node_size(&tv.nodes[a as usize], metric))
        });
    }

    let ctx = LayoutCtx {
        tv,
        children: &children,
        opts,
    };
    layout_children_squarified(
        &ctx,
        0,
        [
            LAYOUT_PAD_LT,
            LAYOUT_PAD_LT,
            (width - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(0.0),
            (height - LAYOUT_PAD_LT - LAYOUT_PAD_RB).max(0.0),
        ],
        0,
        0,
        out,
    );
}

/// Squarifies `parent_id`'s children into `area` (`[x, y, w, h]`); the pending remainder only at depth 0.
fn layout_children_squarified(
    ctx: &LayoutCtx<'_>,
    parent_id: u32,
    area: [f32; 4],
    depth: u8,
    group: u16,
    out: &mut Vec<TreemapRect>,
) {
    let [x, y, w, h] = area;
    let LayoutCtx { tv, children, opts } = *ctx;
    let metric = opts.metric;
    let ef = opts.ef;
    let lang = opts.lang;
    if w < 2.0 || h < 2.0 || depth > 8 {
        return;
    }
    let Some(parent_node) = tv.nodes.get(parent_id as usize) else {
        return;
    };
    let kids = children.get(&parent_id);
    let all_items: Vec<(u32, f64)> = kids
        .map(|ks| {
            ks.iter()
                .filter_map(|&id| {
                    let sz = node_size(&tv.nodes[id as usize], metric) as f64;
                    (sz > 0.0).then_some((id, sz))
                })
                .collect()
        })
        .unwrap_or_default();

    let parent_sz = node_size(parent_node, metric) as f64;
    let effective_pending = if depth == 0 && opts.pending_bytes > 0 {
        opts.pending_bytes as f64
    } else {
        0.0
    };
    let area_denom = (parent_sz + effective_pending).max(1.0);
    let est_scale = (w as f64 * h as f64) / area_denom;

    let mut items: Vec<(u32, f64)> = all_items
        .iter()
        .copied()
        .filter(|&(_, sz)| sz * est_scale >= MIN_TILE_AREA_PX2)
        .collect();
    if items.is_empty() && !all_items.is_empty() {
        items.push(all_items[0]);
    }
    let kept_sum: f64 = items.iter().map(|(_, s)| *s).sum();
    let rest_sz = (parent_sz - kept_sum).max(0.0);
    if (parent_node.has_more || items.len() < all_items.len()) && rest_sz > parent_sz * 0.004 {
        items.push((SYNTH_REST_ID, rest_sz));
    }
    if effective_pending > 0.0 {
        items.push((SYNTH_PENDING_ID, effective_pending));
    }
    if items.is_empty() {
        return;
    }

    let total: f64 = items.iter().map(|(_, s)| *s).sum();
    if total <= 0.0 {
        return;
    }

    let parent_path = if parent_id == 0 {
        None
    } else {
        let p = reconstruct_node_path(tv, parent_id);
        (!p.is_empty()).then_some(p)
    };

    let mut rx = x;
    let mut ry = y;
    let mut rw = w;
    let mut rh = h;
    let mut rem_total = total;
    let mut idx = 0usize;

    while idx < items.len() && rw >= 2.0 && rh >= 2.0 && rem_total > 0.0 {
        let short_side = rw.min(rh) as f64;
        let area_scale = (rw as f64 * rh as f64) / rem_total;

        let mut row_end = idx + 1;
        let mut row_sum = items[idx].1;
        let mut best_worst = worst_aspect(&items[idx..row_end], row_sum, short_side, area_scale);

        while row_end < items.len() {
            let next_sum = row_sum + items[row_end].1;
            let cand_worst = worst_aspect(&items[idx..=row_end], next_sum, short_side, area_scale);
            if cand_worst <= best_worst {
                row_sum = next_sum;
                best_worst = cand_worst;
                row_end += 1;
            } else {
                break;
            }
        }

        let horizontal_strip = rw >= rh;
        let row_area = row_sum * area_scale;
        let strip_thick = if horizontal_strip {
            (row_area / rh as f64) as f32
        } else {
            (row_area / rw as f64) as f32
        };

        let mut cursor = if horizontal_strip { ry } else { rx };
        let gap = if depth == 0 { 1.5_f32 } else { 1.0_f32 };

        for &(nid, sz) in &items[idx..row_end] {
            let frac = (sz / row_sum) as f32;
            let (tx, ty, tw, th) = if horizontal_strip {
                let len = rh * frac;
                let res = (rx, cursor, strip_thick, len);
                cursor += len;
                res
            } else {
                let len = rw * frac;
                let res = (cursor, ry, len, strip_thick);
                cursor += len;
                res
            };

            let ix = tx + gap * 0.5;
            let iy = ty + gap * 0.5;
            let iw = tw - gap;
            let ih = th - gap;

            // Prune sub-pixel rectangles (< 2×2px) immediately so paint stays <= 0.4ms.
            if iw < 2.0 || ih < 2.0 {
                continue;
            }

            if nid == SYNTH_PENDING_ID {
                let sz_u64 = sz.round().max(0.0) as u64;
                let label = tf(lang, "扫描中…", "Scanning…");
                out.push(TreemapRect {
                    node_id: SYNTH_PENDING_ID,
                    kind: TileKind::Pending,
                    x: ix,
                    y: iy,
                    w: iw,
                    h: ih,
                    is_dir: false,
                    base_color: ef.band,
                    label: label.into(),
                    size_text: format_bytes(sz_u64).into(),
                    size_line: SharedString::default(),
                    center_line: spaced(label),
                    header_h: 0.0,
                    size_bytes: sz_u64,
                    file_count: 0,
                    target_path: None,
                    of_path: None,
                    // Only at depth 0: powers on after every real group.
                    group: all_items.len().min(usize::from(u16::MAX)) as u16,
                });
                continue;
            }

            if nid == SYNTH_REST_ID {
                let sz_u64 = sz.round().max(0.0) as u64;
                let label = tf(lang, "更小的项目", "Smaller items");
                let size_text = format_bytes(sz_u64);
                out.push(TreemapRect {
                    node_id: parent_id,
                    kind: TileKind::Rest,
                    x: ix,
                    y: iy,
                    w: iw,
                    h: ih,
                    is_dir: false,
                    base_color: ef.band_selected,
                    label: label.into(),
                    size_line: spaced(&size_text),
                    center_line: spaced(&format!("{label} · {size_text}")),
                    size_text: size_text.into(),
                    header_h: 0.0,
                    size_bytes: sz_u64,
                    file_count: 0,
                    target_path: None,
                    of_path: parent_path.clone(),
                    // Top-level remainder powers on after every real group; nested ones with their group.
                    group: if depth == 0 {
                        all_items.len().min(usize::from(u16::MAX)) as u16
                    } else {
                        group
                    },
                });
                continue;
            }

            let node = &tv.nodes[nid as usize];
            let is_dir = node.flags & FLAG_IS_DIR != 0;
            let is_agg = node.flags & FLAG_AGGREGATED != 0;
            let kind = if is_agg {
                TileKind::Agg
            } else if is_dir {
                TileKind::Dir
            } else {
                TileKind::File
            };

            // Single-child folder chain folding ("A › B › C") to eliminate nested empty header bands.
            let mut end_id = nid;
            let mut chain_names: Vec<&str> = Vec::new();
            if kind == TileKind::Dir {
                while let Some(ekids) = children.get(&end_id) {
                    if ekids.len() != 1 {
                        break;
                    }
                    let only_id = ekids[0];
                    let only_node = &tv.nodes[only_id as usize];
                    let end_sz = node_size(&tv.nodes[end_id as usize], metric);
                    let only_sz = node_size(only_node, metric);
                    let only_has_kids = children.get(&only_id).is_some_and(|v| !v.is_empty());
                    if (only_node.flags & FLAG_IS_DIR) == 0
                        || !only_has_kids
                        || (only_sz as f64) < (end_sz as f64) * 0.995
                    {
                        break;
                    }
                    chain_names.push(only_node.name.as_str());
                    end_id = only_id;
                    if chain_names.len() >= 4 {
                        break;
                    }
                }
            }

            let has_kids = children.get(&end_id).is_some_and(|v| !v.is_empty());
            let should_nest = kind == TileKind::Dir
                && has_kids
                && ((iw >= 48.0 && ih >= 38.0)
                    || (opts.expanded_dir == Some(nid) && iw >= 24.0 && ih >= 22.0));
            let header_h = if should_nest {
                if ih >= 44.0 { 17.0 } else { 14.0 }
            } else {
                0.0
            };

            // ponytail: linear position scan; top level is small
            let g = if depth == 0 {
                all_items.iter().position(|&(id, _)| id == nid).unwrap_or(0) as u16
            } else {
                group
            };
            let base_color = tile_fill(ef, &node.name, node.flags, depth, g, opts.color_mode);
            let label: SharedString = if !chain_names.is_empty() && should_nest {
                let mut combined = node.name.clone();
                for cn in &chain_names {
                    combined.push_str(" › ");
                    combined.push_str(cn);
                }
                combined.into()
            } else if is_dir && node.has_more && !should_nest {
                SharedString::from(format!("{} [+]", node.name))
            } else {
                SharedString::from(node.name.clone())
            };
            let sz_u64 = node_size(node, metric);
            let size_text = SharedString::from(format_bytes(sz_u64));
            // Only file and aggregate tiles paint a size line.
            let size_line = if is_dir { SharedString::default() } else { spaced(&size_text) };
            let target_path = if is_agg {
                None
            } else {
                let p = reconstruct_node_path(tv, if should_nest { end_id } else { nid });
                (!p.is_empty()).then_some(p)
            };

            out.push(TreemapRect {
                node_id: nid,
                kind,
                x: ix,
                y: iy,
                w: iw,
                h: ih,
                is_dir,
                base_color,
                label,
                size_text,
                size_line,
                center_line: SharedString::default(),
                header_h,
                size_bytes: sz_u64,
                file_count: node.file_count,
                target_path,
                of_path: parent_path.clone(),
                group: g,
            });

            if should_nest {
                let pad = 2.0;
                layout_children_squarified(
                    ctx,
                    end_id,
                    [
                        ix + pad,
                        iy + header_h + 1.0,
                        (iw - pad * 2.0).max(0.0),
                        (ih - header_h - pad - 1.0).max(0.0),
                    ],
                    depth + 1,
                    g,
                    out,
                );
            }
        }

        if horizontal_strip {
            rx += strip_thick;
            rw = (rw - strip_thick).max(0.0);
        } else {
            ry += strip_thick;
            rh = (rh - strip_thick).max(0.0);
        }
        rem_total -= row_sum;
        idx = row_end;
    }
}

#[inline]
fn worst_aspect(row: &[(u32, f64)], row_sum: f64, side: f64, area_scale: f64) -> f64 {
    if row.is_empty() || row_sum <= 0.0 || side <= 1e-6 || area_scale <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = side * side;
    let sum_a = row_sum * area_scale;
    let sum_a2 = sum_a * sum_a;
    let mut max_a = 0.0_f64;
    let mut min_a = f64::INFINITY;
    for &(_, sz) in row {
        let a = sz * area_scale;
        if a > max_a {
            max_a = a;
        }
        if a < min_a {
            min_a = a;
        }
    }
    if min_a <= 1e-9 {
        return f64::INFINITY;
    }
    ((s2 * max_a) / sum_a2).max(sum_a2 / (s2 * min_a))
}

#[inline]
fn node_size(node: &TreeNode, metric: SizeMetric) -> u64 {
    match metric {
        SizeMetric::Alloc => node.alloc_size,
        SizeMetric::Logical => node.logical_size,
    }
}

#[inline]
fn item_size(item: &ItemRow, metric: SizeMetric) -> u64 {
    match metric {
        SizeMetric::Alloc => item.alloc_size,
        SizeMetric::Logical => item.logical_size,
    }
}

fn format_bytes_compact(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else if (val - val.round()).abs() < 0.05 {
        format!("{:.0} {}", val.round(), UNITS[idx])
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

/// Opens a directory directly inside Windows Explorer (blocking, run on Tokio blocking pool).
fn open_folder_blocking(path: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let p = path.trim();
        if p.is_empty() {
            return Err("路径为空".into());
        }
        if p.contains('"') || p.chars().any(|c| c.is_control()) {
            return Err("路径包含非法字符".into());
        }
        if !std::path::Path::new(p).exists() {
            return Err("目标目录不存在".into());
        }
        std::process::Command::new("explorer.exe")
            .arg(p)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| format!("打开文件夹失败: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        Err("unsupported platform".into())
    }
}

fn paint_rect_outline(window: &mut Window, b: Bounds<Pixels>, stroke: f32, color: Hsla) {
    let x = b.origin.x;
    let y = b.origin.y;
    let w = b.size.width;
    let h = b.size.height;
    let s = px(stroke);
    window.paint_quad(fill(Bounds::new(point(x, y), size(w, s)), color));
    window.paint_quad(fill(
        Bounds::new(point(x, y + h - s), size(w, s)),
        color,
    ));
    window.paint_quad(fill(Bounds::new(point(x, y), size(s, h)), color));
    window.paint_quad(fill(
        Bounds::new(point(x + w - s, y), size(s, h)),
        color,
    ));
}

fn reconstruct_node_path(tv: &TreeView, node_id: u32) -> String {
    if let Some(node) = tv.nodes.get(node_id as usize) {
        if let Some(ref p) = node.path {
            return p.clone();
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    let mut cur = node_id;
    let mut guard = 0usize;
    while guard < 64 {
        guard += 1;
        let Some(node) = tv.nodes.get(cur as usize) else {
            break;
        };
        if let Some(ref p) = node.path {
            parts.push(p.as_str());
            break;
        }
        parts.push(node.name.as_str());
        if node.parent == cur {
            break;
        }
        cur = node.parent;
    }
    parts.reverse();
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            out.push_str(part);
        } else {
            if !out.ends_with('\\') {
                out.push('\\');
            }
            out.push_str(part);
        }
    }
    out
}

fn split_breadcrumbs(root: &str, current: &str) -> Vec<(String, String)> {
    let root_clean = if root.ends_with('\\') {
        root.to_string()
    } else {
        format!("{root}\\")
    };
    let mut crumbs = vec![(root_clean.clone(), root_clean.clone())];
    let cur_trim = current.trim_end_matches('\\');
    let root_trim = root_clean.trim_end_matches('\\');
    if cur_trim.len() > root_trim.len()
        && cur_trim[..root_trim.len()].eq_ignore_ascii_case(root_trim)
    {
        let rest = cur_trim[root_trim.len()..].trim_start_matches('\\');
        let mut acc = root_trim.to_string();
        for seg in rest.split('\\').filter(|s| !s.is_empty()) {
            acc.push('\\');
            acc.push_str(seg);
            crumbs.push((seg.to_string(), acc.clone()));
        }
    }
    crumbs
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else if val >= 100.0 {
        format!("{val:.1} {}", UNITS[idx])
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

const BYTE_UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// `bytes` in its display unit: the value and its index into `BYTE_UNITS`.
fn bytes_in_unit(bytes: u64) -> (f64, usize) {
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < BYTE_UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    (val, idx)
}

/// Number text of a value in `BYTE_UNITS[idx]`.
fn unit_num_text(val: f64, idx: usize) -> String {
    if idx == 0 || val >= 100.0 {
        format!("{val:.0}")
    } else if idx >= 4 {
        format!("{val:.2}")
    } else {
        format!("{val:.1}")
    }
}

fn split_bytes_num_unit(bytes: u64) -> (String, &'static str) {
    let (val, idx) = bytes_in_unit(bytes);
    (unit_num_text(val, idx), BYTE_UNITS[idx])
}

/// G3 telemetry glide of a value in display units (small enough for the glide's f32): the exact
/// `target` once at rest.
fn glide_shown(id: impl Into<ElementId>, target: f64, window: &mut Window, cx: &mut App) -> f64 {
    let shown = motion::glide(id, target as f32, window, cx);
    if shown == target as f32 { target } else { f64::from(shown) }
}

/// The system volume's drive letter (`%SystemDrive%`, read once).
fn system_drive() -> &'static str {
    static DRIVE: OnceLock<String> = OnceLock::new();
    DRIVE.get_or_init(|| std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string()))
}

/// Element-id key of a side-list row, derived from the item it shows.
fn row_key(name: &str, path: Option<&str>) -> u64 {
    let mut h = DefaultHasher::new();
    (name, path).hash(&mut h);
    h.finish()
}

fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_drive_towers_are_symmetric_and_vertical() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(858.0), px(732.0)));
        let positions: Vec<(f32, f32)> = (0..4).map(|i| volume_world_position(i, 4)).collect();
        let mean_x = positions.iter().map(|(x, _)| *x).sum::<f32>() / 4.0;
        assert!(mean_x.abs() < 1e-5, "4-tower layout must be centered around x=0");

        for (foc_x, foc_z) in &positions {
            let anim = TerrainAnimFrame {
                cam_pan_x: foc_x * 0.14,
                cam_d_yaw: (-foc_x * 2.5).to_radians(),
                zone_cx: *foc_x,
                zone_cz: *foc_z,
                towers: Vec::new(),
            };
            let (cam, _) = storage_terrain_camera(bounds, &anim);
            for &(wx, wz) in &positions {
                for dx in [-0.44_f32, 0.0, 0.44] {
                    for dz in [-0.44_f32, 0.0, 0.44] {
                        let p0 = cam.project(Vec3::new(wx + dx, 0.0, wz + dz)).0;
                        let p1 = cam.project(Vec3::new(wx + dx, 2.2, wz + dz)).0;
                        let dx_px = (Into::<f32>::into(p1.x) - Into::<f32>::into(p0.x)).abs();
                        let dy_px = (Into::<f32>::into(p1.y) - Into::<f32>::into(p0.y)).abs();
                        let tilt_deg = dx_px.atan2(dy_px).to_degrees();
                        assert!(
                            tilt_deg < 0.8,
                            "tower ({wx}, {wz}) corner ({dx}, {dz}) tilted {tilt_deg:.3}° >= 0.8°"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn tile_fill_follows_flags_depth_and_mode() {
        let ef = Ef::dark();
        assert_eq!(tile_fill(ef, "x", FLAG_DENIED | FLAG_IS_DIR, 0, 0, ColorMode::Group), ef.danger_deep);
        assert_eq!(tile_fill(ef, "x", FLAG_AGGREGATED, 1, 0, ColorMode::FileType), ef.band_selected);
        assert_eq!(tile_fill(ef, "dir", FLAG_IS_DIR, 0, 0, ColorMode::Cushion), ef.band_selected);
        assert_eq!(tile_fill(ef, "dir", FLAG_IS_DIR, 1, 0, ColorMode::Cushion), ef.control_pressed);
        assert_eq!(tile_fill(ef, "a.txt", 0, 0, 0, ColorMode::Group), ef.data.alpha(HUE_FILL_A));
        assert_eq!(tile_fill(ef, "a.txt", 0, 3, 1, ColorMode::Group), ef.nature.alpha(HUE_FILL_A_SOFT));
        assert_eq!(tile_fill(ef, "d", FLAG_IS_DIR, 0, 2, ColorMode::Group), ef.fire.alpha(HUE_FILL_A_SOFT));
        assert_eq!(tile_fill(ef, "d", FLAG_IS_DIR, 1, 9, ColorMode::Group), ef.fire.alpha(DIR_DEEP_A));
        assert_eq!(tile_fill(ef, "Game.PAK", 0, 0, 0, ColorMode::FileType), ef.powersave.alpha(HUE_FILL_A));
        assert_eq!(tile_fill(ef, "clip.mkv", 0, 0, 0, ColorMode::FileType), ef.ice.alpha(HUE_FILL_A));
        assert_eq!(tile_fill(ef, "notes", 0, 0, 0, ColorMode::FileType), ef.control);
        assert_eq!(tile_fill(ef, "a", 0, 4, 0, ColorMode::Cushion), ef.notice.alpha(HUE_FILL_A_SOFT));
        assert_eq!(tile_fill(ef, "a", 0, 5, 0, ColorMode::Cushion), ef.fire.alpha(HUE_FILL_A_SOFT));
    }

    #[test]
    fn zoom_map_identities() {
        let approx = |a: [f32; 4], b: [f32; 4]| {
            for i in 0..4 {
                assert!(
                    (a[i] - b[i]).abs() < 1e-3,
                    "component {i}: {} != {}",
                    a[i],
                    b[i]
                );
            }
        };
        let l = [14.0, 14.0, 778.0, 578.0];
        let anchor = [100.0, 80.0, 200.0, 150.0];
        let p = [42.0, 88.0, 120.0, 64.0];

        // map(p, a, a) == p
        approx(map(p, l, l), p);

        // IN at e = 1: R = map(anchor, anchor, L) == L, and new layer maps to identity.
        let v_in = lerp4(l, anchor, 1.0);
        let r_in = map(anchor, v_in, l);
        approx(r_in, l);
        approx(map(p, l, r_in), p);

        // OUT at e = 1: V == L_new gives identity.
        let v_out = lerp4(anchor, l, 1.0);
        approx(v_out, l);
        approx(map(p, v_out, l), p);
    }

    #[test]
    fn layout_morph_matches_by_path_and_staggers_new_tiles() {
        let tile = |kind: TileKind, path: &str, x: f32, group: u16| TreemapRect {
            node_id: 1,
            kind,
            x,
            y: 20.0,
            w: 50.0,
            h: 40.0,
            is_dir: kind == TileKind::Dir,
            base_color: Ef::dark().band,
            label: SharedString::default(),
            size_text: SharedString::default(),
            size_line: SharedString::default(),
            center_line: SharedString::default(),
            header_h: 0.0,
            size_bytes: 1,
            file_count: 0,
            target_path: Some(path.to_string()),
            of_path: None,
            group,
        };
        let old = [tile(TileKind::Dir, "C:\\A", 10.0, 1)];
        // Same path moved (and node ids may differ between trees), plus three new tiles.
        let new = [
            tile(TileKind::Dir, "C:\\B", 0.0, 0),
            tile(TileKind::Dir, "C:\\A", 90.0, 1),
            tile(TileKind::File, "C:\\A", 0.0, 1),
            tile(TileKind::File, "C:\\B\\x", 0.0, 0),
        ];
        let m = build_layout_morph(&old, (400.0, 300.0), &new, (800.0, 300.0));
        assert_eq!(m.from[1], Some([20.0, 20.0, 100.0, 40.0]), "old position scaled to the new width");
        assert_eq!(m.from[0], None);
        assert_eq!(m.from[2], None, "same path but another kind is a new tile");
        assert_eq!(m.appear_at[1], 0.0);
        assert_eq!(m.appear_at[0], m.appear_at[3], "one group powers on together");
        assert!(m.appear_at[0] < m.appear_at[2], "larger group (lower rank) powers on first");
        // First result of a scan: every tile powers on.
        let first = build_layout_morph(&[], (0.0, 0.0), &new, (800.0, 300.0));
        assert!(first.from.iter().all(Option::is_none));
    }

    #[test]
    fn same_path_ignores_case_and_trailing_slash() {
        assert!(same_path("C:\\Users\\", "c:\\users"));
        assert!(!same_path("C:\\a", "C:\\ab"));
    }

    #[test]
    fn lod_from_slider_rounds_and_clamps() {
        assert_eq!(lod_from_slider(3.4), 3);
        assert_eq!(lod_from_slider(3.6), 4);
        assert_eq!(lod_from_slider(-2.0), LOD_MIN);
        assert_eq!(lod_from_slider(40.0), LOD_MAX);
        assert_eq!(lod_from_slider(f32::NAN), LOD_MIN);
    }

    #[test]
    fn tab_badge_shows_percent_files_or_size() {
        let progress = |status: &str| ScanProgress {
            scan_id: "C:".into(),
            root: "C:\\".into(),
            status: status.into(),
            files_seen: 12_345,
            dirs_seen: 0,
            bytes_alloc: 2048,
            bytes_logical: 0,
            skipped: 0,
            node_count: 0,
            generation: 0,
            truncated: false,
            disconnected: false,
            current_path: String::new(),
            elapsed_ms: 0,
            error: None,
        };
        let mut tab = ScanTabState {
            scan_id: "C:".into(),
            letter: "C:".into(),
            label: String::new(),
            root: "C:\\".into(),
            used_bytes: 4096,
            progress: None,
            tree: None,
            tree_seq: 0,
            top_items: Vec::new(),
            focus_path: None,
            drill_stack: Vec::new(),
            selected_node: None,
            selected_path: None,
            expanded_dir: None,
            last_pulled_gen: 0,
            last_ui_tick: None,
            tree_in_flight: false,
        };
        assert_eq!(tab_badge_text(&tab), "…");
        tab.progress = Some(progress("scanning"));
        assert_eq!(tab_badge_text(&tab), "50%");
        tab.used_bytes = 0;
        assert_eq!(tab_badge_text(&tab), "12K");
        tab.progress = Some(progress("done"));
        assert_eq!(tab_badge_text(&tab), format_bytes(2048));
    }
}
