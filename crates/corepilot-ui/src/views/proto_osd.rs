//! Game OSD WYSIWYG Live Designer & Foldable Taskbar Monitor Studio (`PROTOCOLS // 01`).
//!
//! Covers:
//! - Mode controls (`enabled`, `desktop_mode`, `inject`) + live `store::explain_osd` diagnosis
//! - Interactive 16:9 WYSIWYG Live Monitor Preview drawing the real in-game HUD (`hud::build`
//!   over live snapshots) and pointer-draggable free positioning when `position == Free`
//! - Anti-cheat safety callout + live `OverlayStatus` + scrollable Game Library (Steam/Epic/GOG)
//! - White / Blacklist target manager (`osd_targets`) with manual input, native `.exe` file
//!   picker, running-process picker modal, and inline per-target `OsdConfigPatch` override editor
//! - Style & Layout controls (Horizontal/Vertical, 7-way position, Free X/Y, Scale, Opacity,
//!   Rounded, OLED anti burn-in)
//! - Foldable Taskbar Monitor designer (`tb_*`: single-line, left/right dock, offset, custom
//!   layout, independent `tb_metrics` reorder, custom colors + presets + 4 warn/crit thresholds)
//! - 6-Category 23-Metric OSD Matrix (`FPS`/`CPU`/`GPU`/`RAM`/`DISK`/`NET`).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use corepilot_core::fps;
use corepilot_core::game_library::{self, GameEntry};
use corepilot_core::gpu;
use corepilot_core::overlay::GraphicsApi;
use corepilot_core::overlay_inject::{self, OverlayMode, OverlayStatus};
use corepilot_core::sampler;
use corepilot_core::store::{
    self, ListKind, OsdCategory, OsdConfig, OsdConfigPatch, OsdPosition, OsdStyle, OsdTarget,
    OsdVisibilityKind, RecordTarget,
};
use corepilot_core::{CoreEvent, StoreSection, ui_visibility, win_util};
use corepilot_osd_ipc::hud::{self, HudCmd, HudFont, HudFrame, HudMeasure};
use corepilot_osd_ipc::{OsdSharedBlock, anchor};
use corepilot_theme::ef::motion::SwapDir;
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChip, EfDialog, EfDivider, EfDropdown,
    EfEmpty, EfHazardBanner, EfIconButton, EfInput, EfPanel, EfPlate, EfProgress, EfReadout,
    EfSectionTitle, EfSegmented, EfSlider, EfStepper, EfSwatch, EfTab, EfTableRow, EfTabs, EfText,
    EfToggle, EfTone, IconButtonKind, PlateSize, ProgressKind, TabsKind, ef_text, motion, shape,
};
use corepilot_theme::{EndfieldIcon, Lang, endfield_icon, tf, tf_string};
use gpui_kit::base::{POPUP_PRIORITY, h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, ClickEvent, Context, CursorStyle, Div,
    ElementId, Entity, FocusHandle, Font, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _,
    PathBuilder, Pixels, Point, Render, ShapedLine, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TextAlign, TextRun, Window,
    anchored, canvas, deferred, div, fill, font, outline, point, px, size,
};

use crate::app_model::CorePilotGlobal;

struct BgGuard(Option<Box<dyn FnOnce()>>);
impl Drop for BgGuard {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

struct MetricSpec {
    key: &'static str,
    cat: OsdCategory,
    zh: &'static str,
    en: &'static str,
}

const ALL_METRICS: &[MetricSpec] = &[
    // FPS (4)
    MetricSpec { key: "fps", cat: OsdCategory::Fps, zh: "实时帧率", en: "FPS" },
    MetricSpec { key: "fps.low1", cat: OsdCategory::Fps, zh: "1% Low", en: "1% Low" },
    MetricSpec { key: "fps.low01", cat: OsdCategory::Fps, zh: "0.1% Low", en: "0.1% Low" },
    MetricSpec { key: "fps.frametime", cat: OsdCategory::Fps, zh: "帧生成时间", en: "Frametime" },
    // CPU (4)
    MetricSpec { key: "cpu.util", cat: OsdCategory::Cpu, zh: "CPU 占用", en: "CPU Load" },
    MetricSpec { key: "cpu.temp", cat: OsdCategory::Cpu, zh: "CPU 温度", en: "CPU Temp" },
    MetricSpec { key: "cpu.power", cat: OsdCategory::Cpu, zh: "CPU 功耗", en: "CPU Power" },
    MetricSpec { key: "cpu.freq", cat: OsdCategory::Cpu, zh: "CPU 频率", en: "CPU Clock" },
    // GPU (8)
    MetricSpec { key: "gpu.util", cat: OsdCategory::Gpu, zh: "GPU 占用", en: "GPU Load" },
    MetricSpec { key: "gpu.temp", cat: OsdCategory::Gpu, zh: "GPU 温度", en: "GPU Temp" },
    MetricSpec { key: "gpu.power", cat: OsdCategory::Gpu, zh: "GPU 功耗", en: "GPU Power" },
    MetricSpec { key: "gpu.coreClock", cat: OsdCategory::Gpu, zh: "核心频率", en: "Core Clock" },
    MetricSpec { key: "gpu.memClock", cat: OsdCategory::Gpu, zh: "显存频率", en: "Mem Clock" },
    MetricSpec { key: "gpu.fan", cat: OsdCategory::Gpu, zh: "GPU 风扇", en: "GPU Fan" },
    MetricSpec { key: "gpu.vramPct", cat: OsdCategory::Gpu, zh: "显存占比", en: "VRAM %" },
    MetricSpec { key: "gpu.vramUsed", cat: OsdCategory::Gpu, zh: "已用显存", en: "VRAM Used" },
    // RAM (2)
    MetricSpec { key: "mem.util", cat: OsdCategory::Mem, zh: "内存占比", en: "RAM %" },
    MetricSpec { key: "mem.used", cat: OsdCategory::Mem, zh: "已用内存", en: "RAM Used" },
    // DISK (3)
    MetricSpec { key: "disk.util", cat: OsdCategory::Disk, zh: "硬盘活动", en: "Disk Busy" },
    MetricSpec { key: "disk.read", cat: OsdCategory::Disk, zh: "读取速率", en: "Disk Read" },
    MetricSpec { key: "disk.write", cat: OsdCategory::Disk, zh: "写入速率", en: "Disk Write" },
    // NET (2)
    MetricSpec { key: "net.up", cat: OsdCategory::Net, zh: "上传速率", en: "Net Up" },
    MetricSpec { key: "net.down", cat: OsdCategory::Net, zh: "下载速率", en: "Net Down" },
];

const CATS: [(OsdCategory, &str, &str); 6] = [
    (OsdCategory::Fps, "FPS 帧率", "FPS"),
    (OsdCategory::Cpu, "CPU 处理器", "CPU"),
    (OsdCategory::Gpu, "GPU 显卡", "GPU"),
    (OsdCategory::Mem, "内存 RAM", "RAM"),
    (OsdCategory::Disk, "硬盘 DISK", "DISK"),
    (OsdCategory::Net, "网络 NET", "NET"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum TbColorSlot {
    Bg,
    Label,
    Safe,
    Warn,
    Crit,
    ThemeFps,
    ThemeCpu,
    ThemeGpu,
    ThemeMem,
    ThemeDisk,
    ThemeNet,
}

impl TbColorSlot {
    const ALL: [Self; 11] = [
        Self::Bg,
        Self::Label,
        Self::Safe,
        Self::Warn,
        Self::Crit,
        Self::ThemeFps,
        Self::ThemeCpu,
        Self::ThemeGpu,
        Self::ThemeMem,
        Self::ThemeDisk,
        Self::ThemeNet,
    ];

    fn is_device_override(self) -> bool {
        matches!(
            self,
            Self::ThemeFps
                | Self::ThemeCpu
                | Self::ThemeGpu
                | Self::ThemeMem
                | Self::ThemeDisk
                | Self::ThemeNet
        )
    }

    fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Bg => tf(lang, "背景色", "BG"),
            Self::Label => tf(lang, "标签色", "LABEL"),
            Self::Safe => tf(lang, "正常值", "SAFE"),
            Self::Warn => tf(lang, "警告值", "WARN"),
            Self::Crit => tf(lang, "高危值", "CRIT"),
            Self::ThemeFps => "FPS",
            Self::ThemeCpu => "CPU",
            Self::ThemeGpu => "GPU",
            Self::ThemeMem => "RAM",
            Self::ThemeDisk => "DISK",
            Self::ThemeNet => "NET",
        }
    }

    fn get<'a>(self, cfg: &'a OsdConfig, theme_style: &str) -> &'a str {
        match self {
            Self::Bg => &cfg.tb_bg,
            Self::Label => &cfg.tb_label,
            Self::Safe => &cfg.tb_safe,
            Self::Warn => &cfg.tb_warn,
            Self::Crit => &cfg.tb_crit,
            Self::ThemeFps => cfg
                .tb_theme_fps
                .as_deref()
                .unwrap_or_else(|| store::osd_palette_for(theme_style).fps),
            Self::ThemeCpu => cfg
                .tb_theme_cpu
                .as_deref()
                .unwrap_or_else(|| store::osd_palette_for(theme_style).cpu),
            Self::ThemeGpu => cfg
                .tb_theme_gpu
                .as_deref()
                .unwrap_or_else(|| store::osd_palette_for(theme_style).gpu),
            Self::ThemeMem => cfg
                .tb_theme_mem
                .as_deref()
                .unwrap_or_else(|| store::osd_palette_for(theme_style).mem),
            Self::ThemeDisk => cfg
                .tb_theme_disk
                .as_deref()
                .unwrap_or_else(|| store::osd_palette_for(theme_style).disk),
            Self::ThemeNet => cfg
                .tb_theme_net
                .as_deref()
                .unwrap_or_else(|| store::osd_palette_for(theme_style).net),
        }
    }

    fn is_custom(self, cfg: &OsdConfig) -> bool {
        match self {
            Self::ThemeFps => cfg.tb_theme_fps.is_some(),
            Self::ThemeCpu => cfg.tb_theme_cpu.is_some(),
            Self::ThemeGpu => cfg.tb_theme_gpu.is_some(),
            Self::ThemeMem => cfg.tb_theme_mem.is_some(),
            Self::ThemeDisk => cfg.tb_theme_disk.is_some(),
            Self::ThemeNet => cfg.tb_theme_net.is_some(),
            _ => false,
        }
    }

    fn set(self, cfg: &mut OsdConfig, hex: String) {
        match self {
            Self::Bg => cfg.tb_bg = hex,
            Self::Label => cfg.tb_label = hex,
            Self::Safe => cfg.tb_safe = hex,
            Self::Warn => cfg.tb_warn = hex,
            Self::Crit => cfg.tb_crit = hex,
            Self::ThemeFps => cfg.tb_theme_fps = Some(hex),
            Self::ThemeCpu => cfg.tb_theme_cpu = Some(hex),
            Self::ThemeGpu => cfg.tb_theme_gpu = Some(hex),
            Self::ThemeMem => cfg.tb_theme_mem = Some(hex),
            Self::ThemeDisk => cfg.tb_theme_disk = Some(hex),
            Self::ThemeNet => cfg.tb_theme_net = Some(hex),
        }
    }

    fn clear_override(self, cfg: &mut OsdConfig) {
        match self {
            Self::ThemeFps => cfg.tb_theme_fps = None,
            Self::ThemeCpu => cfg.tb_theme_cpu = None,
            Self::ThemeGpu => cfg.tb_theme_gpu = None,
            Self::ThemeMem => cfg.tb_theme_mem = None,
            Self::ThemeDisk => cfg.tb_theme_disk = None,
            Self::ThemeNet => cfg.tb_theme_net = None,
            _ => {}
        }
    }
}

const COLOR_PRESETS: [&str; 10] = [
    "#0B0F16", "#141414", "#F2F3EE", "#FFFA00", "#00FFA2", "#22A6F2", "#008040", "#B57500",
    "#F97501", "#E5383B",
];

const OSD_PALETTE_STYLES: [(&str, &str, &str); 7] = [
    ("endfield", "终末地黄", "ENDFIELD"),
    ("graphite", "石墨暖金", "GRAPHITE"),
    ("cyberpunk", "赛博霓虹", "CYBERPUNK"),
    ("midnight", "午夜紫光", "MIDNIGHT"),
    ("terminal", "终端翠绿", "TERMINAL"),
    ("porcelain", "冷瓷冰蓝", "PORCELAIN"),
    ("sandstone", "砂岩琥珀", "SANDSTONE"),
];

/// OSD anchors in dropdown order; the first six (English codes) are the per-game override options.
const ANCHORS: [(OsdPosition, &str, &str); 7] = [
    (OsdPosition::Tl, "左上", "TL"),
    (OsdPosition::Tc, "中上", "TC"),
    (OsdPosition::Tr, "右上", "TR"),
    (OsdPosition::Bl, "左下", "BL"),
    (OsdPosition::Bc, "中下", "BC"),
    (OsdPosition::Br, "右下", "BR"),
    (OsdPosition::Free, "自由拖动", "FREE"),
];
const OVERRIDE_ANCHORS: usize = 6;

/// Virtual-list item heights: a 44 px compact plate plus 6 px gap, and a 36 px table row.
const TARGET_ROW_H: f32 = 50.0;
const GAME_ROW_H: f32 = 36.0;

/// The 16:9 preview viewport, px: its size before the page has been laid out once and its
/// narrowest, and the widest it grows to on a wide window.
const PREVIEW_W: f32 = 512.0;
const PREVIEW_H: f32 = 288.0;
const PREVIEW_MAX_W: f32 = 600.0;
/// Room the viewport keeps on each side of a HUD it had to shrink, px.
const PREVIEW_PAD: f32 = 12.0;

/// The HUD frame the preview replays, with one shaped line per `HudCmd::Text` in command order.
/// The placement stage: the window goes fullscreen and the HUD is drawn at its real size on a
/// monitor-sized scene, dragged to its place; near an anchor's place it snaps to that anchor.
struct Stage {
    /// The window was not fullscreen before: it goes back on close.
    unfullscreen: bool,
    /// Viewport size as of the last render, px.
    size: (f32, f32),
    /// Pointer minus the plate's top-left at the press, px.
    grab: (f32, f32),
}

/// Distance from an anchor's place within which a dragged plate takes that anchor, px.
const SNAP: f32 = 24.0;

#[derive(Default)]
struct HudPreview {
    frame: HudFrame,
    lines: Vec<ShapedLine>,
    /// Scale the frame was built at, and its share of the configured scale: below 1 when the
    /// HUD is wider than the viewport and was built smaller so the whole of it shows.
    scale: f32,
    fit: f32,
}

pub struct ProtoOsdView {
    osd: OsdConfig,
    targets: Vec<OsdTarget>,
    target_sizes: Rc<Vec<Size<Pixels>>>,
    targets_scroll: VirtualListScrollHandle,
    record_targets: Vec<RecordTarget>,
    theme_style: String,
    overlay_status: Option<OverlayStatus>,
    overlay_busy: bool,
    overlay_msg: Option<(SharedString, bool)>,
    /// Bumped per overlay probe result: the result banner swaps in keyed by it.
    overlay_msg_seq: u64,
    // Game library virtualization
    games: Vec<GameEntry>,
    game_sizes: Rc<Vec<Size<Pixels>>>,
    games_scroll: VirtualListScrollHandle,
    games_loading: bool,
    /// Bumped per finished scan: the games area swaps in keyed by it.
    games_epoch: u64,

    // Metric category filter tab (None = All 6 categories)
    active_metric_cat: Option<OsdCategory>,
    metric_cat_seq: u64,

    // Target management
    /// Bumped when a target is added or removed: the list swaps in keyed by it (G3 insert / remove).
    targets_rev: u64,
    target_input: Entity<InputState>,
    editing_target: Option<String>,
    picking_exe: bool,
    show_proc_modal: bool,
    proc_filter: Entity<InputState>,
    running_exes: Vec<String>,

    // WYSIWYG interactive preview: the real HUD frame and drag state
    hud: Rc<HudPreview>,
    /// The settings changed since `hud` was built: the next render rebuilds it.
    hud_stale: bool,
    preview_bounds: Rc<RefCell<Bounds<Pixels>>>,
    /// The placement stage a click on the preview opens, while it is open.
    stage: Option<Stage>,
    stage_focus: FocusHandle,
    /// The HUD on the stage follows the pointer (no slide).
    dragging_preview: bool,
    last_metrics_gen: u64,
    last_sensors_gen: u64,

    // Taskbar foldable designer & OSD hotkey state
    tb_expanded: bool,
    active_color_slot: TbColorSlot,
    color_hex_input: Entity<InputState>,
    hotkey_input: Entity<InputState>,

    /// The view is shown; the preview poll parks while false.
    active: bool,
    /// Wakes the parked preview poll on activation.
    wake: async_channel::Sender<()>,
    _subs: Vec<Subscription>,
    _event_task: Task<()>,
    _preview_task: Task<()>,
    _games_task: Option<Task<()>>,
    _picker_task: Option<Task<()>>,
    _overlay_task: Option<Task<()>>,
}

impl ProtoOsdView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let osd = rt.osd_config();
        let targets = rt.osd_targets().targets;
        let record_targets = rt.record_targets().targets;
        let theme_style = rt.settings().theme_style;
        let overlay_status = rt.session_state().overlay_status;

        // The preview draws the HUD in its own Rajdhani faces (60-ingame-hud.md H5); `main`
        // registers them at startup.

        // Placeholders are drawn by `EfInput`.
        let target_input = cx.new(|cx| InputState::new(window, cx));
        let proc_filter = cx.new(|cx| InputState::new(window, cx));
        let color_hex_input =
            cx.new(|cx| InputState::new(window, cx).default_value(osd.tb_bg.clone()));
        let hotkey_input =
            cx.new(|cx| InputState::new(window, cx).default_value(osd.osd_hotkey.clone()));

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &target_input,
            window,
            |this, _state, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_manual_target(ListKind::White, window, cx);
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &proc_filter,
            window,
            |_this, _state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &color_hex_input,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let raw = state.read(cx).value().trim().to_string();
                    let slot = this.active_color_slot;
                    if is_valid_hex(&raw) && raw != slot.get(&this.osd, &this.theme_style) {
                        this.set_tb_color(slot, raw, cx);
                    }
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &hotkey_input,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let raw = state.read(cx).value().trim().to_string();
                    if !raw.is_empty() && raw != this.osd.osd_hotkey {
                        this.update_osd(cx, |c| c.osd_hotkey = raw);
                    }
                }
            },
        ));

        // Event bridge for store changes & OverlayStatusChanged
        let (tx, rx) = async_channel::bounded::<CoreEvent>(32);
        let mut bcast = rt.subscribe_events();
        let bg_handle = rt.spawn_bg(async move {
            loop {
                match bcast.recv().await {
                    Ok(
                        ev @ (CoreEvent::OverlayStatusChanged(_)
                        | CoreEvent::StoreChanged(
                            StoreSection::Osd
                                | StoreSection::OsdTargets
                                | StoreSection::RecordTargets
                                | StoreSection::Settings,
                        )),
                    ) => {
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
        let guard = BgGuard(Some(Box::new(move || bg_handle.abort())));
        let event_task = cx.spawn_in(window, async move |this, cx| {
            let _keep = guard;
            while let Ok(ev) = rx.recv().await {
                let ok = this.update_in(cx, |view, _window, cx| {
                    let rt = CorePilotGlobal::runtime(cx);
                    // Echoes of this view's own writes change nothing: no re-render.
                    let changed = match ev {
                        CoreEvent::OverlayStatusChanged(st) => set_if_changed(&mut view.overlay_status, st),
                        CoreEvent::StoreChanged(StoreSection::Osd) => {
                            let changed = set_if_changed(&mut view.osd, rt.osd_config());
                            view.hud_stale |= changed;
                            changed
                        }
                        CoreEvent::StoreChanged(StoreSection::OsdTargets) => {
                            let next = rt.osd_targets().targets;
                            let changed = next != view.targets;
                            if changed {
                                view.set_targets(next);
                            }
                            changed
                        }
                        CoreEvent::StoreChanged(StoreSection::RecordTargets) => {
                            set_if_changed(&mut view.record_targets, rt.record_targets().targets)
                        }
                        CoreEvent::StoreChanged(StoreSection::Settings) => {
                            let changed = set_if_changed(&mut view.theme_style, rt.settings().theme_style);
                            view.hud_stale |= changed;
                            changed
                        }
                        _ => false,
                    };
                    if changed {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        });

        // Generation-gated live preview: parks while inactive, skips while occluded, and repaints
        // only when the rebuilt HUD differs.
        let (wake, wake_rx) = async_channel::bounded::<()>(1);
        let preview_task = cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(active) = this.read_with(cx, |view, _| view.active) else {
                    break;
                };
                if !active {
                    // Parked until `set_active(true)`; the sender drops with the view.
                    if wake_rx.recv().await.is_err() {
                        break;
                    }
                    continue;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                if ui_visibility::ui_occluded() {
                    continue;
                }
                let mg = sampler::metrics_generation();
                let sg = sampler::sensors_generation();
                let ok = this.update_in(cx, |view, window, cx| {
                    if view.active && (mg != view.last_metrics_gen || sg != view.last_sensors_gen) {
                        view.last_metrics_gen = mg;
                        view.last_sensors_gen = sg;
                        if view.rebuild_hud(window) {
                            cx.notify();
                        }
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        });

        let tb_expanded = osd.tb_enabled;
        let target_sizes = Rc::new(vec![size(px(0.), px(TARGET_ROW_H)); targets.len()]);
        let mut view = Self {
            osd,
            targets,
            target_sizes,
            targets_scroll: VirtualListScrollHandle::new(),
            record_targets,
            theme_style,
            overlay_status,
            overlay_busy: false,
            overlay_msg: None,
            overlay_msg_seq: 0,
            games: Vec::new(),
            game_sizes: Rc::new(Vec::new()),
            games_scroll: VirtualListScrollHandle::new(),
            games_loading: true,
            games_epoch: 0,
            active_metric_cat: None,
            metric_cat_seq: 0,
            targets_rev: 0,
            target_input,
            editing_target: None,
            picking_exe: false,
            show_proc_modal: false,
            proc_filter,
            running_exes: Vec::new(),
            hud: Rc::default(),
            hud_stale: true,
            preview_bounds: Rc::new(RefCell::new(Bounds::default())),
            stage: None,
            stage_focus: cx.focus_handle(),
            dragging_preview: false,
            last_metrics_gen: sampler::metrics_generation(),
            last_sensors_gen: sampler::sensors_generation(),
            tb_expanded,
            active_color_slot: TbColorSlot::Bg,
            color_hex_input,
            hotkey_input,
            active: true,
            wake,
            _subs: subs,
            _event_task: event_task,
            _preview_task: preview_task,
            _games_task: None,
            _picker_task: None,
            _overlay_task: None,
        };
        view.load_game_library(false, window, cx);
        view
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            // Samples moved on while parked: rebuild the HUD on the next render.
            self.hud_stale = true;
            let _ = self.wake.try_send(());
            cx.notify();
        }
    }

    /// Rebuilds the preview HUD from the edited settings and the latest snapshots; false when the
    /// frame came out identical (nothing to repaint). The GPU snapshot is read only when a
    /// `gpu.*` metric is shown, like the injected overlay's writer.
    fn rebuild_hud(&mut self, window: &Window) -> bool {
        let mut block = OsdSharedBlock::default();
        fill_hud_config(&mut block, &self.osd, &self.theme_style);
        let gpu_info = self
            .osd
            .metrics
            .iter()
            .any(|k| k.starts_with("gpu."))
            .then(gpu::gpu_oc_info_arc);
        fill_hud_samples(
            &mut block,
            &sampler::metrics_snapshot(),
            &sampler::sensors_snapshot(),
            gpu_info.as_deref(),
        );
        let mut frame = HudFrame::default();
        hud::build(&block, true, &mut GpuiMeasure(window), &mut frame);
        // The viewport is a miniature of the monitor, the HUD drawn in it is not: one wider than
        // the viewport lost both ends. Build it again as much smaller as it takes to fit.
        let room = self.viewport_size().0 - 2.0 * PREVIEW_PAD;
        let fit = if frame.width > room && room > 0.0 {
            room / frame.width
        } else {
            1.0
        };
        if fit < 1.0 {
            block.scale *= fit;
            frame = HudFrame::default();
            hud::build(&block, true, &mut GpuiMeasure(window), &mut frame);
        }
        let old = &self.hud.frame;
        if frame.width == old.width
            && frame.height == old.height
            && frame.cmds == old.cmds
            && frame.text == old.text
        {
            return false;
        }
        let lines = frame
            .cmds
            .iter()
            .filter_map(|cmd| match *cmd {
                HudCmd::Text {
                    font: role,
                    rgba,
                    start,
                    len,
                    ..
                } => {
                    let start = usize::from(start);
                    let text = frame.text.get(start..start + usize::from(len)).unwrap_or("");
                    let run = hud_run(role, text.len(), hud_color(rgba));
                    Some(window.text_system().shape_line(
                        SharedString::from(text.to_owned()),
                        px(role.px(block.scale)),
                        &[run],
                        None,
                    ))
                }
                _ => None,
            })
            .collect();
        self.hud = Rc::new(HudPreview {
            frame,
            lines,
            scale: block.scale,
            fit,
        });
        true
    }

    /// Width and height of the preview viewport as last laid out, px.
    fn viewport_size(&self) -> (f32, f32) {
        if let Some(stage) = &self.stage {
            return stage.size;
        }
        let b = *self.preview_bounds.borrow();
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if w > 16.0 && h > 16.0 {
            (w, h)
        } else {
            (PREVIEW_W, PREVIEW_H)
        }
    }

    /// Scans the game library; a scan the user started (`by_user`, the RESCAN button) queues a
    /// toast when it ends (R5 A4).
    fn load_game_library(&mut self, by_user: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.games_loading = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(game_library::game_library_list()).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.games_loading = false;
                view.games_epoch = view.games_epoch.wrapping_add(1);
                let ok = res.is_ok();
                if let Ok(list) = res {
                    view.game_sizes = Rc::new(vec![size(px(0.), px(GAME_ROW_H)); list.len()]);
                    view.games = list;
                }
                if by_user {
                    let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
                    if ok {
                        CorePilotGlobal::toast(cx, EfTone::Ok, tf(lang, "重新扫描 · 完成", "RESCAN · DONE"));
                    } else {
                        CorePilotGlobal::toast(cx, EfTone::Danger, tf(lang, "重新扫描 · 失败", "RESCAN · FAILED"));
                    }
                }
                cx.notify();
            });
        });
        self._games_task = Some(task);
    }

    fn set_metric_category(&mut self, ix: usize, cx: &mut Context<Self>) {
        let next_cat = if ix == 0 {
            None
        } else {
            CATS.get(ix - 1).map(|&(c, _, _)| c)
        };
        if next_cat != self.active_metric_cat {
            self.metric_cat_seq = self.metric_cat_seq.wrapping_add(1);
            self.active_metric_cat = next_cat;
            cx.notify();
        }
    }

    fn set_osd_palette(&mut self, style: &'static str, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_settings(|s| s.theme_style = style.to_string());
        self.theme_style = style.to_string();
        self.hud_stale = true;
        let rgba = store::osd_row_colors_rgba(style);
        let _ = overlay_inject::overlay_set_palette(rgba);
        cx.notify();
    }

    fn refresh_overlay_status(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_busy {
            return;
        }
        self.overlay_busy = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(overlay_inject::overlay_status(None)).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.overlay_busy = false;
                if let Ok(st) = res {
                    let msg = if lang.is_en() {
                        st.reason_en.clone()
                    } else {
                        st.reason_zh.clone()
                    };
                    view.overlay_status = Some(st);
                    view.overlay_msg = Some((msg.into(), true));
                    view.overlay_msg_seq = view.overlay_msg_seq.wrapping_add(1);
                }
                cx.notify();
            });
        });
        self._overlay_task = Some(task);
    }

    fn attach_foreground_overlay(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_busy {
            return;
        }
        self.overlay_busy = true;
        cx.notify();
        let flags = store::layout_flags_from_metrics(&self.osd.metrics);
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    let pid = fps::foreground_pid_public();
                    overlay_inject::overlay_attach(pid, Some(flags)).await
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.overlay_busy = false;
                match res {
                    Ok(Ok(st)) => {
                        let msg = if lang.is_en() {
                            st.reason_en.clone()
                        } else {
                            st.reason_zh.clone()
                        };
                        view.overlay_status = Some(st);
                        view.overlay_msg = Some((msg.into(), true));
                    }
                    Ok(Err(e)) => {
                        view.overlay_msg = Some((e.into(), false));
                    }
                    Err(e) => {
                        view.overlay_msg = Some((e.to_string().into(), false));
                    }
                }
                view.overlay_msg_seq = view.overlay_msg_seq.wrapping_add(1);
                cx.notify();
            });
        });
        self._overlay_task = Some(task);
    }

    fn set_game_record_policy(&mut self, exe_name: &str, mode_ix: usize, cx: &mut Context<Self>) {
        let norm = normalize_exe_name(exe_name);
        if norm.is_empty() {
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_record_targets(|st| {
            st.targets.retain(|t| !t.name.eq_ignore_ascii_case(&norm));
            match mode_ix {
                1 => st.targets.push(RecordTarget {
                    name: norm.clone(),
                    list: ListKind::White,
                }),
                2 => st.targets.push(RecordTarget {
                    name: norm.clone(),
                    list: ListKind::Black,
                }),
                _ => {}
            }
        });
        self.record_targets = rt.record_targets().targets;
        cx.notify();
    }

    fn record_policy_ix(&self, exe_name: &str) -> usize {
        self.record_targets
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(exe_name))
            .map(|t| match t.list {
                ListKind::White => 1,
                ListKind::Black => 2,
            })
            .unwrap_or(0)
    }

    fn toggle_inject_allow(&mut self, exe_name: &str, cx: &mut Context<Self>) {
        let norm = normalize_exe_name(exe_name);
        if norm.is_empty() {
            return;
        }
        self.update_osd(cx, |cfg| {
            if let Some(pos) = cfg
                .inject_allow
                .iter()
                .position(|x| x.eq_ignore_ascii_case(&norm))
            {
                cfg.inject_allow.remove(pos);
            } else {
                cfg.inject_allow.push(norm);
            }
        });
    }

    fn update_osd(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut OsdConfig)) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_osd(f);
        self.osd = rt.osd_config();
        self.hud_stale = true;
        cx.notify();
    }

    fn set_targets(&mut self, targets: Vec<OsdTarget>) {
        if !targets.iter().map(|t| &t.name).eq(self.targets.iter().map(|t| &t.name)) {
            self.targets_rev = self.targets_rev.wrapping_add(1);
        }
        self.target_sizes = Rc::new(vec![size(px(0.), px(TARGET_ROW_H)); targets.len()]);
        self.targets = targets;
    }

    fn update_targets(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<OsdTarget>)) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_osd_targets(|st| f(&mut st.targets));
        self.set_targets(rt.osd_targets().targets);
        cx.notify();
    }

    /// Edits the per-game override of `name`, creating it on first use.
    fn patch_target(&mut self, name: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut OsdConfigPatch)) {
        self.update_targets(cx, |list| {
            if let Some(t) = list.iter_mut().find(|x| x.name == name) {
                f(t.config.get_or_insert_with(Default::default));
            }
        });
    }

    fn add_target_names(&mut self, names: Vec<String>, list: ListKind, cx: &mut Context<Self>) {
        if names.is_empty() {
            return;
        }
        self.update_targets(cx, |targets| {
            for raw in names {
                let norm = normalize_exe_name(&raw);
                if norm.is_empty() {
                    continue;
                }
                if let Some(existing) = targets.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&norm))
                {
                    existing.list = list;
                } else {
                    targets.push(OsdTarget {
                        name: norm,
                        list,
                        config: None,
                    });
                }
            }
        });
    }

    fn add_manual_target(&mut self, list: ListKind, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.target_input.read(cx).value().to_string();
        let norm = normalize_exe_name(&raw);
        if norm.is_empty() {
            return;
        }
        self.add_target_names(vec![norm], list, cx);
        self.target_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
    }

    fn pick_exe_files(&mut self, list: ListKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking_exe {
            return;
        }
        self.picking_exe = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(win_util::pick_exe_files()).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.picking_exe = false;
                if let Ok(files) = res {
                    view.add_target_names(files, list, cx);
                } else {
                    cx.notify();
                }
            });
        });
        self._picker_task = Some(task);
    }

    fn open_running_proc_picker(&mut self, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        sampler::touch_proc_demand(&rt.app_state());
        let procs = sampler::proc_snapshot_cached();
        let mut set = BTreeSet::new();
        for p in procs.iter() {
            let n = p.name.trim().to_lowercase();
            if n.ends_with(".exe") {
                set.insert(n);
            }
        }
        self.running_exes = set.into_iter().collect();
        self.show_proc_modal = true;
        cx.notify();
    }

    fn toggle_osd_metric(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.update_osd(cx, |cfg| {
            if let Some(pos) = cfg.metrics.iter().position(|k| k == key) {
                cfg.metrics.remove(pos);
            } else {
                cfg.metrics.push(key.to_string());
            }
        });
    }

    fn move_tb_metric(&mut self, ix: usize, delta: isize, cx: &mut Context<Self>) {
        self.update_osd(cx, |cfg| {
            let len = cfg.tb_metrics.len();
            let dst = ix as isize + delta;
            if ix < len && dst >= 0 && (dst as usize) < len {
                cfg.tb_metrics.swap(ix, dst as usize);
            }
        });
    }

    fn toggle_tb_metric(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.update_osd(cx, |cfg| {
            if let Some(pos) = cfg.tb_metrics.iter().position(|k| k == key) {
                cfg.tb_metrics.remove(pos);
            } else {
                cfg.tb_metrics.push(key.to_string());
            }
        });
    }

    fn set_tb_color(&mut self, slot: TbColorSlot, hex: String, cx: &mut Context<Self>) {
        self.update_osd(cx, |cfg| slot.set(cfg, hex));
    }

    /// Top-left of the HUD at `pos` on a `w` × `h` viewport, px, as the overlay places it.
    fn plate_at(&self, pos: OsdPosition, w: f32, h: f32) -> (f32, f32) {
        let mut cfg = self.osd.clone();
        cfg.position = pos;
        let mut block = OsdSharedBlock::default();
        (block.anchor, block.pos_x, block.pos_y) = hud_anchor(&cfg);
        block.scale = if self.hud.scale > 0.0 { self.hud.scale } else { hud_scale(&cfg) };
        hud::place(&block, w, h, self.hud.frame.width, self.hud.frame.height)
    }

    fn open_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage.is_some() {
            return;
        }
        // A capture keeps the window where the capture tool parks it.
        let unfullscreen = !window.is_fullscreen() && !crate::shell::hub_line::capture_running();
        if unfullscreen {
            window.toggle_fullscreen();
        }
        let vp = window.viewport_size();
        self.stage = Some(Stage {
            unfullscreen,
            size: (f32::from(vp.width), f32::from(vp.height)),
            grab: (0.0, 0.0),
        });
        window.focus(&self.stage_focus, cx);
        // Built again without the preview's shrink-to-fit: the stage shows the real size.
        self.hud_stale = true;
        cx.notify();
    }

    fn close_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stage) = self.stage.take() else {
            return;
        };
        if stage.unfullscreen && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.dragging_preview = false;
        self.hud_stale = true;
        cx.notify();
    }

    fn on_stage_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((w, h)) = self.stage.as_ref().map(|s| s.size) else {
            return;
        };
        let (px_, py_) = (f32::from(ev.position.x), f32::from(ev.position.y));
        let (x, y) = self.plate_at(self.osd.position, w, h);
        let (fw, fh) = (self.hud.frame.width, self.hud.frame.height);
        // Pressed on the plate: it keeps its hold. Elsewhere: the plate's centre comes there.
        let on_plate = (x..x + fw).contains(&px_) && (y..y + fh).contains(&py_);
        let grab = if on_plate { (px_ - x, py_ - y) } else { (fw / 2.0, fh / 2.0) };
        if let Some(stage) = &mut self.stage {
            stage.grab = grab;
        }
        self.dragging_preview = true;
        self.stage_drag(px_, py_, cx);
    }

    fn on_stage_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging_preview && ev.pressed_button == Some(MouseButton::Left) {
            self.stage_drag(f32::from(ev.position.x), f32::from(ev.position.y), cx);
        }
    }

    fn on_stage_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging_preview {
            return;
        }
        self.dragging_preview = false;
        let (pos, fx, fy) = (self.osd.position, self.osd.free_x, self.osd.free_y);
        self.update_osd(cx, move |c| {
            c.position = pos;
            c.free_x = fx;
            c.free_y = fy;
        });
    }

    /// The plate under pointer `(px_, py_)`: the anchor whose place is within `SNAP`, else free
    /// at that spot. Shown at once, saved on release.
    fn stage_drag(&mut self, px_: f32, py_: f32, cx: &mut Context<Self>) {
        let Some(stage) = &self.stage else {
            return;
        };
        let ((w, h), (gx, gy)) = (stage.size, stage.grab);
        let (fw, fh) = (self.hud.frame.width, self.hud.frame.height);
        let x = (px_ - gx).clamp(0.0, (w - fw).max(0.0));
        let y = (py_ - gy).clamp(0.0, (h - fh).max(0.0));
        let snap = ANCHORS
            .iter()
            .map(|&(pos, _, _)| pos)
            .filter(|&pos| pos != OsdPosition::Free)
            .find(|&pos| {
                let (ax, ay) = self.plate_at(pos, w, h);
                (ax - x).hypot(ay - y) < SNAP
            });
        match snap {
            Some(pos) => self.osd.position = pos,
            None => {
                self.osd.position = OsdPosition::Free;
                self.osd.free_x = f64::from(x / w.max(1.0));
                self.osd.free_y = f64::from(y / h.max(1.0));
            }
        }
        cx.notify();
    }

    /// The stage over the whole window: the scene, the six anchor places outlined (the one in
    /// use lit), the HUD at its real size, and the way out.
    fn render_stage(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ef = Ef::of(cx);
        let (w, h) = self.viewport_size();
        let hud = Rc::clone(&self.hud);
        let (fw, fh) = (hud.frame.width, hud.frame.height);
        let guides: Vec<(f32, f32, bool)> = ANCHORS
            .iter()
            .filter(|&&(pos, _, _)| pos != OsdPosition::Free)
            .map(|&(pos, _, _)| {
                let (x, y) = self.plate_at(pos, w, h);
                (x, y, pos == self.osd.position)
            })
            .collect();
        let (tx, ty) = self.plate_at(self.osd.position, w, h);
        let ms = if self.dragging_preview { 0 } else { motion::dur::LIST_SLIDE };
        let x = motion::slide("osd-stage-x", tx, ms, window, cx);
        let y = motion::slide("osd-stage-y", ty, ms, window, cx);
        let (grid, idle, lit) = (ef.chart_grid, ef.line, ef.yellow_line);
        let place = ANCHORS
            .iter()
            .find(|&&(pos, _, _)| pos == self.osd.position)
            .map_or("", |&(_, zh, en)| tf(lang, zh, en));
        // Mid-screen: every anchor's place is on an edge.
        let hint = h_flex()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .id("osd-stage-hint")
                    // A press here is the button's, not a drag of the plate.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .gap(px(12.))
                    .items_center()
                    .px(px(14.))
                    .py(px(6.))
                    .bg(ef.chip_fill)
                    .border_1()
                    .border_color(ef.line)
                    .child(ef_text(
                        EfText::LabelCjk,
                        format!(
                            "{} · {place}",
                            tf(
                                lang,
                                "按真实大小拖动 OSD · 靠近角落或边缘中点自动吸附 · Esc 完成",
                                "DRAG THE OSD AT REAL SIZE · SNAPS NEAR CORNERS AND EDGE CENTRES · ESC TO FINISH",
                            )
                        ),
                        ef.ink,
                        cx,
                    ))
                    .child(
                        EfButton::new("osd-stage-done", tf(lang, "完成", "DONE"), ButtonKind::Primary)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.close_stage(window, cx);
                            })),
                    ),
            );
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("osd-stage")
                    .track_focus(&self.stage_focus)
                    .occlude()
                    .w(px(w))
                    .h(px(h))
                    .bg(ef.band)
                    .cursor(if self.dragging_preview {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        if matches!(ev.keystroke.key.as_str(), "escape" | "enter") {
                            this.close_stage(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_stage_down))
                    .on_mouse_move(cx.listener(Self::on_stage_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_stage_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_stage_up))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, (), window, cx| {
                                paint_preview_scene(window, bounds, grid);
                                for (gx, gy, on) in guides {
                                    let b = Bounds::new(
                                        bounds.origin + point(px(gx), px(gy)),
                                        size(px(fw), px(fh)),
                                    );
                                    window.paint_quad(outline(
                                        b,
                                        if on { lit } else { idle },
                                        BorderStyle::Dashed,
                                    ));
                                }
                                paint_hud(&hud, bounds.origin + point(px(x), px(y)), window, cx);
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(hint),
            ),
        )
        .with_priority(POPUP_PRIORITY + 1)
    }

    // =========================================================================
    // Section Renderers
    // =========================================================================

    fn render_row_live(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let vis = store::explain_osd(&self.osd, &self.targets, None, false);
        let status_copy = match vis.kind {
            OsdVisibilityKind::ShownGame => tf(
                lang,
                "检测到游戏时自动显示（全屏独占游戏建议开启“游戏画面内直绘模式”）",
                "Visible in detected games (enable In-Game Direct Render for exclusive fullscreen)",
            ),
            OsdVisibilityKind::ShownDesktop => tf(
                lang,
                "桌面模式常驻开启 — 无论是否运行游戏均在桌面角落显示",
                "Desktop Mode active — OSD stays visible on desktop",
            ),
            OsdVisibilityKind::HiddenMasterOff => tf(
                lang,
                "OSD 主开关未开启 — 开启“游戏窗口叠加”或“桌面常驻模式”以启用（快捷键 Ctrl+Shift+F10）",
                "Master OSD switch is OFF — enable Game Window Overlay or Desktop Mode (Ctrl+Shift+F10)",
            ),
            OsdVisibilityKind::HiddenBlacklist => tf(
                lang,
                "当前前台进程命中黑名单，已自动隐藏",
                "Current foreground app is blacklisted — OSD hidden",
            ),
            OsdVisibilityKind::HiddenNotGame => tf(
                lang,
                "待命中 — 检测到游戏进入前台或命中白名单时自动弹出叠加层",
                "Armed & waiting — OSD appears automatically when a game or whitelisted app focuses",
            ),
        };
        let hint = tf(
            lang,
            "点击预览 · 全屏按真实大小拖动定位（无传感器项显示 —）",
            "CLICK THE PREVIEW · PLACE AT REAL SIZE, FULLSCREEN (UNAVAILABLE SHOWN AS —)",
        );

        let hotkey_row = h_flex()
            .gap(px(8.))
            .items_center()
            .flex_wrap()
            .child(ef_text(
                EfText::LabelCjk,
                tf(lang, "OSD 快捷开关热键", "OSD Toggle Hotkey"),
                ef.ink_secondary,
                cx,
            ))
            .child(
                EfInput::new("osd-hotkey-input", &self.hotkey_input)
                    .width(132.)
                    .placeholder("Alt+Shift+O"),
            )
            .children(
                ["Alt+Shift+O", "Alt+Shift+P", "Ctrl+Shift+F10"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, hk)| {
                        EfChip::new(("osd-hk", i), hk, ChipKind::Filter)
                            .selected(self.osd.osd_hotkey.eq_ignore_ascii_case(hk))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.hotkey_input
                                    .update(cx, |inp, cx| inp.set_value(hk, window, cx));
                                this.update_osd(cx, |c| c.osd_hotkey = hk.to_string());
                            }))
                    }),
            );

        let hint: SharedString = if self.hud.fit > 0.0 && self.hud.fit < 0.995 {
            format!(
                "{hint} · {} {:.0}%",
                tf(lang, "预览为完整显示已缩小至", "preview shrunk to fit:"),
                self.hud.fit * 100.0
            )
            .into()
        } else {
            hint.into()
        };
        // The viewport takes half of a wide page, up to PREVIEW_MAX_W; hotkey and status sit
        // under the switches so the two columns end at about the same height.
        let left = v_flex()
            .flex_1()
            .min_w(px(PREVIEW_W))
            .max_w(px(PREVIEW_MAX_W))
            .gap(px(10.))
            .child(
                EfSectionTitle::new(tf(
                    lang,
                    "实时显示器效果预览 (16:9)",
                    "LIVE MONITOR PREVIEW (16:9)",
                ))
                .tag("16:9"),
            )
            .child(ef_text(EfText::Caption, hint, ef.ink_secondary, cx))
            .child(self.render_preview(window, cx));
        let hotkey_caption = ef_text(
            EfText::Caption,
            format!("{} · Enter {}", self.osd.osd_hotkey, tf(lang, "保存", "save")),
            ef.ink_secondary,
            cx,
        );
        let status = swap_in(
            "osd-status-swap",
            vis.kind as u64,
            SwapDir::Up,
            EfHazardBanner::new("osd-status", status_copy)
                .tone(status_tone(vis.kind))
                .into_any_element(),
            window,
            cx,
        );

        let right = v_flex()
            .flex_1()
            .min_w(px(360.))
            .gap(px(6.))
            .child(
                EfSectionTitle::new(tf(lang, "OSD 运行模式与实时预览", "OSD MODE & LIVE PREVIEW"))
                    .tag("LIVE")
                    .index("01"),
            )
            .child(
                flag_plate(
                    "osd-mode-enabled",
                    "osd-toggle-enabled",
                    tf(lang, "游戏窗口叠加", "Game Window Overlay"),
                    self.osd.enabled,
                    |c, v| c.enabled = v,
                    cx,
                )
                .sub(tf(
                    lang,
                    "检测到游戏运行时自动在画面角落显示实时帧率与硬件监控",
                    "Automatically shows live FPS and hardware stats in the corner while a game is running",
                ))
                .index(0),
            )
            .child(
                flag_plate(
                    "osd-mode-desktop",
                    "osd-toggle-desktop",
                    tf(lang, "桌面常驻模式", "Desktop Always-On Mode"),
                    self.osd.desktop_mode,
                    |c, v| c.desktop_mode = v,
                    cx,
                )
                .sub(tf(
                    lang,
                    "在桌面与普通应用上也保持叠加层可见",
                    "Keep OSD visible even on desktop and non-game windows",
                ))
                .index(1),
            )
            .child(
                flag_plate(
                    "osd-mode-inject",
                    "osd-toggle-inject",
                    tf(
                        lang,
                        "游戏画面内直绘模式 (DX11/DX12 安全混合)",
                        "In-Game Direct Render (Safe DX11/DX12 Hybrid)",
                    ),
                    self.osd.inject,
                    |c, v| c.inject = v,
                    cx,
                )
                .sub(tf(
                    lang,
                    "直接渲染到游戏画面内（支持全屏独占，仅对白名单放行）；遇反作弊自动切换安全悬浮模式",
                    "Renders directly inside allowlisted DX11/DX12 games; auto-switches to safe overlay on anti-cheat games",
                ))
                .index(2),
            )
            .child(
                flag_plate(
                    "osd-mode-rtss",
                    "osd-toggle-rtss",
                    tf(lang, "交给 RTSS 绘制（画面内）", "Draw via RTSS (In-Frame)"),
                    self.osd.rtss,
                    |c, v| c.rtss = v,
                    cx,
                )
                .sub(tf(
                    lang,
                    "由 RTSS 把这块面板原样画进游戏画面，CorePilot 不注入；需运行 RTSS，屏显自动开启",
                    "RTSS draws this same plate inside the game frame; CorePilot injects nothing. Needs RTSS running",
                ))
                .index(3),
            )
            .child(
                flag_plate(
                    "osd-mode-auto-games",
                    "osd-toggle-auto-games",
                    tf(lang, "自动识别全屏游戏显示 OSD", "Auto-Show on Detected Games"),
                    self.osd.auto_games,
                    |c, v| c.auto_games = v,
                    cx,
                )
                .sub(tf(
                    lang,
                    "关闭后仅对下方手动加入白名单的游戏显示叠加层",
                    "When off, OSD only appears on explicitly whitelisted games below",
                ))
                .index(4),
            )
            .child(div().h(px(4.)))
            .child(hotkey_row)
            .child(hotkey_caption)
            .child(status);

        h_flex()
            .w_full()
            .gap(px(16.))
            .items_start()
            .flex_wrap()
            .child(left)
            .child(right)
            .into_any_element()
    }

    /// The 16:9 viewport: token-colored scene with the real in-game HUD replayed on it (H5), free drag.
    fn render_preview(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ef = Ef::of(cx);
        let preview_bounds = self.preview_bounds.clone();
        let hud = Rc::clone(&self.hud);

        // Placement is `hud::place` on the viewport, so every anchor lands where the game draws it.
        let mut placed = OsdSharedBlock::default();
        (placed.anchor, placed.pos_x, placed.pos_y) = hud_anchor(&self.osd);
        placed.scale = if hud.scale > 0.0 { hud.scale } else { hud_scale(&self.osd) };
        let (vw, vh) = self.viewport_size();
        let (tx, ty) = hud::place(&placed, vw, vh, hud.frame.width, hud.frame.height);
        // Direct follow while dragging; slides on anchor, slider and resize changes.
        let ms = if self.dragging_preview { 0 } else { motion::dur::LIST_SLIDE };
        let x = motion::slide("osd-pv-x", tx, ms, window, cx);
        let y = motion::slide("osd-pv-y", ty, ms, window, cx);

        let grid = ef.chart_grid;
        div()
            .id("osd-wysiwyg-viewport")
            .relative()
            .flex_none()
            .w_full()
            .aspect_ratio(PREVIEW_W / PREVIEW_H)
            .overflow_hidden()
            // A visible edge: the viewport is a screen in miniature, not a gap in the page.
            .border_1()
            .border_color(ef.line)
            .bg(ef.band)
            .cursor(CursorStyle::PointingHand)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_stage(window, cx)))
            .child(
                canvas(
                    move |bounds, _, _| *preview_bounds.borrow_mut() = bounds,
                    move |bounds, (), window, cx| {
                        paint_preview_scene(window, bounds, grid);
                        paint_hud(&hud, bounds.origin + point(px(x), px(y)), window, cx);
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    fn render_row_style(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let style_ix = usize::from(self.osd.style == OsdStyle::Vertical);
        let pal = store::osd_palette_for(&self.theme_style);

        let style = v_flex()
            .flex_1()
            .min_w(px(420.))
            .gap(px(6.))
            .child(
                EfSectionTitle::new(tf(lang, "样式与定位控制", "STYLE & POSITIONING"))
                    .tag("LAYOUT")
                    .index("02"),
            )
            .child(
                EfPlate::new("osd-style", tf(lang, "排版方向", "LAYOUT")).cluster(
                    EfSegmented::new(
                        "osd-style-seg",
                        vec![
                            tf(lang, "横向条状", "HORIZONTAL").into(),
                            tf(lang, "纵向列表", "VERTICAL").into(),
                        ],
                        style_ix,
                    )
                    .on_change(on_value(cx, |this, ix: usize, _, cx| {
                        let next = if ix == 1 {
                            OsdStyle::Vertical
                        } else {
                            OsdStyle::Horizontal
                        };
                        this.update_osd(cx, |c| c.style = next);
                    })),
                ),
            )
            .child(
                EfPlate::new("osd-pos", tf(lang, "锚点位置", "ANCHOR")).cluster(
                    EfDropdown::new(
                        "osd-pos-dd",
                        ANCHORS
                            .iter()
                            .map(|&(_, zh, en)| SharedString::new_static(tf(lang, zh, en)))
                            .collect(),
                        anchor_ix(self.osd.position, ANCHORS.len()),
                    )
                    .width(160.)
                    .on_change(on_value(cx, |this, ix: usize, _, cx| {
                        if let Some(&(pos, _, _)) = ANCHORS.get(ix) {
                            this.update_osd(cx, |c| c.position = pos);
                        }
                    })),
                ),
            )
            .children(fold(
                "osd-free",
                self.osd.position == OsdPosition::Free,
                window,
                cx,
                |_, cx| {
                    h_flex()
                        .w_full()
                        .gap(px(6.))
                        .child(knob_block(
                            "osd-free-x",
                            tf(lang, "自由 X 坐标", "FREE X"),
                            "0–95%",
                            format!("{:.0}%", self.osd.free_x * 100.0),
                            osd_slider(
                                "osd-free-x-slider",
                                self.osd.free_x,
                                (0.0, 95.0, 1.0),
                                |c, v| c.free_x = v,
                                cx,
                            ),
                            cx,
                        ))
                        .child(knob_block(
                            "osd-free-y",
                            tf(lang, "自由 Y 坐标", "FREE Y"),
                            "0–95%",
                            format!("{:.0}%", self.osd.free_y * 100.0),
                            osd_slider(
                                "osd-free-y-slider",
                                self.osd.free_y,
                                (0.0, 95.0, 1.0),
                                |c, v| c.free_y = v,
                                cx,
                            ),
                            cx,
                        ))
                        .into_any_element()
                },
            ))
            .child(
                EfPlate::new(
                    "osd-palette",
                    tf(
                        lang,
                        "OSD 分项调色板风格（同步至游戏内直绘与桌面叠加）",
                        "OSD ROW COLOR PALETTE (SYNCED TO IN-GAME & DESKTOP OSD)",
                    ),
                )
                .cluster(
                    h_flex().gap(px(3.)).items_center().children(
                        [pal.fps, pal.cpu, pal.gpu, pal.mem, pal.disk, pal.net]
                            .into_iter()
                            .map(|hex| {
                                div().flex_none().size(px(10.)).bg(parse_hex_hsla(hex, ef.ink_muted))
                            }),
                    ),
                )
                .cluster(
                    EfDropdown::new(
                        "osd-pal-dd",
                        OSD_PALETTE_STYLES
                            .iter()
                            .map(|&(_, zh, en)| SharedString::new_static(tf(lang, zh, en)))
                            .collect(),
                        palette_ix(&self.theme_style),
                    )
                    .width(140.)
                    .on_change(on_value(cx, |this, ix: usize, _, cx| {
                        if let Some(&(id, _, _)) = OSD_PALETTE_STYLES.get(ix) {
                            this.set_osd_palette(id, cx);
                        }
                    })),
                ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .child(knob_block(
                        "osd-scale",
                        tf(lang, "字体缩放", "FONT SCALE"),
                        "80–200%",
                        format!("{:.0}%", self.osd.scale * 100.0),
                        osd_slider(
                            "osd-scale-slider",
                            self.osd.scale,
                            (80.0, 200.0, 5.0),
                            |c, v| c.scale = v,
                            cx,
                        ),
                        cx,
                    ))
                    .child(knob_block(
                        "osd-opacity",
                        tf(lang, "背景不透明度", "BG OPACITY"),
                        "0–90%",
                        format!("{:.0}%", self.osd.opacity * 100.0),
                        osd_slider(
                            "osd-opacity-slider",
                            self.osd.opacity,
                            (0.0, 90.0, 5.0),
                            |c, v| c.opacity = v,
                            cx,
                        ),
                        cx,
                    )),
            )
            .child(
                flag_plate(
                    "osd-rounded",
                    "osd-toggle-rounded",
                    tf(lang, "圆角面板外观", "Rounded Panel Corners"),
                    self.osd.rounded,
                    |c, v| c.rounded = v,
                    cx,
                )
                .sub(tf(lang, "关闭则采用锐利切角轮廓", "Disable for sharp chamfered frame")),
            )
            .child(
                flag_plate(
                    "osd-oled",
                    "osd-toggle-oled",
                    tf(lang, "OLED 防烧屏像素位移", "OLED Anti Burn-In Shift"),
                    self.osd.oled_shift,
                    |c, v| c.oled_shift = v,
                    cx,
                )
                .sub(tf(
                    lang,
                    "每 45 秒微幅偏移 1–5 px 保护 OLED 面板",
                    "Subtly shifts 1–5 px every 45s to protect OLED",
                )),
            );

        let tabs: Vec<EfTab> = std::iter::once(EfTab::new(tf(lang, "全部 6 类", "ALL 6")))
            .chain(CATS.iter().map(|&(_, zh, en)| {
                EfTab::new(if lang.is_en() {
                    en
                } else {
                    zh.split_whitespace().next().unwrap_or(zh)
                })
            }))
            .collect();
        let seq = self.metric_cat_seq;
        let metric = v_flex()
            .flex_1()
            .min_w(px(420.))
            .gap(px(10.))
            .child(
                EfSectionTitle::new(tf(
                    lang,
                    "OSD 6 大类 23 项监控指标矩阵",
                    "6-CATEGORY 23-METRIC OSD MATRIX",
                ))
                .tag(format!("{:02}/23", self.osd.metrics.len()))
                .index("03")
                .action(
                    EfButton::new(
                        "osd-mat-defaults",
                        tf(lang, "恢复默认", "DEFAULTS"),
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .on_click(osd_click(cx, |c| c.metrics = store::default_osd_metrics())),
                )
                .action(
                    EfButton::new("osd-mat-clear", tf(lang, "全部清空", "CLEAR ALL"), ButtonKind::Text)
                        .size(ButtonSize::Small)
                        .on_click(osd_click(cx, |c| c.metrics.clear())),
                ),
            )
            .child(
                EfTabs::new(
                    "osd-cat",
                    TabsKind::Capsule,
                    tabs,
                    metric_cat_ix(self.active_metric_cat),
                )
                .on_select(on_value(cx, |this, ix: usize, _, cx| {
                    this.set_metric_category(ix, cx);
                })),
            )
            .children(
                CATS.into_iter()
                    .filter(|&(cat, _, _)| self.active_metric_cat.is_none_or(|active| active == cat))
                    .enumerate()
                    .map(|(i, (cat, zh_cat, en_cat))| {
                        let row = h_flex()
                            .w_full()
                            .gap(px(8.))
                            .items_start()
                            .child(
                                ef_text(
                                    EfText::LabelCjk,
                                    if lang.is_en() { en_cat } else { zh_cat },
                                    ef.ink_secondary,
                                    cx,
                                )
                                .flex_none()
                                .w(px(92.)),
                            )
                            .child(
                                h_flex().flex_1().min_w_0().flex_wrap().gap(px(6.)).children(
                                    ALL_METRICS
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, m)| m.cat == cat)
                                        .map(|(m_ix, spec)| {
                                            let key = spec.key;
                                            EfChip::new(
                                                ("osd-m", m_ix),
                                                if lang.is_en() { spec.en } else { spec.zh },
                                                ChipKind::Filter,
                                            )
                                            .selected(self.osd.metrics.iter().any(|k| k == key))
                                            .on_click(cx.listener(
                                                move |this, _: &ClickEvent, _, cx| {
                                                    this.toggle_osd_metric(key, cx);
                                                },
                                            ))
                                        }),
                                ),
                            );
                        motion::enter_staggered(
                            row,
                            ElementId::NamedInteger(format!("osd-cat-{seq}").into(), i as u64),
                            i,
                            (0.0, 8.0),
                            0,
                            cx,
                        )
                    }),
            );

        h_flex()
            .w_full()
            .gap(px(16.))
            .items_start()
            .flex_wrap()
            .child(style)
            .child(metric)
            .into_any_element()
    }

    fn render_taskbar(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let master = EfPlate::new(
            "tb-master",
            tf(lang, "启用任务栏嵌入式硬件监控条", "Enable Taskbar Hardware Monitor Strip"),
        )
        .sub(tf(
            lang,
            "直接嵌入系统任务栏显示硬件状态，全屏游戏时自动隐藏，关闭后零占用",
            "Renders cleanly in the Windows taskbar, auto-hides in fullscreen games, zero cost when off",
        ))
        .cluster(
            EfButton::new(
                "tb-fold-toggle",
                if self.tb_expanded {
                    tf(lang, "收起配置", "COLLAPSE")
                } else {
                    tf(lang, "展开配置", "EXPAND")
                },
                ButtonKind::Secondary,
            )
            .size(ButtonSize::Small)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.tb_expanded = !this.tb_expanded;
                cx.notify();
            })),
        )
        .cluster(
            EfToggle::new("tb-master-toggle", self.osd.tb_enabled).on_change(on_value(
                cx,
                |this, next: bool, _, cx| {
                    if next {
                        this.tb_expanded = true;
                    }
                    this.update_osd(cx, |c| c.tb_enabled = next);
                },
            )),
        );
        let body = fold("tb-body", self.tb_expanded, window, cx, |window, cx| {
            self.render_taskbar_body(lang, window, cx)
        });
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                EfSectionTitle::new(tf(lang, "任务栏嵌入式监控条设计器", "TASKBAR MONITOR DESIGNER"))
                    .tag("TASKBAR")
                    .index("04"),
            )
            .child(master)
            .children(body)
            .into_any_element()
    }

    fn render_taskbar_body(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let count = self.osd.tb_metrics.len();

        let mut order = Vec::with_capacity(count);
        for (ix, key) in self.osd.tb_metrics.iter().enumerate() {
            let removed = key.clone();
            let up = order_target(
                ("tb-m-up", ix),
                EndfieldIcon::ChevronLeft,
                (ix > 0).then(|| {
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.move_tb_metric(ix, -1, cx))
                }),
                ef.on_dark,
                window,
                cx,
            );
            let down = order_target(
                ("tb-m-dn", ix),
                EndfieldIcon::ChevronRight,
                (ix + 1 < count).then(|| {
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.move_tb_metric(ix, 1, cx))
                }),
                ef.on_dark,
                window,
                cx,
            );
            let remove = order_target(
                ("tb-m-rm", ix),
                EndfieldIcon::Close,
                Some(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.update_osd(cx, |c| c.tb_metrics.retain(|m| m != &removed));
                })),
                ef.danger,
                window,
                cx,
            );
            let block = h_flex()
                .flex_none()
                .h(px(26.))
                .px(px(8.))
                .gap(px(6.))
                .items_center()
                .bg(ef.band)
                .child(ef_text(
                    EfText::Counter,
                    format!("{:02}", ix + 1),
                    ef.on_dark_secondary,
                    cx,
                ))
                .child(ef_text(EfText::Tab, metric_label(key, lang), ef.on_dark, cx))
                .child(up)
                .child(down)
                .child(remove);
            order.push(motion::enter(
                block,
                ElementId::Name(format!("tb-m-{key}-{ix}").into()),
                (12.0, 0.0),
                0,
                cx,
            ));
        }

        let quick = h_flex().w_full().flex_wrap().gap(px(6.)).children(
            ALL_METRICS
                .iter()
                .enumerate()
                .filter(|(_, m)| m.cat != OsdCategory::Fps)
                .map(|(m_ix, spec)| {
                    let key = spec.key;
                    EfChip::new(
                        ("tb-pick", m_ix),
                        if lang.is_en() { spec.en } else { spec.zh },
                        ChipKind::Filter,
                    )
                    .selected(self.osd.tb_metrics.iter().any(|k| k == key))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_tb_metric(key, cx);
                    }))
                }),
        );

        let dock = EfPlate::new("tb-dock", tf(lang, "停靠位置", "DOCK"))
            .cluster(
                EfSegmented::new(
                    "tb-dock-seg",
                    vec![tf(lang, "左侧", "LEFT").into(), tf(lang, "右侧", "RIGHT").into()],
                    usize::from(self.osd.tb_bar_position == "right"),
                )
                .on_change(on_value(cx, |this, ix: usize, _, cx| {
                    let pos = if ix == 1 { "right" } else { "left" };
                    this.update_osd(cx, |c| c.tb_bar_position = pos.into());
                })),
            )
            .cluster(
                EfSegmented::new(
                    "tb-single-line",
                    vec![
                        tf(lang, "双行紧凑: 默认", "DUAL LINE: DEFAULT").into(),
                        tf(lang, "单行排布: 开", "SINGLE LINE: ON").into(),
                    ],
                    usize::from(self.osd.tb_single_line),
                )
                .on_change(on_value(cx, |this, ix: usize, _, cx| {
                    this.update_osd(cx, |c| c.tb_single_line = ix == 1);
                })),
            );

        let layout_grid = fold("tb-custom-grid", self.osd.tb_custom_layout, window, cx, |_, cx| {
            self.render_tb_layout_grid(lang, cx)
        });
        let colors = fold("tb-colors-body", self.osd.tb_colors_enabled, window, cx, |window, cx| {
            self.render_tb_colors(lang, window, cx)
        });

        v_flex()
            .w_full()
            .gap(px(6.))
            .child(dock)
            .child(stepper_plate(
                "tb-offset-row",
                "tb-offset",
                tf(lang, "水平偏移", "OFFSET"),
                format!("{} px", self.osd.tb_offset),
                osd_click(cx, |c| c.tb_offset = (c.tb_offset - 10).clamp(-400, 400)),
                osd_click(cx, |c| c.tb_offset = (c.tb_offset + 10).clamp(-400, 400)),
            ))
            .child(flag_plate(
                "tb-custom",
                "tb-custom-layout",
                tf(lang, "自定义字号与间距布局", "CUSTOM TYPOGRAPHY & SPACING"),
                self.osd.tb_custom_layout,
                |c, v| c.tb_custom_layout = v,
                cx,
            ))
            .children(layout_grid)
            .child(
                EfSectionTitle::new(tf_string(
                    lang,
                    format!("任务栏独立监控项顺序 ({count} 项)"),
                    format!("TASKBAR METRICS ORDER ({count})"),
                ))
                .action(
                    EfButton::new("tb-metrics-reset", tf(lang, "恢复默认", "DEFAULTS"), ButtonKind::Text)
                        .size(ButtonSize::Small)
                        .on_click(osd_click(cx, |c| c.tb_metrics = store::default_tb_metrics())),
                ),
            )
            .child(h_flex().w_full().flex_wrap().gap(px(6.)).children(order))
            .child(quick)
            .child(flag_plate(
                "tb-colors",
                "tb-colors-enabled",
                tf(lang, "自定义阈值着色与调色板", "CUSTOM COLORS & THRESHOLDS"),
                self.osd.tb_colors_enabled,
                |c, v| c.tb_colors_enabled = v,
                cx,
            ))
            .children(colors)
            .into_any_element()
    }

    fn render_tb_layout_grid(&self, lang: Lang, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .grid()
            .grid_cols(2)
            .gap(px(6.))
            .child(
                flag_plate(
                    "tb-bold-row",
                    "tb-bold",
                    tf(lang, "粗体文字", "BOLD"),
                    self.osd.tb_bold,
                    |c, v| c.tb_bold = v,
                    cx,
                )
                .size(PlateSize::Compact),
            )
            .child(stepper_plate(
                "tb-size-row",
                "tb-size",
                tf(lang, "字号", "SIZE"),
                format!("{} pt", self.osd.tb_size),
                osd_click(cx, |c| c.tb_size = (c.tb_size - 1).clamp(7, 16)),
                osd_click(cx, |c| c.tb_size = (c.tb_size + 1).clamp(7, 16)),
            ))
            .child(stepper_plate(
                "tb-item-space-row",
                "tb-item-space",
                tf(lang, "项间距", "ITEM GAP"),
                format!("{} px", self.osd.tb_item_space),
                osd_click(cx, |c| c.tb_item_space = (c.tb_item_space - 1).clamp(0, 24)),
                osd_click(cx, |c| c.tb_item_space = (c.tb_item_space + 1).clamp(0, 24)),
            ))
            .child(stepper_plate(
                "tb-inner-space-row",
                "tb-inner-space",
                tf(lang, "内间距", "INNER GAP"),
                format!("{} px", self.osd.tb_inner_space),
                osd_click(cx, |c| c.tb_inner_space = (c.tb_inner_space - 1).clamp(0, 24)),
                osd_click(cx, |c| c.tb_inner_space = (c.tb_inner_space + 1).clamp(0, 24)),
            ))
            .child(stepper_plate(
                "tb-pad-row",
                "tb-pad",
                tf(lang, "边距", "PAD"),
                format!("{} px", self.osd.tb_padding),
                osd_click(cx, |c| c.tb_padding = (c.tb_padding - 1).clamp(0, 16)),
                osd_click(cx, |c| c.tb_padding = (c.tb_padding + 1).clamp(0, 16)),
            ))
            .into_any_element()
    }

    fn render_tb_colors(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let active_slot = self.active_color_slot;

        let slots = h_flex().w_full().flex_wrap().gap(px(12.)).children(
            TbColorSlot::ALL.into_iter().enumerate().map(|(i, slot)| {
                let hex = slot.get(&self.osd, &self.theme_style).to_string();
                let color = parse_hex_hsla(&hex, ef.ink_muted);
                let suffix = if slot.is_device_override() && !slot.is_custom(&self.osd) {
                    tf(lang, "·主题", "·THM")
                } else {
                    ""
                };
                let label = format!("{}{suffix} {hex}", slot.label(lang));
                v_flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        EfSwatch::new(("tb-cslot", i), color)
                            .selected(slot == active_slot)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.active_color_slot = slot;
                                this.color_hex_input
                                    .update(cx, |inp, cx| inp.set_value(hex.clone(), window, cx));
                                cx.notify();
                            })),
                    )
                    .child(ef_text(EfText::Label, label, ef.ink_secondary, cx))
            }),
        );

        let edit = h_flex()
            .w_full()
            .gap(px(8.))
            .items_center()
            .child(
                EfInput::new("tb-color-hex", &self.color_hex_input)
                    .width(110.)
                    .placeholder("#RRGGBB"),
            )
            .when(
                active_slot.is_device_override() && active_slot.is_custom(&self.osd),
                |row| {
                    // G3 insert: the button appears once the slot holds a custom colour.
                    row.child(motion::enter(
                        div().child(
                            EfButton::new(
                                "tb-cslot-follow-theme",
                                tf(lang, "跟随主题", "FOLLOW THEME"),
                                ButtonKind::Text,
                            )
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.update_osd(cx, |c| active_slot.clear_override(c));
                                let hex = active_slot.get(&this.osd, &this.theme_style).to_string();
                                this.color_hex_input
                                    .update(cx, |inp, cx| inp.set_value(hex, window, cx));
                            })),
                        ),
                        "tb-cslot-follow-theme-in",
                        (0.0, 8.0),
                        0,
                        cx,
                    ))
                },
            )
            .child(EfDivider::new().vertical().length(20.))
            .child(h_flex().gap(px(6.)).children(COLOR_PRESETS.into_iter().enumerate().map(
                |(i, preset)| {
                    EfSwatch::new(("tb-preset", i), parse_hex_hsla(preset, ef.ink_muted)).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.color_hex_input
                                .update(cx, |inp, cx| inp.set_value(preset, window, cx));
                            this.set_tb_color(this.active_color_slot, preset.to_string(), cx);
                        },
                    ))
                },
            )));

        let thresholds = div()
            .w_full()
            .grid()
            .grid_cols(2)
            .gap(px(6.))
            .child(stepper_plate(
                "tb-th-wload-row",
                "tb-th-wload",
                tf(lang, "负载警告", "WARN LOAD"),
                format!("{:.0}%", self.osd.tb_warn_load),
                osd_click(cx, |c| c.tb_warn_load = (c.tb_warn_load - 5.0).clamp(20.0, 95.0)),
                osd_click(cx, |c| c.tb_warn_load = (c.tb_warn_load + 5.0).clamp(20.0, 95.0)),
            ))
            .child(stepper_plate(
                "tb-th-cload-row",
                "tb-th-cload",
                tf(lang, "负载高危", "CRIT LOAD"),
                format!("{:.0}%", self.osd.tb_crit_load),
                osd_click(cx, |c| c.tb_crit_load = (c.tb_crit_load - 5.0).clamp(30.0, 100.0)),
                osd_click(cx, |c| c.tb_crit_load = (c.tb_crit_load + 5.0).clamp(30.0, 100.0)),
            ))
            .child(stepper_plate(
                "tb-th-wtemp-row",
                "tb-th-wtemp",
                tf(lang, "温度警告", "WARN TEMP"),
                format!("{:.0}°C", self.osd.tb_warn_temp),
                osd_click(cx, |c| c.tb_warn_temp = (c.tb_warn_temp - 5.0).clamp(30.0, 95.0)),
                osd_click(cx, |c| c.tb_warn_temp = (c.tb_warn_temp + 5.0).clamp(30.0, 95.0)),
            ))
            .child(stepper_plate(
                "tb-th-ctemp-row",
                "tb-th-ctemp",
                tf(lang, "温度高危", "CRIT TEMP"),
                format!("{:.0}°C", self.osd.tb_crit_temp),
                osd_click(cx, |c| c.tb_crit_temp = (c.tb_crit_temp - 5.0).clamp(45.0, 105.0)),
                osd_click(cx, |c| c.tb_crit_temp = (c.tb_crit_temp + 5.0).clamp(45.0, 105.0)),
            ));

        // G3 select: the edit row swaps Up keyed by the selected slot.
        let edit = swap_in(
            "tb-cslot-edit",
            active_slot as u64,
            SwapDir::Up,
            edit.into_any_element(),
            window,
            cx,
        );
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(slots)
            .child(edit)
            .child(thresholds)
            .into_any_element()
    }

    fn render_targets(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let add_row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .child(
                EfInput::new("osd-target-input", &self.target_input)
                    .width(230.)
                    .placeholder("输入进程名如 game.exe…"),
            )
            .child(
                EfButton::new("osd-add-white", tf(lang, "+ 强制显示", "+ FORCE SHOW"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.add_manual_target(ListKind::White, window, cx);
                    })),
            )
            .child(
                EfButton::new("osd-add-black", tf(lang, "+ 强制隐藏", "+ FORCE HIDE"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.add_manual_target(ListKind::Black, window, cx);
                    })),
            )
            .child(
                EfButton::new("osd-pick-file", tf(lang, "从文件选择", "PICK .EXE"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    // The system file dialog is modal and may stay open indefinitely: no sweep under it.
                    .disabled(self.picking_exe)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.pick_exe_files(ListKind::White, window, cx);
                    })),
            )
            .child(
                EfButton::new(
                    "osd-pick-proc",
                    tf(lang, "从运行中进程选择", "PICK RUNNING"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.open_running_proc_picker(cx);
                })),
            );

        let list = if self.targets.is_empty() {
            EfEmpty::new(tf(
                lang,
                "暂无自定义目标（默认按游戏库与帧率自动识别）",
                "No custom targets yet (auto-detects games by default)",
            ))
            .into_any_element()
        } else {
            let list_h = (self.targets.len() as f32 * TARGET_ROW_H).clamp(TARGET_ROW_H, TARGET_ROW_H * 6.0);
            div()
                .relative()
                .w_full()
                .h(px(list_h))
                .child(
                    v_virtual_list(
                        cx.entity().clone(),
                        "osd-targets-vlist",
                        self.target_sizes.clone(),
                        move |view, visible_range, _window, cx| {
                            visible_range
                                .map(|ix| view.render_target_row(ix, lang, cx))
                                .collect()
                        },
                    )
                    .track_scroll(&self.targets_scroll)
                    .size_full(),
                )
                .child(Scrollbar::vertical(&self.targets_scroll))
                .into_any_element()
        };
        // G3 insert / remove: the list re-enters through a parent swap. Only the current key
        // renders: the virtual list cannot be drawn twice.
        let list = swap_in("osd-targets-swap", self.targets_rev, SwapDir::None, list, window, cx);

        let editing = self
            .editing_target
            .as_deref()
            .and_then(|en| self.targets.iter().find(|t| t.name == en))
            .map(|t| (t.name.clone(), t.config.clone().unwrap_or_default()));
        // The last opened editor stays mounted while it collapses (G3 expand / collapse).
        let last_edit = window.use_keyed_state("osd-ov-edit-last", cx, |_, _| {
            None::<(String, OsdConfigPatch)>
        });
        let open = editing.is_some();
        if open {
            last_edit.update(cx, |last, _| *last = editing.clone());
        }
        let shown = editing.or_else(|| last_edit.read(cx).clone());
        let editor = fold("osd-ov-edit", open, window, cx, |window, cx| match shown {
            // G3 select: switching games swaps the editor Up keyed by the game.
            Some((name, patch)) => {
                let editor = self.render_override_editor(&name, &patch, lang, cx);
                swap_in("osd-ov-edit-swap", key_of(&name), SwapDir::Up, editor, window, cx)
            }
            None => div().into_any_element(),
        });

        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                EfSectionTitle::new(tf(
                    lang,
                    "白名单 / 黑名单目标与单游戏覆盖",
                    "WHITELIST / BLACKLIST & PER-GAME OVERRIDES",
                ))
                .tag("TARGETS")
                .index("05"),
            )
            .child(add_row)
            .child(list)
            .children(editor)
            .into_any_element()
    }

    fn render_target_row(&self, ix: usize, lang: Lang, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let Some(t) = self.targets.get(ix) else {
            return div().h(px(TARGET_ROW_H)).into_any_element();
        };
        let name = t.name.clone();
        let is_white = t.list == ListKind::White;
        let inject_on = self
            .osd
            .inject_allow
            .iter()
            .any(|x| x.eq_ignore_ascii_case(&name));
        let rec_ix = self.record_policy_ix(&name);

        // Ids follow the game, not the row index: per-control state stays with its target when
        // a row above is removed.
        let mut plate = EfPlate::new(name_id("osd-tgt", &name), name.clone())
            .size(PlateSize::Compact)
            .tone(if is_white { EfTone::Ok } else { EfTone::Danger });
        if t.config.is_some() {
            // G3 insert: the chip appears with the first override.
            plate = plate.cluster(motion::enter(
                div().child(EfChip::new(
                    name_id("osd-tgt-custom", &name),
                    tf(lang, "已自定义", "CUSTOM"),
                    ChipKind::Code,
                )),
                name_id("osd-tgt-custom-in", &name),
                (0.0, 8.0),
                0,
                cx,
            ));
        }
        let (n_kind, n_inject, n_rec, n_edit, n_del) =
            (name.clone(), name.clone(), name.clone(), name.clone(), name.clone());
        let plate = plate
            .cluster(
                EfSegmented::new(
                    name_id("osd-tgt-kind", &name),
                    vec![tf(lang, "强制显示", "SHOW").into(), tf(lang, "强制隐藏", "HIDE").into()],
                    usize::from(!is_white),
                )
                .on_change(on_value(cx, move |this, _: usize, _, cx| {
                    this.update_targets(cx, |list| {
                        if let Some(item) = list.iter_mut().find(|x| x.name == n_kind) {
                            item.list = match item.list {
                                ListKind::White => ListKind::Black,
                                ListKind::Black => ListKind::White,
                            };
                        }
                    });
                })),
            )
            .cluster(ef_text(
                EfText::LabelCjk,
                tf(lang, "注入", "INJECT"),
                ef.row_ink_secondary,
                cx,
            ))
            .cluster(EfToggle::new(name_id("osd-tgt-inj", &name), inject_on).on_change(on_value(
                cx,
                move |this, _: bool, _, cx| this.toggle_inject_allow(&n_inject, cx),
            )))
            .cluster(
                EfSegmented::new(
                    name_id("osd-tgt-rec", &name),
                    vec![
                        tf(lang, "录:自动", "REC:AUTO").into(),
                        tf(lang, "录:始终", "REC:ON").into(),
                        tf(lang, "录:从不", "REC:OFF").into(),
                    ],
                    rec_ix,
                )
                .on_change(on_value(cx, move |this, sel: usize, _, cx| {
                    this.set_game_record_policy(&n_rec, sel, cx);
                })),
            )
            .cluster(
                EfButton::new(name_id("osd-tgt-edit", &name), tf(lang, "自定义", "CUSTOMIZE"), ButtonKind::Secondary)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.editing_target = if this.editing_target.as_deref() == Some(n_edit.as_str()) {
                            None
                        } else {
                            Some(n_edit.clone())
                        };
                        cx.notify();
                    })),
            )
            .cluster(
                EfIconButton::new(name_id("osd-tgt-del", &name), EndfieldIcon::Trash, IconButtonKind::Dark)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.editing_target.as_deref() == Some(n_del.as_str()) {
                            this.editing_target = None;
                        }
                        this.update_targets(cx, |list| list.retain(|x| x.name != n_del));
                    })),
            );

        div()
            .w_full()
            .h(px(TARGET_ROW_H))
            .pb(px(6.))
            .pr(px(12.))
            .child(plate)
            .into_any_element()
    }

    fn render_override_editor(
        &self,
        name: &str,
        patch: &OsdConfigPatch,
        lang: Lang,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let eff_scale = ((patch.scale.unwrap_or(self.osd.scale) * 100.0).round()) as i32;
        let eff_op = ((patch.opacity.unwrap_or(self.osd.opacity) * 100.0).round()) as i32;
        let style_ix = usize::from(patch.style.unwrap_or(self.osd.style) == OsdStyle::Vertical);
        let pos_ix = anchor_ix(patch.position.unwrap_or(self.osd.position), OVERRIDE_ANCHORS);
        let scale_dec = f64::from((eff_scale - 10).clamp(80, 200)) / 100.0;
        let scale_inc = f64::from((eff_scale + 10).clamp(80, 200)) / 100.0;
        let op_dec = f64::from((eff_op - 10).clamp(0, 90)) / 100.0;
        let op_inc = f64::from((eff_op + 10).clamp(0, 90)) / 100.0;
        let (n_style, n_pos, n_reset) = (name.to_string(), name.to_string(), name.to_string());

        EfPanel::new()
            .title(tf_string(
                lang,
                format!("单游戏独立配置覆盖: {name}"),
                format!("PER-GAME OVERRIDE: {name}"),
            ))
            .code("OVERRIDE")
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        EfSegmented::new(
                            "osd-ov-style",
                            vec![tf(lang, "横向", "HORIZ").into(), tf(lang, "纵向", "VERT").into()],
                            style_ix,
                        )
                        .on_change(on_value(cx, move |this, ix: usize, _, cx| {
                            let style = if ix == 1 {
                                OsdStyle::Vertical
                            } else {
                                OsdStyle::Horizontal
                            };
                            this.patch_target(&n_style, cx, |p| p.style = Some(style));
                        })),
                    )
                    .child(
                        EfSegmented::new(
                            "osd-ov-pos",
                            ANCHORS[..OVERRIDE_ANCHORS]
                                .iter()
                                .map(|&(_, _, en)| SharedString::new_static(en))
                                .collect(),
                            pos_ix,
                        )
                        .on_change(on_value(cx, move |this, ix: usize, _, cx| {
                            if let Some(&(pos, _, _)) = ANCHORS[..OVERRIDE_ANCHORS].get(ix) {
                                this.patch_target(&n_pos, cx, |p| p.position = Some(pos));
                            }
                        })),
                    )
                    .child(ef_text(EfText::LabelCjk, tf(lang, "缩放", "SCALE"), ef.ink_secondary, cx))
                    .child(
                        EfStepper::new("osd-ov-scale", format!("{eff_scale}%"))
                            .on_dec(patch_click(cx, name, move |p| p.scale = Some(scale_dec)))
                            .on_inc(patch_click(cx, name, move |p| p.scale = Some(scale_inc))),
                    )
                    .child(ef_text(
                        EfText::LabelCjk,
                        tf(lang, "透明", "OPACITY"),
                        ef.ink_secondary,
                        cx,
                    ))
                    .child(
                        EfStepper::new("osd-ov-op", format!("{eff_op}%"))
                            .on_dec(patch_click(cx, name, move |p| p.opacity = Some(op_dec)))
                            .on_inc(patch_click(cx, name, move |p| p.opacity = Some(op_inc))),
                    )
                    .child(div().flex_1())
                    .child(
                        EfButton::new(
                            "osd-ov-reset",
                            tf(lang, "恢复继承全局", "RESET TO GLOBAL"),
                            ButtonKind::Text,
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.update_targets(cx, |list| {
                                if let Some(t) = list.iter_mut().find(|x| x.name == n_reset) {
                                    t.config = None;
                                }
                            });
                        })),
                    ),
            )
            .into_any_element()
    }

    fn render_library(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let status = match &self.overlay_status {
            Some(st) => {
                let mode = match st.mode {
                    OverlayMode::Inject => tf(lang, "游戏内直绘模式", "IN-GAME DIRECT"),
                    OverlayMode::Window => tf(lang, "安全悬浮窗口模式", "SAFE OVERLAY"),
                    OverlayMode::None => tf(lang, "待机", "IDLE"),
                };
                let api = match st.target.api {
                    GraphicsApi::Dx12 => "DX12",
                    GraphicsApi::Dx11 => "DX11",
                    GraphicsApi::Dx10 => "DX10",
                    GraphicsApi::Dx9 => "DX9",
                    GraphicsApi::Vulkan => "Vulkan",
                    GraphicsApi::OpenGl => "OpenGL",
                    GraphicsApi::Unknown => "—",
                };
                let exe_part = st
                    .target
                    .exe
                    .as_deref()
                    .map(|e| format!("{e} · "))
                    .unwrap_or_default();
                let ac_part = if let Some(ref vendor) = st.target.blocked_by {
                    format!("AC:{vendor}")
                } else if st.target.anticheat {
                    "AC:YES".to_string()
                } else {
                    "AC:NO".to_string()
                };
                let allow_part = if st.target.game {
                    if st.target.allowed {
                        tf(lang, " · 白名单:允许", " · ALLOW:YES")
                    } else {
                        tf(lang, " · 白名单:未授权", " · ALLOW:NO")
                    }
                } else {
                    ""
                };
                let pid = if st.target.pid == 0 {
                    "—".to_string()
                } else {
                    st.target.pid.to_string()
                };
                let reason = if lang.is_en() {
                    st.reason_en.clone()
                } else {
                    st.reason_zh.clone()
                };
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(4.))
                    // A mode change is a state threshold: one 3-blink flicker per new mode (G3).
                    .child(motion::flicker(
                        div().child(
                            EfChip::new("osd-ov-mode", mode, ChipKind::Status)
                                .tone(overlay_mode_tone(st.mode)),
                        ),
                        ("osd-ov-mode-fl", st.mode as usize),
                        3,
                        0,
                        cx,
                    ))
                    .child(ef_text(
                        EfText::Counter,
                        format!("{exe_part}PID {pid} · API {api} · {ac_part}{allow_part}"),
                        ef.ink_body,
                        cx,
                    ))
                    .child(ef_text(EfText::Caption, reason, ef.ink_secondary, cx))
            }
            None => v_flex().flex_1().min_w_0().child(ef_text(
                EfText::Caption,
                tf(
                    lang,
                    "当前未检测到活跃游戏（开启“游戏画面内直绘模式”并运行游戏后自动更新）",
                    "No active game detected (updates automatically when In-Game Direct Render is on)",
                ),
                ef.ink_secondary,
                cx,
            )),
        };

        let games = if self.games_loading && self.games.is_empty() {
            v_flex()
                .w_full()
                .gap(px(8.))
                .child(EfProgress::new("osd-lib-scan", 0.0, ProgressKind::Indeterminate))
                .child(ef_text(
                    EfText::Caption,
                    tf(
                        lang,
                        "正在扫描 Steam / Epic / GOG 游戏目录…",
                        "Scanning Steam / Epic / GOG libraries…",
                    ),
                    ef.ink_secondary,
                    cx,
                ))
                .into_any_element()
        } else if self.games.is_empty() {
            EfEmpty::new(tf(
                lang,
                "未检测到已知平台游戏目录（仍会自动识别运行中的游戏，也可手动添加白名单）",
                "No storefront games detected (running games are still auto-detected or can be whitelisted)",
            ))
            .into_any_element()
        } else {
            div()
                .relative()
                .w_full()
                .h(px(GAME_ROW_H * 5.0))
                .child(
                    v_virtual_list(
                        cx.entity().clone(),
                        "osd-games-vlist",
                        self.game_sizes.clone(),
                        move |view, visible_range, _window, cx| {
                            visible_range
                                .map(|g_ix| view.render_game_row(g_ix, lang, cx))
                                .collect()
                        },
                    )
                    .track_scroll(&self.games_scroll)
                    .size_full(),
                )
                .child(Scrollbar::vertical(&self.games_scroll))
                .into_any_element()
        };
        // A finished scan re-enters the games area (G3 list change); only the current key renders.
        let games = swap_in("osd-games-swap", self.games_epoch, SwapDir::None, games, window, cx);
        // Each probe result swaps in Up, replaying the banner's wipe.
        let result = self.overlay_msg.clone().map(|(msg, ok)| {
            swap_in(
                "osd-ov-result-swap",
                self.overlay_msg_seq,
                SwapDir::Up,
                EfHazardBanner::new("osd-ov-result", msg)
                    .tone(if ok { EfTone::Ok } else { EfTone::Danger })
                    .into_any_element(),
                window,
                cx,
            )
        });

        let game_count = self.games.len();
        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                EfSectionTitle::new(tf(
                    lang,
                    "反作弊安全保护与已发现游戏库",
                    "ANTI-CHEAT GUARD & GAME LIBRARY",
                ))
                .tag("SAFE")
                .index("06"),
            )
            .child(
                EfHazardBanner::new("osd-anticheat", tf(lang, "零封号机制", "ANTI-CHEAT SAFE"))
                    .desc(tf(
                        lang,
                        "启用前自动识别反作弊系统（EAC / BattlEye / Vanguard / ACE / Ricochet），遇到反作弊游戏时自动改用无侵入安全悬浮显示。",
                        "Automatically detects anti-cheat systems (EAC/BattlEye/Vanguard/ACE/Ricochet) and switches to a non-intrusive safe overlay.",
                    ))
                    .tone(EfTone::Ok),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.))
                    .items_start()
                    .child(status)
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(6.))
                            .child(
                                EfButton::new(
                                    "osd-ov-refresh",
                                    if self.overlay_busy {
                                        tf(lang, "探测中…", "PROBING…")
                                    } else {
                                        tf(lang, "刷新叠加状态", "REFRESH STATUS")
                                    },
                                    ButtonKind::Secondary,
                                )
                                .size(ButtonSize::Small)
                                .busy(self.overlay_busy)
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.refresh_overlay_status(lang, window, cx);
                                })),
                            )
                            .child(
                                EfButton::new(
                                    "osd-ov-attach",
                                    tf(lang, "探测附着前台", "ATTACH FOREGROUND"),
                                    ButtonKind::Secondary,
                                )
                                .size(ButtonSize::Small)
                                .busy(self.overlay_busy)
                                .disabled(!self.osd.inject)
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.attach_foreground_overlay(lang, window, cx);
                                })),
                            ),
                    ),
            )
            .children(result)
            .child(
                EfSectionTitle::new(tf_string(
                    lang,
                    format!("已自动发现游戏库 ({game_count} 款 · Steam / Epic / GOG)"),
                    format!("AUTO-DISCOVERED GAME LIBRARY ({game_count} · Steam / Epic / GOG)"),
                ))
                .action(
                    EfButton::new(
                        "osd-refresh-games",
                        if self.games_loading {
                            tf(lang, "扫描中…", "SCANNING…")
                        } else {
                            tf(lang, "重新扫描", "RESCAN")
                        },
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .busy(self.games_loading)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.load_game_library(true, window, cx);
                    })),
                ),
            )
            .child(games)
            .into_any_element()
    }

    fn render_game_row(&self, g_ix: usize, lang: Lang, cx: &mut Context<Self>) -> AnyElement {
        let ef = Ef::of(cx);
        let Some(g) = self.games.get(g_ix) else {
            return div().h(px(GAME_ROW_H)).into_any_element();
        };
        let open_path = g.path.clone();
        EfTableRow::new(("osd-game", g_ix))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .child(div().flex_none().w(px(72.)).child(EfChip::new(
                        ("osd-game-src", g_ix),
                        g.source.clone(),
                        ChipKind::Code,
                    )))
                    .child(
                        ef_text(EfText::Body, g.name.clone(), ef.ink, cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        ef_text(EfText::Caption, g.path.clone(), ef.ink_secondary, cx)
                            .max_w(px(260.))
                            .truncate(),
                    )
                    .child(
                        EfButton::new(("osd-game-dir", g_ix), tf(lang, "目录", "DIR"), ButtonKind::Text)
                            .size(ButtonSize::Small)
                            .on_click(move |_, _, cx| {
                                let rt = CorePilotGlobal::runtime(cx);
                                let p = open_path.clone();
                                cx.spawn(async move |cx| {
                                    let res = rt.spawn_bg(win_util::reveal_in_explorer(p)).await;
                                    cx.update(|cx| {
                                        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
                                        if matches!(res, Ok(Ok(()))) {
                                            CorePilotGlobal::toast(cx, EfTone::Ok, tf(lang, "目录 · 完成", "DIR · DONE"));
                                        } else {
                                            CorePilotGlobal::toast(cx, EfTone::Danger, tf(lang, "目录 · 失败", "DIR · FAILED"));
                                        }
                                    });
                                })
                                .detach();
                            }),
                    ),
            )
            .into_any_element()
    }

    /// The running-process picker; `t` is its presence (it stays drawn while it leaves).
    fn render_proc_modal(&self, lang: Lang, window: &mut Window, cx: &mut Context<Self>, t: f32) -> impl IntoElement {
        let ef = Ef::of(cx);
        let query = self.proc_filter.read(cx).value().trim().to_lowercase();
        let rows: Vec<AnyElement> = self
            .running_exes
            .iter()
            .filter(|e| query.is_empty() || e.contains(&query))
            .take(80)
            .map(|exe| {
                let w_exe = exe.clone();
                let b_exe = exe.clone();
                EfTableRow::new(name_id("osd-pm", exe))
                    .child(
                        ef_text(EfText::Body, exe.clone(), ef.ink, cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(6.))
                            .child(
                                EfButton::new(name_id("osd-pm-w", exe), tf(lang, "+ 显示", "+ SHOW"), ButtonKind::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if !this.show_proc_modal {
                                            return;
                                        }
                                        this.add_target_names(vec![w_exe.clone()], ListKind::White, cx);
                                        this.show_proc_modal = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                EfButton::new(name_id("osd-pm-b", exe), tf(lang, "+ 隐藏", "+ HIDE"), ButtonKind::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if !this.show_proc_modal {
                                            return;
                                        }
                                        this.add_target_names(vec![b_exe.clone()], ListKind::Black, cx);
                                        this.show_proc_modal = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        // User filtering is a G3 list change: the rows re-enter keyed by the query.
        let rows = swap_in(
            "osd-pm-rows",
            key_of(&query),
            SwapDir::None,
            v_flex().w_full().children(rows).into_any_element(),
            window,
            cx,
        );

        EfDialog::new(
            "osd-proc-modal",
            tf(lang, "从运行中进程添加目标", "PICK FROM RUNNING PROCESSES"),
        )
        .code("PROC")
        .width(560.)
        .presence(t)
        .on_close(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.show_proc_modal = false;
            cx.notify();
        }))
        .body(
            v_flex()
                .w_full()
                .gap(px(8.))
                .child(
                    EfInput::new("osd-proc-filter", &self.proc_filter)
                        .placeholder("筛选运行中进程…")
                        .cleanable(true),
                )
                .child(
                    div()
                        .w_full()
                        .max_h(px(420.))
                        .overflow_y_scrollbar()
                        .child(rows),
                ),
        )
    }
}

impl Render for ProtoOsdView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        if let Some(stage) = &mut self.stage {
            let vp = window.viewport_size();
            stage.size = (f32::from(vp.width), f32::from(vp.height));
        }
        if self.hud_stale {
            self.hud_stale = false;
            self.rebuild_hud(window);
        }
        let stage = self.stage.is_some().then(|| self.render_stage(lang, window, cx));
        let proc_modal_t = motion::leaving(
            "osd-proc-modal-presence",
            self.show_proc_modal,
            motion::dur::LEAVE,
            window,
            cx,
        );
        let regions = [
            self.render_row_live(lang, window, cx),
            self.render_row_style(lang, window, cx),
            self.render_taskbar(lang, window, cx),
            self.render_targets(lang, window, cx),
            self.render_library(lang, window, cx),
        ];
        let body = v_flex().w_full().gap(px(20.)).pb(px(24.)).children(
            regions.into_iter().enumerate().map(|(i, region)| {
                motion::enter_staggered(
                    div().w_full().child(region),
                    ("osd-sec", i),
                    i,
                    (0.0, motion::ENTER_RISE),
                    120,
                    cx,
                )
            }),
        );

        div()
            .relative()
            .size_full()
            .child(div().size_full().overflow_y_scrollbar().child(body))
            .when_some(proc_modal_t, |root, t| {
                root.child(self.render_proc_modal(lang, window, cx, t))
            })
            .children(stage)
    }
}

// =============================================================================
// Composition helpers
// =============================================================================

fn on_value<V: 'static, T: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let view = cx.entity();
    move |value, window, cx| {
        view.update(cx, |this, cx| f(this, value, window, cx));
    }
}

/// Click handler applying `f` to the OSD config through `update_osd`.
fn osd_click(
    cx: &Context<ProtoOsdView>,
    f: fn(&mut OsdConfig),
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = cx.entity();
    move |_, _, cx| view.update(cx, |this, cx| this.update_osd(cx, f))
}

/// Click handler applying `f` to the per-game override of `name`.
fn patch_click(
    cx: &Context<ProtoOsdView>,
    name: &str,
    f: impl Fn(&mut OsdConfigPatch) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let (view, name) = (cx.entity(), name.to_string());
    move |_, _, cx| view.update(cx, |this, cx| this.patch_target(&name, cx, &f))
}

/// `EfPlate` whose `EfToggle` writes one OSD flag.
fn flag_plate(
    id: &'static str,
    toggle_id: &'static str,
    title: &'static str,
    on: bool,
    set: fn(&mut OsdConfig, bool),
    cx: &Context<ProtoOsdView>,
) -> EfPlate {
    EfPlate::new(id, title).cluster(EfToggle::new(toggle_id, on).on_change(on_value(
        cx,
        move |this, next: bool, _, cx| this.update_osd(cx, |c| set(c, next)),
    )))
}

/// Compact `EfPlate` holding an `EfStepper`.
fn stepper_plate(
    id: &'static str,
    stepper_id: &'static str,
    label: &'static str,
    value: String,
    dec: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    inc: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> EfPlate {
    EfPlate::new(id, label)
        .size(PlateSize::Compact)
        .cluster(EfStepper::new(stepper_id, value).on_dec(dec).on_inc(inc))
}

/// Percent slider over an OSD fraction: drags update the view, release persists (`update_osd`).
fn osd_slider(
    id: &'static str,
    fraction: f64,
    (min, max, step): (f32, f32, f32),
    set: fn(&mut OsdConfig, f64),
    cx: &Context<ProtoOsdView>,
) -> EfSlider {
    let (lo, hi) = (f64::from(min) / 100.0, f64::from(max) / 100.0);
    EfSlider::new(id, ((fraction * 100.0) as f32).clamp(min, max), min, max)
        .step(step)
        .on_change(on_value(cx, move |this, v: f32, _, cx| {
            set(&mut this.osd, (f64::from(v) / 100.0).clamp(lo, hi));
            this.hud_stale = true;
            cx.notify();
        }))
        .on_commit(on_value(cx, move |this, v: f32, _, cx| {
            let value = (f64::from(v) / 100.0).clamp(lo, hi);
            this.update_osd(cx, move |c| set(c, value));
        }))
}

/// Knob block (10-hardware): plate with range caption and readout over a 34 px slider strip.
fn knob_block(
    id: &'static str,
    label: &'static str,
    range: &'static str,
    value: String,
    slider: EfSlider,
    cx: &App,
) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(EfPlate::new(id, label).sub(range).cluster(EfReadout::new(value).on_plate(true)))
        .child(
            h_flex()
                .w_full()
                .h(px(34.))
                .px(px(12.))
                .items_center()
                .bg(Ef::of(cx).surface_alt)
                .child(slider.ticks(11)),
        )
}

/// Expand/collapse (G3): `motion::expand` animates between 0 and the body's last measured
/// height; settled open the body lays out freely, settled closed it is not built.
fn fold<V: 'static>(
    id: &'static str,
    open: bool,
    window: &mut Window,
    cx: &mut Context<V>,
    body: impl FnOnce(&mut Window, &mut Context<V>) -> AnyElement,
) -> Option<AnyElement> {
    let t = motion::expand(id, open, 1.0, window, cx);
    if !open && t <= 0.0 {
        return None;
    }
    let key = Arc::new(ElementId::from(id));
    let natural = window
        .use_keyed_state(
            ElementId::NamedChild(key.clone(), SharedString::new_static("fold-h")),
            cx,
            |_, _| Rc::new(Cell::new(0.0_f32)),
        )
        .read(cx)
        .clone();
    let full = natural.get();
    let measured = div().relative().w_full().flex_shrink_0().child(body(window, cx)).child(
        canvas(
            move |bounds, _, _| {
                let h = f32::from(bounds.size.height);
                if h.is_finite() {
                    natural.set(h);
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0(),
    );
    let shown = motion::enter(
        measured,
        ElementId::NamedChild(key, SharedString::new_static("fold-in")),
        (0.0, motion::ENTER_RISE),
        0,
        cx,
    );
    if open && t >= 1.0 {
        return Some(shown);
    }
    Some(
        v_flex()
            .w_full()
            .h(px(full * t))
            .overflow_hidden()
            .child(shown)
            .into_any_element(),
    )
}

/// 18 px order-strip target with a 10 px icon; without a handler it is dimmed and inert.
fn order_target(
    id: impl Into<ElementId>,
    icon: EndfieldIcon,
    on_click: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    hover_ink: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ef = Ef::of(cx);
    let target = div()
        .flex_none()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center();
    let Some(on_click) = on_click else {
        return target
            .opacity(0.502)
            .child(endfield_icon(icon, 10.0, ef.on_dark_secondary))
            .into_any_element();
    };
    let id = id.into();
    let (hover, hovered) = motion::hover_state(id.clone(), window, cx);
    // Hover colour eases over `HOVER_COLOR` (MASTER 6.2).
    let t = motion::toward(id.clone(), hovered, motion::dur::HOVER_COLOR, window, cx);
    target
        .id(id)
        .cursor_pointer()
        .child(endfield_icon(icon, 10.0, motion::mix(ef.on_dark_secondary, hover_ink, t)))
        .on_hover(move |&h, _, cx| {
            hover.update(cx, |value, cx| {
                if *value != h {
                    *value = h;
                    cx.notify();
                }
            });
        })
        .on_click(on_click)
        .into_any_element()
}

/// `motion::swap` of one element: the stage holds `el` for `key`; a new key enters from `dir`.
/// Only the current key renders (the previous content is gone), so nothing is drawn twice. The
/// block wrapper gives the swap's full-size stage the content's own height.
fn swap_in(
    id: &'static str,
    key: u64,
    dir: SwapDir,
    el: AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let el = Cell::new(Some(el));
    div()
        .w_full()
        .child(motion::swap(
            id,
            key,
            dir,
            move |k, _, _| if k == key { el.take() } else { None },
            window,
            cx,
        ))
        .into_any_element()
}

/// Stable swap key of a string (a game name, a filter query).
fn key_of(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Element id made of `prefix` and a name (target exe), so per-control state follows the name.
fn name_id(prefix: &str, name: &str) -> ElementId {
    ElementId::Name(format!("{prefix}-{name}").into())
}

/// Stores `next` and reports whether it differed.
fn set_if_changed<T: PartialEq>(slot: &mut T, next: T) -> bool {
    if *slot == next {
        return false;
    }
    *slot = next;
    true
}

// =============================================================================
// Real HUD preview (60-ingame-hud.md H5)
// =============================================================================

/// The HUD face of `role`: Rajdhani at the role's weight.
fn hud_font(role: HudFont) -> Font {
    Font {
        weight: FontWeight(f32::from(role.weight())),
        ..font(hud::FONT_FAMILY)
    }
}

fn hud_run(role: HudFont, len: usize, color: Hsla) -> TextRun {
    TextRun {
        len,
        font: hud_font(role),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// `0xRRGGBBAA` of a HUD command.
fn hud_color(rgba: u32) -> Hsla {
    gpui_kit::rgba(rgba).into()
}

/// `HudMeasure` over the window's text system, in the faces the preview paints with.
struct GpuiMeasure<'a>(&'a Window);

impl HudMeasure for GpuiMeasure<'_> {
    fn width(&mut self, role: HudFont, scale: f32, text: &str) -> f32 {
        let run = hud_run(role, text.len(), Hsla::default());
        let line = self.0.text_system().layout_line(text, px(role.px(scale)), &[run], None);
        f32::from(line.width)
    }

    fn ascent(&mut self, role: HudFont, scale: f32) -> f32 {
        let ts = self.0.text_system();
        f32::from(ts.cap_height(ts.resolve_font(&hud_font(role)), px(role.px(scale))))
    }
}

/// Anchor and offsets of the block, as the overlay writer maps them.
fn hud_anchor(cfg: &OsdConfig) -> (u32, f32, f32) {
    match cfg.position {
        OsdPosition::Tl => (anchor::TOP_LEFT, 0.0, 0.0),
        OsdPosition::Tr => (anchor::TOP_RIGHT, 0.0, 0.0),
        OsdPosition::Tc => (anchor::TOP_CENTER, 0.0, 0.0),
        OsdPosition::Bl => (anchor::BOTTOM_LEFT, 0.0, 0.0),
        OsdPosition::Br => (anchor::BOTTOM_RIGHT, 0.0, 0.0),
        OsdPosition::Bc => (anchor::BOTTOM_CENTER, 0.0, 0.0),
        OsdPosition::Free => (anchor::FREE, cfg.free_x as f32, cfg.free_y as f32),
    }
}

/// HUD scale in preview px (logical, DPI 1).
fn hud_scale(cfg: &OsdConfig) -> f32 {
    cfg.scale.clamp(0.75, 2.0) as f32
}

/// The style, placement, thresholds, accent and metric mask of the block, as the overlay
/// writer (`overlay_inject::fill_block`) fills them.
fn fill_hud_config(b: &mut OsdSharedBlock, cfg: &OsdConfig, theme_style: &str) {
    b.style = u32::from(cfg.style == OsdStyle::Vertical);
    b.opacity = cfg.opacity as f32;
    b.rounded = u32::from(cfg.rounded);
    b.metric_mask = hud::KEYS
        .iter()
        .enumerate()
        .filter(|(_, key)| cfg.metrics.iter().any(|m| m == *key))
        .fold(0, |mask, (i, _)| mask | 1 << i);
    b.warn_load = cfg.tb_warn_load as f32;
    b.crit_load = cfg.tb_crit_load as f32;
    b.warn_temp = cfg.tb_warn_temp as f32;
    b.crit_temp = cfg.tb_crit_temp as f32;
    (b.anchor, b.pos_x, b.pos_y) = hud_anchor(cfg);
    b.scale = hud_scale(cfg);
    b.color_rgba = store::hex_to_rgba_u32(store::osd_palette_for(theme_style).fps);
}

/// The live readings of the block, as the overlay writer fills them; missing ones stay
/// unavailable (NaN / `MAX`), drawn as the HUD's dash. FPS stays unavailable: no game presents.
fn fill_hud_samples(
    b: &mut OsdSharedBlock,
    m: &corepilot_core::sysmon::Metrics,
    s: &corepilot_core::sensors::SensorSample,
    g: Option<&gpu::GpuOcInfo>,
) {
    let mb = |bytes: u64| (bytes / (1024 * 1024)).min(u64::from(u32::MAX - 1)) as u32;
    let nan = |v: Option<f32>| v.unwrap_or(f32::NAN);
    let rate = |v: Option<u64>| v.map_or(f32::NAN, |v| v as f32);
    let g = g.filter(|g| g.available);
    let vram = g.filter(|g| g.mem_total_bytes > 0);
    let nonzero = |v: u32| (v != 0).then_some(v as f32);

    b.cpu_load = m.cpu_overall;
    b.cpu_temp = nan(s.cpu_temp);
    b.cpu_clock_mhz = nan(s.cpu_clock.map(|v| v as f32));
    b.cpu_power_w = nan(s.cpu_power);

    b.gpu_load = nan(g.map(|g| g.utilization_gpu as f32).or(s.gpu_pct));
    b.gpu_temp = nan(g.filter(|g| g.temp_valid).map(|g| g.temperature as f32).or(s.gpu_temp));
    b.gpu_power_w = nan(g.filter(|g| g.power_valid).map(|g| g.power_usage_w as f32).or(s.gpu_power));
    b.gpu_clock_mhz = nan(g.and_then(|g| nonzero(g.graphics_clock)));
    b.gpu_mem_clock_mhz = nan(g.and_then(|g| nonzero(g.mem_clock)));
    b.gpu_fan_pct = nan(g.map(|g| g.fan_speed_pct as f32));

    (b.vram_used_mb, b.vram_total_mb) = match (vram, s.vram_used, s.vram_total) {
        (Some(g), _, _) => (mb(g.mem_used_bytes), mb(g.mem_total_bytes)),
        (None, Some(used), Some(total)) => (mb(used), mb(total)),
        _ => (u32::MAX, u32::MAX),
    };
    b.vram_used_bytes = vram.map(|g| g.mem_used_bytes).or(s.vram_used).unwrap_or(u64::MAX);
    (b.ram_used_mb, b.ram_total_mb, b.ram_used_bytes) = if m.mem_total > 0 {
        (mb(m.mem_used), mb(m.mem_total), m.mem_used)
    } else {
        (u32::MAX, u32::MAX, u64::MAX)
    };

    b.disk_pct = nan(s.disk_pct);
    b.disk_read_bps = rate(s.disk_read);
    b.disk_write_bps = rate(s.disk_write);
    b.net_down_bps = rate(s.net_down);
    b.net_up_bps = rate(s.net_up);
}

/// Replays the HUD's commands with its top-left corner at `origin`: rects as quads, lines and
/// triangles as paths, text as the pre-shaped lines on their baselines.
fn paint_hud(hud: &HudPreview, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let at = |x: f32, y: f32| origin + point(px(x), px(y));
    let mut lines = hud.lines.iter();
    for cmd in &hud.frame.cmds {
        match *cmd {
            HudCmd::Rect { x, y, w, h, rgba } => {
                window.paint_quad(fill(Bounds::new(at(x, y), size(px(w), px(h))), hud_color(rgba)));
            }
            HudCmd::Capsule { x, y, w, h, rgba } => {
                window.paint_quad(
                    fill(Bounds::new(at(x, y), size(px(w), px(h))), hud_color(rgba)).corner_radii(px(h / 2.)),
                );
            }
            HudCmd::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                rgba,
            } => {
                let mut path = PathBuilder::stroke(px(width));
                path.move_to(at(x0, y0));
                path.line_to(at(x1, y1));
                if let Ok(path) = path.build() {
                    window.paint_path(path, hud_color(rgba));
                }
            }
            HudCmd::Tri { a, b, c, rgba } => {
                let mut path = PathBuilder::fill();
                path.move_to(at(a[0], a[1]));
                path.line_to(at(b[0], b[1]));
                path.line_to(at(c[0], c[1]));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, hud_color(rgba));
                }
            }
            HudCmd::Text { x, baseline, .. } => {
                if let Some(line) = lines.next() {
                    let top = at(x, baseline) - point(px(0.), line.ascent);
                    let _ = line.paint(top, line.ascent + line.descent, TextAlign::Left, None, window, cx);
                }
            }
        }
    }
}

/// Preview scene: dot floor on the lower 46 %, its 1 px top edge, corner marks inset 8 px.
fn paint_preview_scene(window: &mut Window, bounds: Bounds<Pixels>, grid: Hsla) {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) || w <= 16.0 || h <= 16.0 {
        return;
    }
    let floor_h = h * 0.46;
    let floor_top = y + h - floor_h;
    shape::paint_dot_floor(
        window,
        Bounds::new(point(px(x), px(floor_top)), size(px(w), px(floor_h))),
        8,
        48.0,
        grid,
    );
    window.paint_quad(fill(
        Bounds::new(point(px(x), px(floor_top)), size(px(w), px(1.0))),
        grid,
    ));
    shape::paint_corner_marks(
        window,
        Bounds::new(point(px(x + 8.0), px(y + 8.0)), size(px(w - 16.0), px(h - 16.0))),
        10.0,
        1.0,
        0.0,
        grid,
    );
}

fn status_tone(kind: OsdVisibilityKind) -> EfTone {
    match kind {
        OsdVisibilityKind::ShownGame | OsdVisibilityKind::ShownDesktop => EfTone::Ok,
        OsdVisibilityKind::HiddenNotGame | OsdVisibilityKind::HiddenBlacklist => EfTone::Notice,
        OsdVisibilityKind::HiddenMasterOff => EfTone::Neutral,
    }
}

fn overlay_mode_tone(mode: OverlayMode) -> EfTone {
    match mode {
        OverlayMode::Inject => EfTone::Ok,
        OverlayMode::Window => EfTone::Notice,
        OverlayMode::None => EfTone::Neutral,
    }
}

/// Index of `pos` among the first `count` anchors, or `count` (nothing selected).
fn anchor_ix(pos: OsdPosition, count: usize) -> usize {
    ANCHORS
        .iter()
        .take(count)
        .position(|&(p, _, _)| p == pos)
        .unwrap_or(count)
}

/// Index of the palette style, or the style count (nothing selected) for an unknown style.
fn palette_ix(style: &str) -> usize {
    OSD_PALETTE_STYLES
        .iter()
        .position(|&(id, _, _)| style.eq_ignore_ascii_case(id))
        .unwrap_or(OSD_PALETTE_STYLES.len())
}

/// Tab index of the metric filter: 0 = all categories, else 1 + the `CATS` position.
fn metric_cat_ix(cat: Option<OsdCategory>) -> usize {
    cat.and_then(|c| CATS.iter().position(|&(x, _, _)| x == c))
        .map_or(0, |p| p + 1)
}

// =============================================================================
// Formatting Helpers
// =============================================================================

fn metric_label(key: &str, lang: Lang) -> &'static str {
    ALL_METRICS
        .iter()
        .find(|m| m.key == key)
        .map(|m| if lang.is_en() { m.en } else { m.zh })
        .unwrap_or("—")
}

fn normalize_exe_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .to_lowercase();
    if base.ends_with(".exe") {
        base
    } else {
        format!("{base}.exe")
    }
}

fn is_valid_hex(s: &str) -> bool {
    let h = s.trim().trim_start_matches('#');
    h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A stored `#RRGGBB` / `RRGGBB` color, or the token `fallback` when it is malformed.
fn parse_hex_hsla(hex: &str, fallback: Hsla) -> Hsla {
    let h = hex.trim().trim_start_matches('#');
    if !is_valid_hex(h) {
        return fallback;
    }
    u32::from_str_radix(h, 16).map_or(fallback, |v| gpui_kit::rgb(v).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proto_osd_status_tone_follows_visibility() {
        assert!(matches!(status_tone(OsdVisibilityKind::ShownGame), EfTone::Ok));
        assert!(matches!(status_tone(OsdVisibilityKind::ShownDesktop), EfTone::Ok));
        assert!(matches!(status_tone(OsdVisibilityKind::HiddenNotGame), EfTone::Notice));
        assert!(matches!(status_tone(OsdVisibilityKind::HiddenBlacklist), EfTone::Notice));
        assert!(matches!(status_tone(OsdVisibilityKind::HiddenMasterOff), EfTone::Neutral));
    }

    #[test]
    fn proto_osd_overlay_mode_tone() {
        assert!(matches!(overlay_mode_tone(OverlayMode::Inject), EfTone::Ok));
        assert!(matches!(overlay_mode_tone(OverlayMode::Window), EfTone::Notice));
        assert!(matches!(overlay_mode_tone(OverlayMode::None), EfTone::Neutral));
    }

    #[test]
    fn proto_osd_anchor_ix_limits_to_count() {
        assert_eq!(anchor_ix(OsdPosition::Tl, ANCHORS.len()), 0);
        assert_eq!(anchor_ix(OsdPosition::Free, ANCHORS.len()), 6);
        assert_eq!(anchor_ix(OsdPosition::Br, OVERRIDE_ANCHORS), 5);
        // Free is not an override option: nothing selected.
        assert_eq!(anchor_ix(OsdPosition::Free, OVERRIDE_ANCHORS), OVERRIDE_ANCHORS);
    }

    #[test]
    fn proto_osd_palette_ix_is_case_insensitive() {
        assert_eq!(palette_ix("endfield"), 0);
        assert_eq!(palette_ix("SANDSTONE"), 6);
        assert_eq!(palette_ix("unknown"), OSD_PALETTE_STYLES.len());
    }

    #[test]
    fn proto_osd_hud_block_mirrors_config() {
        let mut cfg = OsdConfig {
            metrics: vec!["cpu.util".into(), "net.down".into()],
            position: OsdPosition::Free,
            free_x: 0.25,
            free_y: 0.5,
            scale: 3.0,
            style: OsdStyle::Vertical,
            ..OsdConfig::default()
        };
        let mut b = OsdSharedBlock::default();
        fill_hud_config(&mut b, &cfg, "endfield");
        assert_eq!(b.metric_mask, 1 << 4 | 1 << 22);
        assert_eq!((b.anchor, b.pos_x, b.pos_y), (anchor::FREE, 0.25, 0.5));
        assert_eq!((b.scale, b.style), (2.0, 1));
        cfg.position = OsdPosition::Br;
        assert_eq!(hud_anchor(&cfg), (anchor::BOTTOM_RIGHT, 0.0, 0.0));
    }

    #[test]
    fn proto_osd_metric_cat_ix_offsets_all_tab() {
        assert_eq!(metric_cat_ix(None), 0);
        for (i, &(cat, _, _)) in CATS.iter().enumerate() {
            assert_eq!(metric_cat_ix(Some(cat)), i + 1);
        }
    }
}
