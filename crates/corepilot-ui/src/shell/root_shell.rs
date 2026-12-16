//! Frameless *Arknights: Endfield* Spatial Command Shell (`RootShell`).
//!
//! Owns:
//! - The 40 px frameless bezel (`WindowControlArea::Drag`, no background): the `COREPILOT` mark on
//!   the hub, the `HUB [ESC]` back cluster in every other chamber, the `CMD` palette button, the
//!   theme toggle and the native `WindowControlArea::{Min, Max, Close}` areas
//! - Lazy per-chamber entity router (`Orbital`, `HardwareBay`, `ControlNexus`, `StorageTopography`,
//!   `ProtocolsOverlay`) shown through one directional `motion::swap` stage, with `Esc`, `Q`, `E`,
//!   `Ctrl+,`, `Alt+F4` action handling, and `Tab` / `Shift+Tab` moving focus between tab stops
//!   (kept inside the active focus trap of a modal overlay, R4.1 H)
//! - ONE view-owned, occlusion- & generation-gated telemetry tick (`2 Hz` on Orbital, `1 Hz` on
//!   sub-pages for REC count, 0 Hz when occluded, auto-cancelled when the GPUI window closes)
//! - The `Ctrl+K` command palette, the shell toasts and the global `UpdaterModalView` overlay
//!   (mounted ONLY while open).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use chrono::Local;
use corepilot_core::events::{CoreEvent, StoreSection};
use corepilot_core::win_util;
use corepilot_theme::ef::motion::{self, ParallaxTracker, SwapDir, dur};
use corepilot_theme::ef::shape::{self, Cut};
use corepilot_theme::ef::{
    BadgeKind, ButtonKind, ButtonSize, ChipKind, Ef, EfBadge, EfButton, EfChip, EfIconButton,
    EfInput, EfKeycap, EfScrim, EfTagPair, EfText, EfTextExt as _, EfToast, EfTone,
    IconButtonKind, WEDGE_ROW_H, ef_text, focus, spaced,
};
use corepilot_theme::{
    CubicBezier, EndfieldFonts, EndfieldIcon, EndfieldMode, FxTier, Lang, PerspectiveQuad,
    apply_mode, ef_transition, endfield_icon, perspective_quad_path, tf,
};
use gpui_kit::base::{InteractiveElementExt as _, TextSelection, h_flex, v_flex};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{GlobalState, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Background, Bounds, Context, Div, ElementId, Entity,
    FocusHandle, Focusable as _, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseMoveEvent, ParentElement as _, Path, Pixels, Render,
    RenderOnce, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, WeakEntity, Window, WindowControlArea, canvas, div, fill,
    linear_color_stop, linear_gradient, point, px, size,
};

use crate::app_model::{
    CorePilotGlobal, HardwareUnit, NavTarget, NexusSection, ProtocolSection, ShellInbox,
    SpatialChamber, sync_theme_globals_from_store,
};
use crate::model_assets::ModelCacheGlobal;
use crate::shell::orbital_hub::{self, OrbitalHubView, compact_cpu_name};
use crate::views::control_nexus::ControlNexusView;
use crate::views::hardware_bay::HardwareBayView;
use crate::views::protocols_overlay::ProtocolsOverlayView;
use crate::views::storage_topo::StorageTopoView;
use crate::views::updater_modal::UpdaterModalView;
use crate::{
    CloseOrBack, FocusNext, FocusPrev, NextUnit, OpenSettings, PrevUnit, QuitApp, ToggleOrbital,
};

/// Custom frameless Endfield top chrome height (`40px`).
pub const SPATIAL_BEZEL_HEIGHT: f32 = 40.0;

const ROOT_KEY_CONTEXT: &str = "CorePilotRoot";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum CommandKind {
    NavOrbital,
    NavCpu,
    NavGpu,
    NavFans,
    NavSmu,
    NavNexusPerf,
    NavNexusProcs,
    NavNexusReports,
    NavNexusServices,
    NavStorage,
    NavOptimize,
    NavOsd,
    NavSettings,
    ActionOneClickOptimize,
    ActionTrimRam,
    ActionPurgeStandby,
    ActionCleanTemp,
    ActionFlushDns,
    ActionPowerUltimate,
    ActionPowerHigh,
    ActionPowerBalanced,
    ActionToggleOsd,
    ActionToggleTheme,
    ActionToggleLanguage,
}

#[derive(Clone, Copy)]
struct CommandEntry {
    kind: CommandKind,
    icon: EndfieldIcon,
    zh: &'static str,
    en: &'static str,
    cat_zh: &'static str,
    cat_en: &'static str,
    keywords: &'static str,
    shortcut: Option<&'static str>,
}

const COMMAND_PALETTE_ITEMS: &[CommandEntry] = &[
    CommandEntry {
        kind: CommandKind::NavOrbital,
        icon: EndfieldIcon::Orbital,
        zh: "空间中枢",
        en: "Orbital Hub",
        cat_zh: "导航",
        cat_en: "NAV",
        keywords: "home hub orbital zhuye zhongshu 主页",
        shortcut: Some("Ctrl+1"),
    },
    CommandEntry {
        kind: CommandKind::NavCpu,
        icon: EndfieldIcon::Cpu,
        zh: "核心与算力",
        en: "CPU & Core Assignment",
        cat_zh: "硬件湾",
        cat_en: "HARDWARE",
        keywords: "cpu ccd affinity core 亲和性 核心",
        shortcut: Some("Ctrl+2"),
    },
    CommandEntry {
        kind: CommandKind::NavGpu,
        icon: EndfieldIcon::Gpu,
        zh: "GPU 超频引擎",
        en: "GPU Overclock Engine",
        cat_zh: "硬件湾",
        cat_en: "HARDWARE",
        keywords: "gpu oc nvml nvapi overclock 显卡 超频",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavFans,
        icon: EndfieldIcon::Fan,
        zh: "热控与风扇曲线",
        en: "Thermal & Fan Curves",
        cat_zh: "硬件湾",
        cat_en: "HARDWARE",
        keywords: "fan thermal curve autotune 风扇 温控 曲线",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavSmu,
        icon: EndfieldIcon::Smu,
        zh: "AMD SMU / Curve Optimizer",
        en: "AMD SMU / Curve Optimizer",
        cat_zh: "硬件湾",
        cat_en: "HARDWARE",
        keywords: "amd smu pbo co ryzen 降压",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavNexusPerf,
        icon: EndfieldIcon::Oscilloscope,
        zh: "实时性能示波",
        en: "Live Performance Nexus",
        cat_zh: "中枢",
        cat_en: "NEXUS",
        keywords: "perf monitor telemetry graph 性能 监控",
        shortcut: Some("Ctrl+3"),
    },
    CommandEntry {
        kind: CommandKind::NavNexusProcs,
        icon: EndfieldIcon::Processes,
        zh: "进程矩阵",
        en: "Process Matrix",
        cat_zh: "中枢",
        cat_en: "NEXUS",
        keywords: "task manager process pid 进程 任务管理器",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavNexusReports,
        icon: EndfieldIcon::Reports,
        zh: "游戏性能简报",
        en: "Game Performance Reports",
        cat_zh: "中枢",
        cat_en: "NEXUS",
        keywords: "game fps report record history 帧率 简报 录制",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavNexusServices,
        icon: EndfieldIcon::Services,
        zh: "启动项与服务",
        en: "Startup & Services",
        cat_zh: "中枢",
        cat_en: "NEXUS",
        keywords: "startup service winsvc 启动 服务",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavStorage,
        icon: EndfieldIcon::Storage,
        zh: "存储空间地形",
        en: "Storage Topography",
        cat_zh: "存储",
        cat_en: "STORAGE",
        keywords: "disk storage mft treemap 磁盘 空间 扫描",
        shortcut: Some("Ctrl+4"),
    },
    CommandEntry {
        kind: CommandKind::NavOptimize,
        icon: EndfieldIcon::Optimize,
        zh: "系统优化与定时任务",
        en: "System Optimize & Cron",
        cat_zh: "协议",
        cat_en: "PROTOCOL",
        keywords: "optimize tweak cron automation 优化 定时 清理",
        shortcut: Some("Ctrl+5"),
    },
    CommandEntry {
        kind: CommandKind::NavOsd,
        icon: EndfieldIcon::Osd,
        zh: "游戏叠加与任务栏监控",
        en: "OSD & Taskbar Monitor",
        cat_zh: "协议",
        cat_en: "PROTOCOL",
        keywords: "osd overlay taskbar hud 叠加 任务栏",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::NavSettings,
        icon: EndfieldIcon::Settings,
        zh: "系统设置",
        en: "Settings",
        cat_zh: "协议",
        cat_en: "PROTOCOL",
        keywords: "settings config theme hotkey netfix 设置 网络",
        shortcut: Some("Ctrl+6"),
    },
    CommandEntry {
        kind: CommandKind::ActionOneClickOptimize,
        icon: EndfieldIcon::Bolt,
        zh: "一键全项优化（内存 + 临时 + DNS + 电源）",
        en: "Run One-Click Full Optimize",
        cat_zh: "快捷动作",
        cat_en: "ACTION",
        keywords: "one click optimize boost all 一键 优化 加速",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionTrimRam,
        icon: EndfieldIcon::Optimize,
        zh: "释放空闲内存 (Trim Working Sets)",
        en: "Trim Working Sets (Free RAM)",
        cat_zh: "快捷动作",
        cat_en: "ACTION",
        keywords: "ram memory trim working set 内存 释放",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionPurgeStandby,
        icon: EndfieldIcon::Optimize,
        zh: "清理备用内存缓存 (Purge Standby)",
        en: "Purge Standby Memory Cache",
        cat_zh: "快捷动作",
        cat_en: "ACTION",
        keywords: "standby cache islc ram memory 备用 缓存 清理",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionCleanTemp,
        icon: EndfieldIcon::Storage,
        zh: "清理系统与用户临时文件",
        en: "Clean System & User Temp Files",
        cat_zh: "快捷动作",
        cat_en: "ACTION",
        keywords: "temp clean junk files 临时 垃圾 清理",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionFlushDns,
        icon: EndfieldIcon::Network,
        zh: "刷新 DNS 解析缓存",
        en: "Flush DNS Resolver Cache",
        cat_zh: "快捷动作",
        cat_en: "ACTION",
        keywords: "dns flush network netfix 刷新 网络",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionPowerUltimate,
        icon: EndfieldIcon::Bolt,
        zh: "电源计划：切换至「卓越性能」",
        en: "Power Plan: Switch to Ultimate Performance",
        cat_zh: "电源",
        cat_en: "POWER",
        keywords: "power plan ultimate performance 电源 卓越 性能",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionPowerHigh,
        icon: EndfieldIcon::Bolt,
        zh: "电源计划：切换至「高性能」",
        en: "Power Plan: Switch to High Performance",
        cat_zh: "电源",
        cat_en: "POWER",
        keywords: "power plan high performance 电源 高性能",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionPowerBalanced,
        icon: EndfieldIcon::Bolt,
        zh: "电源计划：切换至「平衡」",
        en: "Power Plan: Switch to Balanced",
        cat_zh: "电源",
        cat_en: "POWER",
        keywords: "power plan balanced 电源 平衡",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionToggleOsd,
        icon: EndfieldIcon::Osd,
        zh: "切换游戏叠加 OSD 开关",
        en: "Toggle In-Game / Desktop OSD",
        cat_zh: "开关",
        cat_en: "TOGGLE",
        keywords: "osd overlay toggle switch 叠加 开关",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionToggleTheme,
        icon: EndfieldIcon::Sun,
        zh: "切换深色 / 浅色主题（暗黑全息 ↔ 陶瓷浅白）",
        en: "Toggle Dark / Light Theme (Obsidian ↔ Alabaster)",
        cat_zh: "外观",
        cat_en: "APPEARANCE",
        keywords: "theme dark light obsidian alabaster 主题 深色 浅色",
        shortcut: None,
    },
    CommandEntry {
        kind: CommandKind::ActionToggleLanguage,
        icon: EndfieldIcon::Settings,
        zh: "切换界面语言（中文 ↔ English）",
        en: "Toggle Interface Language (中文 ↔ English)",
        cat_zh: "外观",
        cat_en: "APPEARANCE",
        keywords: "language lang zh en chinese english 语言 中文 英文",
        shortcut: None,
    },
];

/// Lower-cased search text of every palette command, built once.
static COMMAND_HAYSTACKS: LazyLock<Vec<String>> = LazyLock::new(|| {
    COMMAND_PALETTE_ITEMS
        .iter()
        .map(|item| {
            format!(
                "{} {} {} {} {} {}",
                item.zh.to_lowercase(),
                item.en.to_ascii_lowercase(),
                item.cat_zh.to_lowercase(),
                item.cat_en.to_ascii_lowercase(),
                item.keywords,
                item.shortcut.unwrap_or("").to_ascii_lowercase()
            )
        })
        .collect()
});

/// Indices into `COMMAND_PALETTE_ITEMS` of the commands matching every token of `query` (all of
/// them for a blank query). Recomputed only when the query changes.
fn filter_command_items(query: &str) -> Vec<usize> {
    let trimmed = query.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    COMMAND_HAYSTACKS
        .iter()
        .enumerate()
        .filter(|(_, haystack)| tokens.iter().all(|t| haystack.contains(t)))
        .map(|(ix, _)| ix)
        .collect()
}

/// Extract raw Win32 `HWND` (`isize`) from a GPUI [`Window`], or `0` if unavailable.
pub fn extract_hwnd(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window) {
        Ok(handle) => match handle.as_raw() {
            RawWindowHandle::Win32(win32) => win32.hwnd.get(),
            _ => 0,
        },
        Err(_) => 0,
    }
}

/// Immediately aborts a background Tokio task when its owning GPUI view is dropped on close-to-tray.
struct AbortOnDrop(Option<Box<dyn FnOnce()>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(abort) = self.0.take() {
            abort();
        }
    }
}

/// Element id of the bezel CMD button, shared by `CmdButton` and the `EfButton` it renders.
const CMD_BUTTON_ID: &str = "bezel-cmd";
/// Element ids of the bezel back cluster and of the back icon button inside it.
const BACK_CLUSTER_ID: &str = "bezel-back-cluster";
const BACK_BUTTON_ID: &str = "bezel-back";

/// Footer version line (R3#6).
const VERSION_LABEL: &str = concat!("COREPILOT v", env!("CARGO_PKG_VERSION"));

/// Command palette geometry (S4 Revisions B and C), logical px: the column's plate width, how far
/// the list reaches left of the plate (its clip must hold the key), the plate's inner side padding
/// and the 45° cut of its bottom-left corner.
const COL_W: f32 = 432.0;
const COL_GUTTER: f32 = 36.0;
const COL_PAD: f32 = 20.0;
const COL_CUT: f32 = 44.0;
/// Row height, gap between rows of one section, section head height, gap above every section
/// head but the first, gap below every section head (S4 Revision C, C7: the key's overhang must
/// not cover the head's text), and the plate's status strip.
const PALETTE_ROW_H: f32 = 30.0;
const ROW_GAP: f32 = 2.0;
const SECTION_HEAD_H: f32 = 24.0;
const SECTION_GAP: f32 = 12.0;
const HEAD_GAP: f32 = 8.0;
const FOOT_H: f32 = 30.0;
/// Detail block: its widest, and the stage width below which it, the slash and the leaf are not
/// mounted.
const DETAIL_MAX_W: f32 = 420.0;
const DETAIL_MIN_STAGE_W: f32 = 940.0;
/// The list's padding, top and bottom: its clip must hold the key's overhang.
const LIST_PAD: f32 = 12.0;
/// The key (S4 Revision C, C3): how far its left end reaches out of the plate, how far it runs
/// past the list's right edge, its heights at its right and left ends, how far it floats above
/// its row's middle, its corner radius, its backing plate's offset (right, down) and the height
/// of the yellow lip under it.
const KEY_OUT: f32 = 30.0;
const KEY_OVER: f32 = 12.0;
const KEY_HR: f32 = 34.0;
const KEY_HL: f32 = 44.0;
const KEY_LIFT: f32 = 4.0;
const KEY_R: f32 = 5.0;
const KEY_BACK: (f32, f32) = (6.0, 5.0);
const KEY_LIP: f32 = 3.0;
/// The leaf (S4 Revision C, C4): its hinge's distance left of the plate's left edge, its height,
/// its true width, how far it is swung back when open (degrees), its corner radius in its own
/// plane, and its backing's distance behind the face, growth on every side and drop.
const HOLO_HINGE: f32 = 86.0;
const HOLO_H: f32 = 410.0;
const HOLO_W: f32 = 860.0;
const HOLO_YAW: f32 = 40.0;
const HOLO_R: f32 = 14.0;
const HOLO_BACK: f32 = 22.0;
const HOLO_GROW: f32 = 8.0;
const HOLO_DROP: f32 = 6.0;
/// Height of the shell's footer strip (S2): the palette's stage is the viewport less the bezel
/// and this.
const SHELL_FOOTER_H: f32 = 24.0;
/// The one slope of the palette: the design system's wedge (12 over a 42 px row).
const SLOPE: f32 = shape::WEDGE / WEDGE_ROW_H;
/// Id of the focus trap the open palette holds (R4.1 H4; the palette is not built on `EfDialog`).
const PALETTE_TRAP_ID: &str = "cmd-palette-trap";
/// Key the palette's parallax tracker writes and its planes read.
const PALETTE_PARALLAX_ID: &str = "cmd-parallax";

/// How far the slanted end of a band `row_h` tall leans.
fn band_slant(row_h: f32) -> f32 {
    row_h * SLOPE
}

/// The hub's camera (40° vertical field of view, principal point at the stage centre) over a
/// stage `w × h`, tilted about the stage centre by the pointer (`yaw`, `pitch` in radians).
#[derive(Clone, Copy, Debug)]
struct HoloCam {
    w: f32,
    h: f32,
    yaw: f32,
    pitch: f32,
}

impl HoloCam {
    /// The world point `p` (stage px, `z` growing away from the viewer) projected to stage px.
    fn project(&self, p: [f32; 3]) -> (f32, f32) {
        let d = self.h * 0.5 / (20.0_f32.to_radians()).tan();
        let (x, y, z) = (p[0] - self.w * 0.5, p[1] - self.h * 0.5, p[2]);
        let x1 = x * self.yaw.cos() + z * self.yaw.sin();
        let z1 = -x * self.yaw.sin() + z * self.yaw.cos();
        let y2 = y * self.pitch.cos() - z1 * self.pitch.sin();
        let z2 = y * self.pitch.sin() + z1 * self.pitch.cos();
        let k = d / (d + z2).max(1.0);
        (self.w * 0.5 + x1 * k, self.h * 0.5 + y2 * k)
    }
}

/// The leaf's top and bottom on a stage `h` tall: a little above eye level, its top at least 24
/// below the stage's.
fn leaf_span(h: f32) -> (f32, f32) {
    let y0 = (h * 0.5 - 285.0).max(24.0);
    (y0, y0 + HOLO_H)
}

/// The world point of the leaf hinged at `x_h` and swung by `theta` (radians): `u` from the
/// hinge along the leaf, at height `y`, `dz` behind it along its normal.
fn leaf_point(x_h: f32, theta: f32, u: f32, y: f32, dz: f32) -> [f32; 3] {
    [x_h - u * theta.cos() + dz * theta.sin(), y, u * theta.sin() + dz * theta.cos()]
}

/// Distance from the hinge of tick `i` of the ladder of `n` matches.
fn ladder_u(i: f32, n: usize) -> f32 {
    40.0 + (HOLO_W - 80.0) * (i + 0.5) / n.max(1) as f32
}

/// The key over a box that starts at `x0`, is `w` wide and has its middle at `yc`, popped by `a`:
/// taller at its left end (nearer), which reaches out of the plate slanted by the palette's slope.
/// Corners as top-left, top-right, bottom-right, bottom-left.
fn key_quad(x0: f32, w: f32, yc: f32, a: f32) -> [(f32, f32); 4] {
    let hl = PALETTE_ROW_H + (KEY_HL - PALETTE_ROW_H) * a;
    let hr = PALETTE_ROW_H + (KEY_HR - PALETTE_ROW_H) * a;
    let xl = x0 + COL_GUTTER - KEY_OUT * a;
    let xr = x0 + w + KEY_OVER;
    [
        (xl + band_slant(hl), yc - hl / 2.0),
        (xr, yc - hr / 2.0),
        (xr, yc + hr / 2.0),
        (xl, yc + hl / 2.0),
    ]
}

/// Section of the palette list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaletteSection {
    Navigate,
    Actions,
    Toggles,
}

impl PaletteSection {
    /// Head title as (zh, en).
    fn title(self) -> (&'static str, &'static str) {
        match self {
            Self::Navigate => ("导航", "NAVIGATE"),
            Self::Actions => ("动作", "ACTIONS"),
            Self::Toggles => ("开关", "TOGGLES"),
        }
    }
}

fn section_of(kind: CommandKind) -> PaletteSection {
    match kind {
        CommandKind::NavOrbital
        | CommandKind::NavCpu
        | CommandKind::NavGpu
        | CommandKind::NavFans
        | CommandKind::NavSmu
        | CommandKind::NavNexusPerf
        | CommandKind::NavNexusProcs
        | CommandKind::NavNexusReports
        | CommandKind::NavNexusServices
        | CommandKind::NavStorage
        | CommandKind::NavOptimize
        | CommandKind::NavOsd
        | CommandKind::NavSettings => PaletteSection::Navigate,
        CommandKind::ActionOneClickOptimize
        | CommandKind::ActionTrimRam
        | CommandKind::ActionPurgeStandby
        | CommandKind::ActionCleanTemp
        | CommandKind::ActionFlushDns
        | CommandKind::ActionPowerUltimate
        | CommandKind::ActionPowerHigh
        | CommandKind::ActionPowerBalanced => PaletteSection::Actions,
        CommandKind::ActionToggleOsd
        | CommandKind::ActionToggleTheme
        | CommandKind::ActionToggleLanguage => PaletteSection::Toggles,
    }
}

/// The sections of `matches` in order as (section, first place in `matches`, count); sections
/// without a match are left out.
fn section_runs(matches: &[usize]) -> Vec<(PaletteSection, usize, usize)> {
    let mut runs: Vec<(PaletteSection, usize, usize)> = Vec::new();
    for (place, &item) in matches.iter().enumerate() {
        let section = section_of(COMMAND_PALETTE_ITEMS[item].kind);
        match runs.last_mut() {
            Some((last, _, count)) if *last == section => *count += 1,
            _ => runs.push((section, place, 1)),
        }
    }
    runs
}

/// Index, among the palette list's children (section heads count), of the row at `place`.
fn list_child(matches: &[usize], place: usize) -> usize {
    let heads = section_runs(matches)
        .iter()
        .take_while(|&&(_, first, _)| first <= place)
        .count();
    place + heads
}

/// Distance from the top of the list's content (below its padding) to the top of the row at
/// `place`: every section up to the row's adds its gap (not the first), its head and the gap below
/// the head, then a row and its gap for every row of it before `place`.
fn row_top(matches: &[usize], place: usize) -> f32 {
    let mut top = 0.0;
    for (n, &(_, first, count)) in section_runs(matches).iter().enumerate() {
        if first > place {
            break;
        }
        if n > 0 {
            top += SECTION_GAP;
        }
        let before = (place - first).min(count);
        top += SECTION_HEAD_H + HEAD_GAP + before as f32 * (PALETTE_ROW_H + ROW_GAP);
    }
    top
}

/// The detail block's numeral row as (label, numeral): the shortcut's key after its `+` (label
/// `CTRL +`), else the entry's 1-based `place` among the matches, two digits, labelled `INDEX`.
fn hero_numeral(shortcut: Option<&str>, place: usize) -> (String, String) {
    match shortcut.and_then(|keys| keys.split_once('+')) {
        Some((mods, key)) => (format!("{} +", mods.to_ascii_uppercase()), key.to_string()),
        None => ("INDEX".to_string(), format!("{place:02}")),
    }
}

/// The back plane's slash on a stage `w × h`: two parallelograms leaning left as they go down by
/// `h * SLOPE`, 96 and 6 wide, starting at `w - COL_W - 250` and 110 further right. Corners as
/// top-left, top-right, bottom-right, bottom-left, relative to the stage.
fn slash_quads(w: f32, h: f32) -> [[(f32, f32); 4]; 2] {
    let lean = h * SLOPE;
    let s0 = w - COL_W - 250.0;
    let quad = |x: f32, width: f32| {
        [
            (x, 0.0),
            (x + width, 0.0),
            (x + width - lean, h),
            (x - lean, h),
        ]
    };
    [quad(s0, 96.0), quad(s0 + 110.0, 6.0)]
}

/// The plate's foot on a plate `w × h`: the status strip, its left side following the cut.
/// Corners as in `slash_quads`, relative to the plate.
fn foot_quad(w: f32, h: f32) -> [(f32, f32); 4] {
    [
        (COL_CUT - FOOT_H, h - FOOT_H),
        (w, h - FOOT_H),
        (w, h),
        (COL_CUT, h),
    ]
}

/// Fills the quad `corners` (top-left, top-right, bottom-right, bottom-left) offset by `origin`.
fn fill_quad(window: &mut Window, origin: (f32, f32), corners: [(f32, f32); 4], color: Hsla) {
    let at = |(x, y): (f32, f32)| point(px(origin.0 + x), px(origin.1 + y));
    let quad = PerspectiveQuad::new(at(corners[0]), at(corners[1]), at(corners[2]), at(corners[3]));
    if let Some(path) = perspective_quad_path(quad) {
        window.paint_path(path, color);
    }
}

/// `(x, y, w, h)` of `bounds` when finite and at least 1 px on both sides.
fn paint_area(bounds: Bounds<Pixels>) -> Option<(f32, f32, f32, f32)> {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let finite = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
    (finite && w >= 1.0 && h >= 1.0).then_some((x, y, w, h))
}

/// Shape of the column's plate: its bottom-left corner cut by `COL_CUT`.
const PLATE_CUT: Cut = Cut {
    bl: true,
    ..Cut::NONE
};

/// The column's plate over `bounds` (the column less its gutter): the cut fill, a 1 px line down
/// its left edge to the cut, the foot, and the hatch over the foot's last 48 px.
fn paint_column_plate(window: &mut Window, bounds: Bounds<Pixels>, dk: &Ef) {
    let Some((x, y, w, h)) = paint_area(bounds) else {
        return;
    };
    shape::paint_chamfer(window, bounds, COL_CUT, PLATE_CUT, dk.surface);
    let edge = Bounds::new(point(px(x), px(y)), size(px(1.0), px((h - COL_CUT).max(0.0))));
    window.paint_quad(fill(edge, dk.line_soft));
    fill_quad(window, (x, y), foot_quad(w, h), dk.band);
    let hatch = Bounds::new(
        point(px(x + w - 48.0), px(y + h - FOOT_H)),
        size(px(48.0), px(FOOT_H)),
    );
    shape::paint_hatch(window, hatch, dk.on_dark.opacity(0.196));
}

/// The plate's thickness: its shape moved by (-12, +12) inside the column `bounds`.
fn paint_back_plate(window: &mut Window, bounds: Bounds<Pixels>, dk: &Ef) {
    let Some((x, y, w, h)) = paint_area(bounds) else {
        return;
    };
    let plate = Bounds::new(
        point(px(x + COL_GUTTER - 12.0), px(y + 12.0)),
        size(px(w - COL_GUTTER), px(h)),
    );
    shape::paint_chamfer(window, plate, COL_CUT, PLATE_CUT, dk.on_yellow.opacity(0.392));
}

/// The back plane's slash over the stage `bounds`.
fn paint_slash(window: &mut Window, bounds: Bounds<Pixels>, dk: &Ef) {
    let Some((x, y, w, h)) = paint_area(bounds) else {
        return;
    };
    let [wide, thin] = slash_quads(w, h);
    fill_quad(window, (x, y), wide, dk.on_dark.opacity(0.039));
    fill_quad(window, (x, y), thin, dk.on_dark.opacity(0.102));
}

/// Paints `paths` one after another with nothing between them, so the renderer batches them.
fn paint_paths(
    window: &mut Window,
    paths: impl IntoIterator<Item = (Option<Path<Pixels>>, Background)>,
) {
    for (path, fill) in paths {
        if let Some(path) = path {
            window.paint_path(path, fill);
        }
    }
}

/// The key's plate over its element's `bounds` (S4 Revision C, C3), popped by `a`, its backing
/// shifted by the pointer `par`: the backing and its outline, the yellow lip, the face and its
/// outline.
fn paint_key(window: &mut Window, bounds: Bounds<Pixels>, a: f32, par: (f32, f32), dk: &Ef) {
    let Some((x, y, w, h)) = paint_area(bounds) else {
        return;
    };
    let white = dk.capsule_hover;
    let q = key_quad(x, w, y + h * 0.5, a);
    let (dx, dy) = (KEY_BACK.0 + par.0 * 3.0, KEY_BACK.1 + par.1 * 2.0);
    let grow = [(-2.0, -2.0), (0.0, -2.0), (0.0, 2.0), (-2.0, 2.0)];
    let mut back = q;
    for (corner, (gx, gy)) in back.iter_mut().zip(grow) {
        *corner = (corner.0 + gx + dx, corner.1 + gy + dy);
    }
    let back = shape::round_poly(&back, KEY_R + 2.0);
    let lip = [
        (q[3].0 + KEY_R, q[3].1),
        q[2],
        (q[2].0, q[2].1 + KEY_LIP),
        (q[3].0 + KEY_R + band_slant(KEY_LIP), q[3].1 + KEY_LIP),
    ];
    let face = shape::round_poly(&q, KEY_R);
    let face_fill = linear_gradient(
        180.,
        linear_color_stop(dk.plate.opacity(0.961), 0.),
        linear_color_stop(dk.plate.opacity(0.784), 1.),
    );
    paint_paths(
        window,
        [
            (shape::poly_path(&back), white.opacity(0.392).into()),
            (shape::poly_stroke(&back, 1.0), white.opacity(0.392).into()),
            (shape::poly_path(&lip), dk.yellow.into()),
            (shape::poly_path(&face), face_fill),
            (shape::poly_stroke(&face, 1.3), white.opacity(0.784).into()),
        ],
    );
}

/// What the leaf's canvas paints with this frame (S4 Revision C, C4 and C5).
#[derive(Clone, Copy, Debug)]
struct HoloFrame {
    /// The pointer's tilt of the camera, radians.
    yaw: f32,
    pitch: f32,
    /// The leaf's swing, radians.
    theta: f32,
    /// The key's glide (its row's `row_top`, slid) and its pop.
    key_y: f32,
    a: f32,
    /// The number of matches, and the place the long tick has slid to.
    n: usize,
    ladder: f32,
}

/// The key as it is on screen (window px) for the list's `list` bounds and vertical scroll
/// offset `off`, at glide `key_y` and pop `a`; `None` when its middle lies outside the list.
fn key_in_view(list: Bounds<Pixels>, off: f32, key_y: f32, a: f32) -> Option<[(f32, f32); 4]> {
    let top = f32::from(list.origin.y);
    let bottom = top + f32::from(list.size.height);
    let mid = top + LIST_PAD + key_y + off - KEY_LIFT * a + PALETTE_ROW_H / 2.0;
    let (left, width) = (f32::from(list.origin.x), f32::from(list.size.width));
    (top..=bottom)
        .contains(&mid)
        .then(|| key_quad(left, width, mid, a))
}

/// The leaf over the stage `bounds` seen through the hub's camera: its backing, face and inner
/// rim, the fan to the key while the key is in view (read from the list's `scroll` this frame),
/// then the ladder's ticks while something matches.
fn paint_holo(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    frame: HoloFrame,
    scroll: &ScrollHandle,
    dk: &Ef,
) {
    let Some((x, y, w, h)) = paint_area(bounds) else {
        return;
    };
    let white = dk.capsule_hover;
    let cam = HoloCam {
        w,
        h,
        yaw: frame.yaw,
        pitch: frame.pitch,
    };
    let x_h = w - COL_W - HOLO_HINGE;
    let (y0, y1) = leaf_span(h);
    let leaf = |u: f32, ly: f32, dz: f32| {
        let (sx, sy) = cam.project(leaf_point(x_h, frame.theta, u, ly, dz));
        (x + sx, y + sy)
    };
    let sheet = |u0: f32, u1: f32, ya: f32, yb: f32, r: f32, dz: f32| -> Vec<(f32, f32)> {
        shape::round_poly(&[(u1, ya), (u0, ya), (u0, yb), (u1, yb)], r)
            .into_iter()
            .map(|(u, ly)| leaf(u, ly, dz))
            .collect()
    };
    let g = HOLO_GROW;
    let backing = sheet(
        -g,
        HOLO_W + g,
        y0 - g + HOLO_DROP,
        y1 + g + HOLO_DROP,
        HOLO_R + 4.0,
        HOLO_BACK,
    );
    let face = sheet(0.0, HOLO_W, y0, y1, HOLO_R, 0.0);
    let inner = sheet(6.0, HOLO_W - 6.0, y0 + 6.0, y1 - 6.0, HOLO_R - 5.0, 0.0);
    let backing_fill = linear_gradient(
        90.,
        linear_color_stop(white.opacity(0.102), 0.),
        linear_color_stop(white.opacity(0.392), 0.6),
    );
    let face_fill = linear_gradient(
        90.,
        linear_color_stop(dk.plate.opacity(0.349), 0.),
        linear_color_stop(dk.plate.opacity(0.784), 0.5),
    );
    let mut paths = vec![
        (shape::poly_path(&backing), backing_fill),
        (shape::poly_stroke(&backing, 1.0), white.opacity(0.392).into()),
        (shape::poly_path(&face), face_fill),
        (shape::poly_stroke(&face, 1.3), white.opacity(0.784).into()),
        (shape::poly_stroke(&inner, 1.0), white.opacity(0.251).into()),
    ];
    let key = if frame.n > 0 {
        key_in_view(scroll.bounds(), f32::from(scroll.offset().y), frame.key_y, frame.a)
    } else {
        None
    };
    if let Some(k) = key {
        let (top, bottom) = (leaf(0.0, y0 + HOLO_R, 0.0), leaf(0.0, y1 - HOLO_R, 0.0));
        let fan_fill = linear_gradient(
            90.,
            linear_color_stop(white.opacity(0.039), 0.),
            linear_color_stop(white.opacity(0.196), 1.),
        );
        let side = |from: (f32, f32), to: (f32, f32)| {
            shape::line_quad(from, to, 1.0).and_then(|quad| shape::poly_path(&quad))
        };
        paths.push((shape::poly_path(&[top, k[0], k[3], bottom]), fan_fill));
        paths.push((side(k[0], top), white.opacity(0.392).into()));
        paths.push((side(k[3], bottom), white.opacity(0.392).into()));
    }
    paint_paths(window, paths);
    if frame.n == 0 {
        return;
    }
    // A tick spans its two projected ends at the upper end's x.
    let tick = |window: &mut Window, u: f32, from: f32, width: f32, color: Hsla| {
        let (tx, ty) = leaf(u, y1 - from, 0.0);
        let (_, by) = leaf(u, y1 - 14.0, 0.0);
        let origin = point(px(tx - width * 0.5), px(ty));
        let extent = size(px(width), px((by - ty).max(0.0)));
        window.paint_quad(fill(Bounds::new(origin, extent), color));
    };
    for i in 0..frame.n {
        let u = ladder_u(i as f32, frame.n);
        tick(window, u, 22.0, 1.0, dk.plate_ink.opacity(0.4));
    }
    let u = ladder_u(frame.ladder, frame.n);
    tick(window, u, 38.0, 2.4, dk.plate_ink.opacity(0.961));
}

/// A shell toast is shown until `TOAST_SHOWN`, then leaves through its swap until `TOAST_GONE`.
const TOAST_SHOWN: Duration = Duration::from_millis(dur::TOAST_HOLD);
const TOAST_GONE: Duration = Duration::from_millis(dur::TOAST_HOLD + dur::LEAVE);
/// Visible toast cap (the old notification list kept at most 10), slot height and slot pitch
/// (40 px toast + 8 gap).
const TOAST_MAX: usize = 10;
const TOAST_H: f32 = 40.0;
const TOAST_PITCH: f32 = TOAST_H + 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ToastPhase {
    Shown,
    Leaving,
    Gone,
}

fn toast_phase(elapsed: Duration) -> ToastPhase {
    if elapsed < TOAST_SHOWN {
        ToastPhase::Shown
    } else if elapsed < TOAST_GONE {
        ToastPhase::Leaving
    } else {
        ToastPhase::Gone
    }
}

/// Time left until the toast's next phase change, `None` once it is gone.
fn toast_next_wake(elapsed: Duration) -> Option<Duration> {
    [TOAST_SHOWN, TOAST_GONE]
        .into_iter()
        .find(|edge| elapsed < *edge)
        .map(|edge| edge - elapsed)
}

/// Text of a shell toast made of a title and a message (S6).
fn toast_line(title: &str, msg: impl std::fmt::Display) -> SharedString {
    SharedString::from(format!("{title} · {msg}"))
}

struct ShellToast {
    id: u64,
    text: SharedString,
    tone: EfTone,
    born: Instant,
}

/// Stage swap direction of a chamber change (S3): into the hub rises, out of the hub follows the
/// launch vector the hub recorded, between chambers follows the rank order.
fn stage_dir(prev_rank: u64, next_rank: u64, launch: Option<(f32, f32)>) -> SwapDir {
    if next_rank == 0 {
        SwapDir::None
    } else if prev_rank == 0 {
        launch.map_or(SwapDir::None, |(x, y)| SwapDir::Vector(x, y))
    } else if next_rank > prev_rank {
        SwapDir::Forward
    } else {
        SwapDir::Back
    }
}

/// Whether a view's theme request for `requested` presses the shell's theme button (R4.1 F). The
/// button flips the polarity the stage is heading to (the dip's target, else the one shown), so
/// the request presses it exactly when that polarity is not `requested` already: a request for
/// the mode shown at rest does nothing, and every request ends on the mode it asked for.
fn theme_request_presses(
    shown: EndfieldMode,
    dip: Option<EndfieldMode>,
    requested: EndfieldMode,
) -> bool {
    dip.unwrap_or(shown) != requested
}

/// Most repeats of a `Tab` / `Shift+Tab` move that left focus outside the active trap (R4.1 H4).
const TRAP_MAX_REPEATS: usize = 64;

/// Repeats `step` on `state` until `inside` holds, at most `max` times; whether `inside` holds in
/// the end.
fn repeat_until<S>(
    state: &mut S,
    max: usize,
    mut step: impl FnMut(&mut S),
    mut inside: impl FnMut(&mut S) -> bool,
) -> bool {
    for _ in 0..max {
        if inside(state) {
            return true;
        }
        step(state);
    }
    inside(state)
}

/// `Tab` / `Shift+Tab` (R4.1 H): `step` moves focus to the next / previous tab stop in document
/// order. While a modal overlay holds a trap and focus is not inside it, the same move is repeated
/// until it is, at most `TRAP_MAX_REPEATS` times; if it never is (the overlay has no tab stop), the
/// trap itself takes focus.
fn move_focus(step: fn(&mut Window, &mut App), window: &mut Window, cx: &mut App) {
    step(window, cx);
    let Some(trap) = focus::active_trap(cx) else {
        return;
    };
    let mut at = (window, cx);
    let inside = repeat_until(
        &mut at,
        TRAP_MAX_REPEATS,
        |(window, cx)| step(window, cx),
        |(window, cx)| trap.contains_focused(window, cx),
    );
    if !inside {
        let (window, cx) = at;
        trap.focus(window, cx);
    }
}

/// Opacity of the Overdrive registration lines at `frac` (0..1) of `dur::PAGE`:
/// 0 → 0.392 at 18 % → 0.196 at 70 % → 0, linear between the keys.
fn reg_opacity(frac: f32) -> f32 {
    const KEYS: [(f32, f32); 4] = [(0.0, 0.0), (0.18, 0.392), (0.70, 0.196), (1.0, 0.0)];
    if !(frac > 0.0 && frac < 1.0) {
        return 0.0;
    }
    KEYS.windows(2)
        .find(|pair| frac <= pair[1].0)
        .map_or(0.0, |pair| {
            let ((t0, a0), (t1, a1)) = (pair[0], pair[1]);
            a0 + (a1 - a0) * (frac - t0) / (t1 - t0)
        })
}

/// Overdrive registration lines over the stage: 1 px rules at 33 % and 66 % of each axis.
fn paint_registration(window: &mut Window, bounds: Bounds<Pixels>, color: Hsla) {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let finite = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
    if !finite || w < 1.0 || h < 1.0 {
        return;
    }
    for f in [0.33, 0.66] {
        let row = Bounds::new(point(px(x), px(y + h * f)), size(px(w), px(1.0)));
        let column = Bounds::new(point(px(x + w * f), px(y)), size(px(1.0), px(h)));
        window.paint_quad(fill(row, color));
        window.paint_quad(fill(column, color));
    }
}

/// Footer CPU + optimization line (R3#7).
fn footer_meta(cpu_short: &str, lang: Lang, opt_enabled: bool) -> SharedString {
    let opt_tag = if opt_enabled {
        tf(lang, "亲和优化 ON", "OPT ON")
    } else {
        tf(lang, "亲和优化 OFF", "OPT OFF")
    };
    SharedString::from(format!("· {cpu_short} · {opt_tag}"))
}

fn set_flag(flag: &Entity<bool>, on: bool, cx: &mut App) {
    flag.update(cx, |value, cx| {
        if *value != on {
            *value = on;
            cx.notify();
        }
    });
}

/// Wraps a bezel control so pressing it never arms the bezel window drag (P9 reads
/// `default_prevented`).
fn no_drag(control: impl IntoElement) -> impl IntoElement {
    div()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(control)
}

/// 32×28 native minimize / maximize area; its `surface_alt` hover fill fades in over `HOVER_COLOR`.
fn win_control(
    id: &'static str,
    area: WindowControlArea,
    icon: EndfieldIcon,
    ef: &'static Ef,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let (hover, hovered) = motion::hover_state(id, window, cx);
    let t = motion::toward(id, hovered, dur::HOVER_COLOR, window, cx);
    div()
        .id(id)
        .relative()
        .w(px(32.0))
        .h(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx))
        .when(t > 0.0, |control| {
            control.child(div().absolute().inset_0().bg(ef.surface_alt).opacity(t))
        })
        .child(endfield_icon(icon, 13.0, ef.ink_body))
}

/// Bezel back cluster (S1): icon button, label and keycap form one click target. It renders in
/// the element-id scope of the icon button's parent, so hovering anywhere on the cluster drives
/// the icon button's own hover flag.
#[derive(IntoElement)]
struct BackCluster {
    label: &'static str,
    shell: WeakEntity<RootShell>,
}

impl RenderOnce for BackCluster {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ef = Ef::of(cx);
        let (hover, hovered) = motion::hover_state(BACK_CLUSTER_ID, window, cx);
        let (icon_hover, icon_hovered) = window.with_id(BACK_CLUSTER_ID, |window| {
            motion::hover_state(BACK_BUTTON_ID, window, cx)
        });
        if icon_hovered != hovered {
            icon_hover.update(cx, |value, _| *value = hovered);
        }
        let shell = self.shell;
        h_flex()
            .id(BACK_CLUSTER_ID)
            .h_full()
            .gap(px(8.0))
            .items_center()
            .cursor_pointer()
            .on_hover(move |hovered, _, cx| set_flag(&hover, *hovered, cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, window, cx| {
                shell
                    .update(cx, |shell, cx| shell.navigate_to(NavTarget::Orbital, window, cx))
                    .ok();
            })
            .child(EfIconButton::new(
                BACK_BUTTON_ID,
                EndfieldIcon::ChevronLeft,
                IconButtonKind::Back,
            ))
            .child(ef_text(EfText::Button, self.label, ef.ink, cx))
            .child(EfKeycap::new("ESC"))
    }
}

/// Bezel CMD button and its `CTRL+K` keycap (S1), one click target toggling the palette. It
/// renders in the same element-id scope as its `EfButton`, so it holds the button's own press
/// flag (pressed fill) while the palette is open and releases it on close.
#[derive(IntoElement)]
struct CmdButton {
    open: bool,
    label: &'static str,
    shell: WeakEntity<RootShell>,
}

impl RenderOnce for CmdButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (press, pressed) = motion::press_state(CMD_BUTTON_ID, window, cx);
        let held = window.use_keyed_state("bezel-cmd-held", cx, |_, _| false);
        let was_held = *held.read(cx);
        if (self.open && !pressed) || (!self.open && was_held && pressed) {
            press.update(cx, |value, _| *value = self.open);
        }
        if was_held != self.open {
            held.update(cx, |value, _| *value = self.open);
        }
        let button_shell = self.shell.clone();
        let key_shell = self.shell;
        no_drag(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(
                    EfButton::new(CMD_BUTTON_ID, self.label, ButtonKind::Secondary)
                        .size(ButtonSize::Small)
                        .on_click(move |_, window, cx| {
                            button_shell
                                .update(cx, |shell, cx| shell.toggle_command_palette(window, cx))
                                .ok();
                        }),
                )
                .child(EfKeycap::new("CTRL+K").id("bezel-cmd-key").on_click(
                    move |_, window, cx| {
                        key_shell
                            .update(cx, |shell, cx| shell.toggle_command_palette(window, cx))
                            .ok();
                    },
                )),
        )
    }
}

/// Section head of the palette list: `// 导航 NAVIGATE ——— 13` (S4 Revision B).
fn section_head(
    section: PaletteSection,
    count: usize,
    first: bool,
    lang: Lang,
    cx: &App,
) -> impl IntoElement {
    let dk = Ef::dark();
    let s = dk.on_dark_secondary;
    let (zh, en) = section.title();
    h_flex()
        .flex_none()
        .h(px(SECTION_HEAD_H))
        .when(!first, |head| head.mt(px(SECTION_GAP)))
        .mb(px(HEAD_GAP))
        .ml(px(COL_GUTTER + COL_PAD))
        .mr(px(COL_PAD))
        .items_center()
        .gap(px(8.0))
        .child(ef_text(EfText::Label, "//", s, cx))
        .when(lang.is_zh(), |head| head.child(ef_text(EfText::LabelCjk, zh, s, cx)))
        .child(ef_text(EfText::Label, en, s, cx))
        .child(div().flex_1().h(px(1.0)).bg(dk.line_soft))
        .child(ef_text(EfText::Counter, format!("{count:02}"), s, cx))
}

/// One palette command row (S4 Revisions B and C). Its entrance is keyed by the command, so a row
/// keeps it while the filter moves it, and a command that newly matches enters. A row is its strip
/// and its content in fixed colours; the selected row mounts its strip only, its content being on
/// the key that floats over it.
#[derive(IntoElement)]
struct PaletteRow {
    entry: &'static CommandEntry,
    ix: usize,
    selected: bool,
    lang: Lang,
    shell: WeakEntity<RootShell>,
}

impl RenderOnce for PaletteRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let dk = Ef::dark();
        let (entry, ix, lang) = (self.entry, self.ix, self.lang);
        let kind = entry.kind;
        let key = kind as usize;
        let label = if lang.is_zh() { EfText::LabelCjk } else { EfText::Label };
        let hover_shell = self.shell.clone();
        let click_shell = self.shell;
        let row = h_flex()
            .id(("cmd-item", key))
            .relative()
            .flex_none()
            .w_full()
            .h(px(PALETTE_ROW_H))
            .mb(px(ROW_GAP))
            .pl(px(COL_GUTTER + COL_PAD + 4.0))
            .pr(px(COL_PAD + 4.0))
            .gap(px(10.0))
            .items_center()
            .cursor_pointer()
            .on_mouse_move(move |_, _, cx| {
                hover_shell
                    .update(cx, |shell, cx| {
                        if shell.cmd_palette_open && shell.cmd_selected_ix != ix {
                            shell.cmd_selected_ix = ix;
                            cx.notify();
                        }
                    })
                    .ok();
            })
            .on_click(move |_, window, cx| {
                click_shell
                    .update(cx, |shell, cx| {
                        if shell.cmd_palette_open {
                            shell.execute_command(kind, window, cx);
                        }
                    })
                    .ok();
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(COL_GUTTER + COL_PAD - 6.0))
                    .right(px(COL_PAD - 6.0))
                    .bg(dk.surface_alt.opacity(0.5)),
            )
            .when(!self.selected, |row| {
                row.child(endfield_icon(entry.icon, 14.0, dk.on_dark_secondary))
                    .child(
                        ef_text(EfText::Tab, tf(lang, entry.zh, entry.en), dk.on_dark, cx)
                            .min_w_0()
                            .truncate(),
                    )
                    .child(div().flex_1())
                    .when_some(entry.shortcut, |row, shortcut| row.child(EfKeycap::new(shortcut)))
                    .child(
                        ef_text(
                            label,
                            tf(lang, entry.cat_zh, entry.cat_en),
                            dk.on_dark_secondary,
                            cx,
                        )
                        .flex_none()
                        .w(px(64.0))
                        .text_right()
                        .whitespace_nowrap(),
                    )
            });
        motion::enter_staggered(row, ("cmd-row-in", key), ix, (10.0, 0.0), 0, cx)
    }
}

/// What the palette layer is built from (S4 Revision B).
struct PaletteView<'a> {
    shell: &'a WeakEntity<RootShell>,
    input: Option<&'a Entity<InputState>>,
    matches: &'a [usize],
    selected: usize,
    lang: Lang,
    scroll: &'a ScrollHandle,
    trap: Option<&'a FocusHandle>,
}

/// The key (S4 Revision C, C3): one ceramic plate for the whole list, mounted as the list's last
/// child while something matches. It floats `KEY_LIFT * a` above the row `key_y` below the list's
/// content top, glides from row to row and shows `entry` at once. It has no id, no handler and
/// does not occlude: hover and click reach the row under it.
fn palette_key(
    entry: &'static CommandEntry,
    lang: Lang,
    key_y: f32,
    a: f32,
    par: (f32, f32),
    cx: &App,
) -> AnyElement {
    let dk = Ef::dark();
    let label = if lang.is_zh() { EfText::LabelCjk } else { EfText::Label };
    let content = h_flex()
        .absolute()
        .inset_0()
        .pl(px(COL_GUTTER + COL_PAD + 4.0))
        .pr(px(COL_PAD + 4.0))
        .gap(px(10.0))
        .items_center()
        .child(endfield_icon(entry.icon, 14.0, dk.plate_icon))
        .child(
            ef_text(EfText::Section, tf(lang, entry.zh, entry.en), dk.plate_ink, cx)
                .min_w_0()
                .truncate(),
        )
        .child(div().flex_1())
        .when_some(entry.shortcut, |content, shortcut| content.child(EfKeycap::new(shortcut)))
        .child(
            ef_text(
                label,
                tf(lang, entry.cat_zh, entry.cat_en),
                dk.plate_ink_secondary,
                cx,
            )
            .flex_none()
            // With a shortcut its keycap stays in the column of the rows' keycaps; without one
            // the category keeps its own width (only the name may shrink).
            .when(entry.shortcut.is_some(), |category| category.w(px(64.0)))
            .text_right()
            .whitespace_nowrap(),
        );
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(LIST_PAD + key_y - KEY_LIFT * a))
        .h(px(PALETTE_ROW_H))
        .opacity(a)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| paint_key(window, bounds, a, par, dk),
            )
            .absolute()
            .inset_0(),
        )
        .child(content)
        .into_any_element()
}

/// The detail block's content for the swap key `key` (a `CommandKind`, `u64::MAX` for no match):
/// what is selected, set large, right-aligned and in ink, on the leaf.
fn detail_content(key: u64, matches: &[usize], lang: Lang, cx: &App) -> AnyElement {
    let dk = Ef::dark();
    let found = COMMAND_PALETTE_ITEMS
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.kind as u64 == key);
    let (label, numeral) = match found {
        Some((item, entry)) => {
            let place = matches.iter().position(|&m| m == item).map_or(0, |p| p + 1);
            hero_numeral(entry.shortcut, place)
        }
        None => hero_numeral(None, 0),
    };
    let entry = found.map(|(_, entry)| entry);
    let crumb = entry.map_or_else(|| "// CMD".to_string(), |e| format!("// CMD / {}", e.cat_en));
    let title = entry.map_or(tf(lang, "未找到匹配命令", "No matching commands"), |e| {
        tf(lang, e.zh, e.en)
    });
    let rule_line = div()
        .relative()
        .mt(px(14.0))
        .w(px(330.0))
        .h(px(1.0))
        .bg(dk.plate_ink.opacity(0.4))
        .child(
            div()
                .absolute()
                .left(px(-3.0))
                .top(px(-2.5))
                .w(px(6.0))
                .h(px(6.0))
                .rounded_full()
                .bg(dk.plate_ink),
        );
    v_flex()
        .items_end()
        .text_right()
        .child(ef_text(EfText::Crumb, crumb, dk.plate_ink_secondary, cx))
        .child(
            h_flex()
                .items_end()
                .gap(px(10.0))
                .mt(px(14.0))
                .child(ef_text(EfText::Label, label, dk.plate_ink_secondary, cx))
                .child(ef_text(EfText::Numeral, numeral, dk.plate_ink, cx)),
        )
        .child(
            ef_text(EfText::ChamberTitle, title, dk.plate_ink, cx)
                .mt(px(10.0))
                .line_clamp(2)
                .text_right(),
        )
        .when_some(entry.filter(|_| lang.is_zh()), |block, entry| {
            block.child(
                ef_text(EfText::Label, entry.en, dk.plate_ink_secondary, cx)
                    .mt(px(8.0))
                    .max_w_full()
                    .truncate(),
            )
        })
        .child(rule_line)
        .when_some(entry, |block, entry| {
            block.child(
                h_flex()
                    .items_center()
                    .mt(px(14.0))
                    .justify_end()
                    .child(EfKeycap::new("ENTER"))
                    .child(
                        ef_text(EfText::Caption, tf(lang, "执行", "RUN"), dk.plate_ink_secondary, cx)
                            .ml(px(8.0)),
                    )
                    .child(div().ml(px(18.0)).child(EfTagPair::new(
                        tf(lang, "类别", "CAT"),
                        tf(lang, entry.cat_zh, entry.cat_en),
                    ))),
            )
        })
        .into_any_element()
}

/// The column's parts (S4 Revision B), put together by the stage once it knows the key.
struct PaletteColumn {
    back_plate: AnyElement,
    plate: Div,
    header: Div,
    search: Div,
    list: Stateful<Div>,
    foot: Div,
}

impl PaletteColumn {
    /// The column `cmd-col`, with `key` as the last child of its list.
    fn with_key(self, key: Option<AnyElement>) -> AnyElement {
        div()
            .id("cmd-col")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(COL_W + COL_GUTTER))
            .child(self.back_plate)
            .child(self.plate)
            .child(
                v_flex()
                    .absolute()
                    .inset_0()
                    .child(self.header)
                    .child(self.search)
                    .child(self.list.children(key))
                    .child(self.foot),
            )
            .into_any_element()
    }
}

/// The palette's stage (S4 Revisions B and C), built where `ParallaxTracker` mounts: every keyed
/// amount (the opening clock, the key's and the ladder's slides, the parallax) is read in its
/// scope and handed down. The opening clock restarts with every opening, since the palette mounts
/// under a new generation of its swap. Paint order: dim, back plane, leaf, detail block and the
/// ladder's reading, column (the key inside its list), tracker.
#[derive(IntoElement)]
struct PaletteStage {
    wide: bool,
    /// What the key shows: the selected command, `None` when nothing matches.
    entry: Option<&'static CommandEntry>,
    /// The selected row's place among the matches and its `row_top`, and the number of matches.
    place: usize,
    row_top: f32,
    n: usize,
    lang: Lang,
    scroll: ScrollHandle,
    detail: Option<AnyElement>,
    column: PaletteColumn,
}

impl RenderOnce for PaletteStage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dk = Ef::dark();
        let (par_x, par_y) = motion::parallax(PALETTE_PARALLAX_ID, window, cx);
        // C5: the key pops, the leaf swings open from edge-on fading in, and the ink powers on.
        let t = motion::clock("cmd-holo-open", 0, 420, window, cx);
        let a = motion::seg(t, 0.06, 0.26, CubicBezier::STANDARD);
        let p = motion::seg(t, 0.12, 0.42, CubicBezier::STANDARD);
        let theta = (90.0 + (HOLO_YAW - 90.0) * p).to_radians();
        let detail_on = motion::flick(t, 0.30, 2);
        // There is a row to glide to, and a ladder to read, only while something matches.
        let key_y = self
            .entry
            .map(|_| motion::slide("cmd-key-y", self.row_top, dur::SELECT_BAR, window, cx));
        let ladder = (self.wide && self.entry.is_some())
            .then(|| motion::slide("cmd-ladder", self.place as f32, dur::SELECT, window, cx));
        // The stage is the viewport less the bezel and the footer; the leaf's canvas measures the
        // same height from its own bounds at paint.
        let viewport_h = f32::from(window.viewport_size().height);
        let (y0, y1) = leaf_span(viewport_h - SPATIAL_BEZEL_HEIGHT - SHELL_FOOTER_H);
        let (back_x, back_y) = (-par_x * 10.0, -par_y * 6.0);
        let back = div()
            .id("cmd-back")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left(px(back_x))
                    .top(px(back_y))
                    .right(px(-back_x))
                    .bottom(px(-back_y))
                    .when(self.wide, |plane| {
                        plane.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, _| paint_slash(window, bounds, dk),
                            )
                            .absolute()
                            .inset_0(),
                        )
                    })
                    .child(
                        ef_text(EfText::Ghost, "COMMAND", dk.on_dark.opacity(0.039), cx)
                            .absolute()
                            .left(px(-34.0))
                            .bottom(px(-6.0))
                            .whitespace_nowrap(),
                    ),
            );
        // The leaf `cmd-holo`, fading in with its swing; it reads the key's place on screen at
        // paint, when this frame's layout is known.
        let holo = self.wide.then(|| {
            let frame = HoloFrame {
                yaw: (par_x * 3.0).to_radians(),
                pitch: (par_y * 2.0).to_radians(),
                theta,
                key_y: key_y.unwrap_or(0.0),
                a,
                n: self.n,
                ladder: ladder.unwrap_or(0.0),
            };
            let scroll = self.scroll.clone();
            div().absolute().inset_0().opacity(p).child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| paint_holo(window, bounds, frame, &scroll, dk),
                )
                .absolute()
                .inset_0(),
            )
        });
        // The block spans the stage left of its right edge; its content keeps `DETAIL_MAX_W` at
        // most and sits at the right, a definite width for the swap's full-size stage.
        let right = COL_W + HOLO_HINGE + 38.0;
        let detail = self.detail.map(|swap| {
            div()
                .id("cmd-detail")
                .absolute()
                .top(px(y0 + 42.0 - par_y * 3.0))
                .left_0()
                .right(px(right + par_x * 4.0))
                .flex()
                .justify_end()
                .opacity(detail_on)
                .child(div().w_full().max_w(px(DETAIL_MAX_W)).child(swap))
        });
        // The ladder's reading moves with the detail block (C7).
        let reading = ladder.map(|_| {
            h_flex()
                .absolute()
                .top(px(y1 - 60.0 - par_y * 3.0))
                .right(px(right + par_x * 4.0))
                .gap(px(6.0))
                .items_center()
                .opacity(detail_on)
                .child(ef_text(
                    EfText::Counter,
                    format!("{:02}", self.place + 1),
                    dk.plate_ink,
                    cx,
                ))
                .child(ef_text(
                    EfText::Label,
                    format!("/ {:02}", self.n),
                    dk.plate_ink_secondary,
                    cx,
                ))
        });
        let key = self
            .entry
            .zip(key_y)
            .map(|(entry, key_y)| palette_key(entry, self.lang, key_y, a, (par_x, par_y), cx));
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(motion::TRAVEL))
            .right(px(motion::TRAVEL))
            .child(div().id("cmd-dim").absolute().inset_0().bg(dk.shadow))
            .child(back)
            .children(holo)
            .children(detail)
            .children(reading)
            .child(self.column.with_key(key))
            .child(ParallaxTracker::new(PALETTE_PARALLAX_ID))
    }
}

/// Command palette layer (S4 Revisions B and C) rendered by the `cmd-palette` swap: a column
/// docked to the stage's right edge, the selected row lifted out of it as a ceramic key, and the
/// selection set large on a ceramic leaf swung back beside it, over a dimmed, parallaxed back
/// plane. Its handlers act only while the palette is open, so the copy leaving after a close is
/// inert. The open palette's root tracks `view.trap`, the palette's focus trap (R4.1 H4), so
/// `Tab` stays inside it; the leaving copy gets none, so the trap ends with the close.
fn command_palette(view: PaletteView<'_>, window: &mut Window, cx: &mut App) -> AnyElement {
    let dk = Ef::dark();
    let (matches, lang) = (view.matches, view.lang);
    let selected = view.selected.min(matches.len().saturating_sub(1));
    let entry = matches.get(selected).map(|&item| &COMMAND_PALETTE_ITEMS[item]);
    let wide = f32::from(window.viewport_size().width) >= DETAIL_MIN_STAGE_W;

    let detail = wide.then(|| {
        let key = entry.map_or(u64::MAX, |entry| entry.kind as u64);
        motion::swap(
            "cmd-detail-swap",
            key,
            SwapDir::None,
            |k, _, cx| Some(detail_content(k, matches, lang, cx)),
            window,
            cx,
        )
    });

    // Its padding holds the key's overhang inside the list's clip; the first head stays where
    // it was (2 + LIST_PAD below the search).
    let mut list = v_flex()
        .id("cmd-palette-list")
        .mt(px(2.0))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(view.scroll)
        .pt(px(LIST_PAD))
        .pb(px(LIST_PAD));
    for (n, &(section, first, count)) in section_runs(matches).iter().enumerate() {
        list = list.child(section_head(section, count, n == 0, lang, cx));
        list = list.children((first..first + count).map(|place| PaletteRow {
            entry: &COMMAND_PALETTE_ITEMS[matches[place]],
            ix: place,
            selected: place == selected,
            lang,
            shell: view.shell.clone(),
        }));
    }

    let inset = COL_GUTTER + COL_PAD;
    let header = h_flex()
        .flex_none()
        .h(px(20.0))
        .mt(px(14.0))
        .ml(px(inset))
        .mr(px(COL_PAD))
        .items_center()
        .justify_between()
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(ef_text(
                    EfText::Crumb,
                    tf(lang, "// CMD", "// CMD / COMMAND PALETTE"),
                    dk.on_dark_secondary,
                    cx,
                ))
                .when(lang.is_zh(), |crumbs| {
                    crumbs.child(ef_text(
                        EfText::LabelCjk,
                        "快速命令面板",
                        dk.on_dark_secondary,
                        cx,
                    ))
                }),
        )
        .child(EfKeycap::new("ESC"));
    let search = div()
        .flex_none()
        .mt(px(6.0))
        .ml(px(inset))
        .mr(px(COL_PAD))
        .when_some(view.input, |wrap, input| {
            wrap.child(
                EfInput::new("cmd-input", input)
                    .placeholder(tf(
                        lang,
                        "搜索模块、电源计划或快捷优化命令…",
                        "Search chambers, power plans, or quick actions…",
                    ))
                    .leading(EndfieldIcon::Crosshair)
                    .dark(true)
                    .cleanable(true),
            )
        });
    let foot = h_flex()
        .flex_none()
        .h(px(FOOT_H))
        .ml(px(COL_GUTTER + COL_CUT + 8.0))
        .mr(px(62.0))
        .items_center()
        .child(ef_text(
            EfText::Counter,
            format!("{:02}", COMMAND_PALETTE_ITEMS.len()),
            dk.on_dark,
            cx,
        ))
        .child(ef_text(EfText::Label, "COMMANDS", dk.on_dark_secondary, cx).ml(px(8.0)))
        .child(div().flex_1())
        .child(
            ef_text(
                if lang.is_zh() { EfText::LabelCjk } else { EfText::Label },
                tf(
                    lang,
                    "↑↓ 选择 · ENTER 执行 · ESC 关闭",
                    "↑↓ SELECT · ENTER RUN · ESC CLOSE",
                ),
                dk.on_dark_secondary,
                cx,
            )
            .min_w_0()
            .truncate(),
        );
    let back_plate = motion::enter(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint_back_plate(window, bounds, dk),
        )
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w_full(),
        "cmd-backplate-in",
        (20.0, 0.0),
        60,
        cx,
    );
    // The plate occludes: a click on the column never reaches the scrim and closes the palette.
    let plate = div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .left(px(COL_GUTTER))
        .occlude()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| paint_column_plate(window, bounds, dk),
            )
            .absolute()
            .inset_0(),
        );
    let column = PaletteColumn {
        back_plate,
        plate,
        header,
        search,
        list,
        foot,
    };

    let close_shell = view.shell.clone();
    // The swap moves this layer sideways by up to `TRAVEL`: it overscans the stage by as much on
    // both sides, so the dim never uncovers a strip, and its stage box sits back on the stage.
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(-motion::TRAVEL))
        .right(px(-motion::TRAVEL))
        .when_some(view.trap, |layer, trap| layer.track_focus(trap))
        .child(
            EfScrim::new("cmd-scrim")
                .free()
                .on_click(move |_, window, cx| {
                    close_shell
                        .update(cx, |shell, cx| shell.close_command_palette(window, cx))
                        .ok();
                })
                .child(PaletteStage {
                    wide,
                    entry,
                    place: selected,
                    row_top: row_top(matches, selected),
                    n: matches.len(),
                    lang,
                    scroll: view.scroll.clone(),
                    detail,
                    column,
                }),
        )
        .into_any_element()
}

/// Top-level window shell mounting the bezel, the chamber stage, the footer, the command palette,
/// the shell toasts and the update modal.
pub struct RootShell {
    active_chamber: SpatialChamber,
    last_workspace_chamber: SpatialChamber,
    chamber_seq: u64,
    stage_dir: SwapDir,
    // Overdrive registration sweep owed to the latest chamber swap (S3)
    reg_pending: bool,
    // Theme switch target while the stage dips (MASTER 6.2); applied when the dip ends
    theme_dip: Option<EndfieldMode>,
    _theme_task: Option<Task<()>>,
    // Sprite eviction owed to a chamber or polarity change; it runs once the stage's leaving
    // layer is gone, so the chamber still on screen never re-decodes its sprites
    evict_due: bool,
    _evict_task: Option<Task<()>>,
    orbital: Option<Entity<OrbitalHubView>>,
    hardware_bay: Option<Entity<HardwareBayView>>,
    control_nexus: Option<Entity<ControlNexusView>>,
    storage_topo: Option<Entity<StorageTopoView>>,
    protocols_overlay: Option<Entity<ProtocolsOverlayView>>,
    updater_modal: Option<Entity<UpdaterModalView>>,
    focus_handle: FocusHandle,
    should_move: bool,
    // Ctrl+K Command Palette; its input is created on first open and kept for the window's life
    cmd_palette_open: bool,
    cmd_query: String,
    // Indices into `COMMAND_PALETTE_ITEMS` matching `cmd_query`
    cmd_matches: Vec<usize>,
    cmd_selected_ix: usize,
    // The palette list's scroll: a key move or a new query brings the selected row into view
    cmd_scroll: ScrollHandle,
    cmd_input: Option<Entity<InputState>>,
    // Set by an open: the input takes focus at the end of the palette's next draw (after its trap)
    cmd_focus_pending: bool,
    _cmd_input_sub: Option<Subscription>,
    // One continuation per command kind, so a second action never cancels the first one's result
    cmd_action_tasks: HashMap<CommandKind, Task<()>>,
    // Shell toasts, newest first; one timer wakes the shell at the next phase change only
    toasts: Vec<ShellToast>,
    toast_seq: u64,
    _toast_task: Option<Task<()>>,
    // Generation & clock trackers (zero per-frame allocation churn)
    last_metrics_gen: u64,
    last_sensors_gen: u64,
    last_clock_sec: i64,
    last_rec_count: usize,
    cpu_short: SharedString,
    opt_enabled: bool,
    // Footer CPU + optimization line, rebuilt only when the language or the flag changes
    footer_meta: SharedString,
    footer_meta_key: (Lang, bool),
    update_available: bool,
    // View-owned tasks & subscriptions (all cancelled/dropped automatically when window closes!)
    _telemetry_task: Task<()>,
    _nav_task: Task<()>,
    _events_task: Task<()>,
    _events_bridge_abort: AbortOnDrop,
    _subscriptions: Vec<Subscription>,
}

impl RootShell {
    pub fn new(
        initial_target: NavTarget,
        nav_rx: async_channel::Receiver<NavTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let overview = rt.overview();
        let cpu_short = compact_cpu_name(&overview.cpu_name);
        let opt_enabled = rt.optimization_enabled();
        let update_available = rt
            .session_state()
            .latest_update
            .as_ref()
            .is_some_and(|u| u.available);

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        // Observe window activation so `ui_visibility` un-gates immediately on focus gain.
        let rt_act = Arc::clone(&rt);
        let act_sub = cx.observe_window_activation(window, move |_, window, _| {
            rt_act.note_window_focused(window.is_window_active());
        });

        // Restore focus to our tracked root handle whenever a focused child unmounts.
        let focus_lost_sub = cx.on_focus_lost(window, |this, window, cx| {
            let target = window
                .focus_lost_restore_target(cx)
                .unwrap_or_else(|| this.focus_handle.clone());
            target.focus(window, cx);
        });

        // Toasts and theme requests the views queue through `CorePilotGlobal::toast` and
        // `CorePilotGlobal::request_theme` are applied here (R4 §7, R4.1 F).
        let inbox_sub = cx.observe_global_in::<ShellInbox>(window, |shell, window, cx| {
            shell.drain_inbox(window, cx)
        });

        // Single view-owned Orbital telemetry/clock & footer REC tick (auto-cancelled on window close!).
        let _telemetry_task = cx.spawn_in(window, async move |this, cx| loop {
            let period_ms = this
                .read_with(cx, |shell, _| match shell.active_chamber {
                    SpatialChamber::Orbital => 500,
                    _ => 1000,
                })
                .unwrap_or(1000);

            cx.background_executor()
                .timer(Duration::from_millis(period_ms))
                .await;

            // Skip work while minimized or occluded behind a fullscreen game on the same monitor.
            if corepilot_core::ui_visibility::ui_occluded() {
                continue;
            }

            let m_gen = corepilot_core::sampler::metrics_generation();
            let s_gen = corepilot_core::sampler::sensors_generation();
            let rec = corepilot_core::perf_recorder::active_session_count();
            let sec = Local::now().timestamp();

            let alive = this
                .update(cx, |shell, cx| {
                    let is_orbital = shell.active_chamber == SpatialChamber::Orbital;
                    let rec_dirty = rec != shell.last_rec_count;
                    let orbital_dirty = is_orbital
                        && (m_gen != shell.last_metrics_gen
                            || s_gen != shell.last_sensors_gen
                            || sec != shell.last_clock_sec);

                    if !rec_dirty && !orbital_dirty {
                        return;
                    }

                    if orbital_dirty {
                        shell.last_metrics_gen = m_gen;
                        shell.last_sensors_gen = s_gen;
                        shell.last_clock_sec = sec;
                        if let Some(ref orb) = shell.orbital {
                            orb.update(cx, |_, cx| cx.notify());
                        }
                    }

                    if rec_dirty {
                        shell.last_rec_count = rec;
                        cx.notify();
                    }
                })
                .is_ok();

            if !alive {
                break;
            }
        });

        // View-owned navigation listener receiving `CorePilotGlobal::navigate` commands.
        let _nav_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(target) = nav_rx.recv().await {
                let alive = this
                    .update_in(cx, |shell, window, cx| {
                        shell.navigate_to(target, window, cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });

        // Bridge `CoreRuntime` Tokio broadcast events into GPUI; aborted immediately on window drop.
        let (ev_tx, ev_rx) = async_channel::bounded::<CoreEvent>(64);
        let mut bcast = rt.subscribe_events();
        let bridge_handle = rt.tokio_handle().spawn(async move {
            loop {
                match bcast.recv().await {
                    Ok(
                        ev @ (CoreEvent::StoreChanged(
                            StoreSection::Settings | StoreSection::Osd | StoreSection::Ui,
                        )
                        | CoreEvent::PerfSessionSaved(_)
                        | CoreEvent::UpdateState { .. }
                        | CoreEvent::GpuStartupStatusChanged),
                    ) => {
                        if ev_tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(corepilot_core::events::RecvError::Lagged(_)) => {}
                    Err(corepilot_core::events::RecvError::Closed) => break,
                }
            }
        });
        let _events_bridge_abort = AbortOnDrop(Some(Box::new(move || bridge_handle.abort())));

        let _events_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = ev_rx.recv().await {
                let alive = this
                    .update_in(cx, |shell, window, cx| {
                        let rt = CorePilotGlobal::runtime(cx);
                        match ev {
                            CoreEvent::StoreChanged(StoreSection::Settings) => {
                                let bundle = rt.store_snapshot();
                                sync_theme_globals_from_store(&bundle, cx);
                                shell.request_eviction(window, cx);
                                let hwnd = extract_hwnd(window);
                                if hwnd != 0 {
                                    let _ = corepilot_core::win_util::set_window_opacity(
                                        hwnd,
                                        bundle.settings.window_opacity,
                                    );
                                }
                                cx.notify();
                            }
                            CoreEvent::StoreChanged(StoreSection::Osd) => {
                                if let Some(ref orb) = shell.orbital {
                                    orb.update(cx, |v, cx| v.sync_runtime_flags(cx));
                                }
                                cx.notify();
                            }
                            CoreEvent::StoreChanged(StoreSection::Ui) => {
                                shell.opt_enabled = rt.optimization_enabled();
                                cx.notify();
                            }
                            CoreEvent::PerfSessionSaved(meta) => {
                                let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
                                let title = tf(lang, "游戏性能简报已生成", "Perf Report Saved");
                                let msg = if lang.is_en() {
                                    format!("{} ({}s) recorded", meta.name, meta.duration_sec)
                                } else {
                                    format!("{}（{} 秒）已归档", meta.name, meta.duration_sec)
                                };
                                shell.push_toast(toast_line(title, &msg), EfTone::Neutral, cx);
                            }
                            CoreEvent::UpdateState { .. } | CoreEvent::GpuStartupStatusChanged => {
                                shell.update_available = rt
                                    .session_state()
                                    .latest_update
                                    .as_ref()
                                    .is_some_and(|u| u.available);
                                if let Some(ref orb) = shell.orbital {
                                    orb.update(cx, |v, cx| v.sync_runtime_flags(cx));
                                }
                                cx.notify();
                            }
                            _ => {}
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        });

        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let mut shell = Self {
            active_chamber: SpatialChamber::Orbital,
            last_workspace_chamber: SpatialChamber::HardwareBay,
            chamber_seq: 0,
            stage_dir: SwapDir::None,
            reg_pending: false,
            theme_dip: None,
            _theme_task: None,
            evict_due: false,
            _evict_task: None,
            orbital: None,
            hardware_bay: None,
            control_nexus: None,
            storage_topo: None,
            protocols_overlay: None,
            updater_modal: None,
            focus_handle,
            should_move: false,
            cmd_palette_open: false,
            cmd_query: String::new(),
            cmd_matches: filter_command_items(""),
            cmd_selected_ix: 0,
            cmd_scroll: ScrollHandle::new(),
            cmd_input: None,
            cmd_focus_pending: false,
            _cmd_input_sub: None,
            cmd_action_tasks: HashMap::new(),
            toasts: Vec::new(),
            toast_seq: 0,
            _toast_task: None,
            last_metrics_gen: corepilot_core::sampler::metrics_generation(),
            last_sensors_gen: corepilot_core::sampler::sensors_generation(),
            last_clock_sec: Local::now().timestamp(),
            last_rec_count: corepilot_core::perf_recorder::active_session_count(),
            footer_meta: footer_meta(&cpu_short, lang, opt_enabled),
            footer_meta_key: (lang, opt_enabled),
            cpu_short,
            opt_enabled,
            update_available,
            _telemetry_task,
            _nav_task,
            _events_task,
            _events_bridge_abort,
            _subscriptions: vec![act_sub, focus_lost_sub, inbox_sub],
        };

        shell.navigate_to(initial_target, window, cx);
        // The first chamber is mounted at rest (the stage swap's first mount has no entrance):
        // no direction and no Overdrive registration sweep for it.
        shell.stage_dir = SwapDir::None;
        shell.reg_pending = false;
        // What the views queued while no shell existed (R4.1 F); the observer sees only changes.
        shell.drain_inbox(window, cx);
        shell
    }

    fn chamber_rank(c: SpatialChamber) -> u64 {
        match c {
            SpatialChamber::Orbital => 0,
            SpatialChamber::HardwareBay => 1,
            SpatialChamber::ControlNexus => 2,
            SpatialChamber::StorageTopography => 3,
            SpatialChamber::ProtocolsOverlay => 4,
        }
    }

    fn sync_chamber_active(&mut self, cx: &mut Context<Self>) {
        let active = self.active_chamber;
        if let Some(ref view) = self.hardware_bay {
            view.update(cx, |v, cx| {
                v.set_active(active == SpatialChamber::HardwareBay, cx);
            });
        }
        if let Some(ref view) = self.control_nexus {
            view.update(cx, |v, _| {
                v.set_active(active == SpatialChamber::ControlNexus);
            });
        }
        if let Some(ref view) = self.storage_topo {
            view.update(cx, |v, cx| {
                v.set_active(active == SpatialChamber::StorageTopography, cx);
            });
        }
        if let Some(ref view) = self.protocols_overlay {
            view.update(cx, |v, cx| {
                v.set_active(active == SpatialChamber::ProtocolsOverlay, cx);
            });
        }
    }

    fn chamber_model_prefixes(chamber: SpatialChamber) -> &'static [&'static str] {
        match chamber {
            SpatialChamber::Orbital => &["orbital"],
            SpatialChamber::HardwareBay => &["cpu", "gpu", "smu"],
            SpatialChamber::ControlNexus => &["nexus"],
            SpatialChamber::StorageTopography => &["storage"],
            SpatialChamber::ProtocolsOverlay => &[],
        }
    }

    /// Release GPU `SpriteAtlas` & CPU RGBA buffers for inactive chambers / opposite theme polarity.
    fn evict_inactive_models(&self, window: &mut Window, cx: &mut Context<Self>) {
        let is_dark = Ef::of(cx).dark;
        let keep = Self::chamber_model_prefixes(self.active_chamber);
        ModelCacheGlobal::evict_inactive(keep, is_dark, window, cx);
    }

    /// Evicts inactive sprites at once without motion. With motion the eviction is owed to the
    /// next render, which starts the stage swap and schedules it for after the leaving layer.
    fn request_eviction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if motion::motion_on(cx) {
            self.evict_due = true;
        } else {
            self.evict_due = false;
            self._evict_task = None;
            self.evict_inactive_models(window, cx);
        }
    }

    /// Runs the owed eviction `dur::LEAVE` after this render, i.e. after the stage swap started in
    /// this frame has dropped its leaving chamber. A later request replaces (cancels) it.
    fn schedule_eviction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.evict_due = false;
        self._evict_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(dur::LEAVE))
                .await;
            let _ = this.update_in(cx, |shell, window, cx| shell.evict_inactive_models(window, cx));
        }));
    }

    fn note_chamber_transition(
        &mut self,
        prev: SpatialChamber,
        next: SpatialChamber,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_chamber_active(cx);
        if prev == next {
            return;
        }
        self.request_eviction(window, cx);
        self.chamber_seq = self.chamber_seq.wrapping_add(1);
        self.reg_pending = motion::overdrive(cx);
        let launch = CorePilotGlobal::take_launch_vector(cx);
        self.stage_dir = stage_dir(Self::chamber_rank(prev), Self::chamber_rank(next), launch);
        if next == SpatialChamber::Orbital {
            if let Some(ref orb) = self.orbital {
                orb.update(cx, |v, cx| v.trigger_deploy(window, cx));
            }
        }
    }

    /// Lazily mount or switch to the target chamber & sub-section.
    pub fn navigate_to(
        &mut self,
        target: NavTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev = self.active_chamber;
        match target {
            NavTarget::Orbital => {
                if self.orbital.is_none() {
                    self.orbital = Some(cx.new(|cx| OrbitalHubView::new(window, cx)));
                }
                self.active_chamber = SpatialChamber::Orbital;
            }
            NavTarget::Hardware(unit) => {
                if let Some(ref view) = self.hardware_bay {
                    view.update(cx, |v, cx| v.set_unit(unit, window, cx));
                } else {
                    self.hardware_bay = Some(cx.new(|cx| HardwareBayView::new(unit, window, cx)));
                }
                self.active_chamber = SpatialChamber::HardwareBay;
                self.last_workspace_chamber = SpatialChamber::HardwareBay;
            }
            NavTarget::Nexus(section) => {
                if let Some(ref view) = self.control_nexus {
                    view.update(cx, |v, cx| v.set_section(section, window, cx));
                } else {
                    self.control_nexus =
                        Some(cx.new(|cx| ControlNexusView::new(section, window, cx)));
                }
                self.active_chamber = SpatialChamber::ControlNexus;
                self.last_workspace_chamber = SpatialChamber::ControlNexus;
            }
            NavTarget::NexusReport(report_id) => {
                if let Some(ref view) = self.control_nexus {
                    view.update(cx, |v, cx| v.select_report(report_id, window, cx));
                } else {
                    let view = cx.new(|cx| ControlNexusView::new(NexusSection::Reports, window, cx));
                    view.update(cx, |v, cx| v.select_report(report_id, window, cx));
                    self.control_nexus = Some(view);
                }
                self.active_chamber = SpatialChamber::ControlNexus;
                self.last_workspace_chamber = SpatialChamber::ControlNexus;
            }
            NavTarget::Storage { auto_scan_system } => {
                if let Some(ref view) = self.storage_topo {
                    if auto_scan_system {
                        view.update(cx, |v, cx| v.trigger_system_scan(window, cx));
                    }
                } else {
                    self.storage_topo =
                        Some(cx.new(|cx| StorageTopoView::new(auto_scan_system, window, cx)));
                }
                self.active_chamber = SpatialChamber::StorageTopography;
                self.last_workspace_chamber = SpatialChamber::StorageTopography;
            }
            NavTarget::Protocol(section) => {
                if let Some(ref view) = self.protocols_overlay {
                    view.update(cx, |v, cx| v.set_section(section, window, cx));
                } else {
                    self.protocols_overlay =
                        Some(cx.new(|cx| ProtocolsOverlayView::new(section, window, cx)));
                }
                self.active_chamber = SpatialChamber::ProtocolsOverlay;
                self.last_workspace_chamber = SpatialChamber::ProtocolsOverlay;
            }
        }
        let next = self.active_chamber;
        self.note_chamber_transition(prev, next, window, cx);
        cx.notify();
    }

    fn switch_chamber(
        &mut self,
        chamber: SpatialChamber,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_chamber == chamber {
            return;
        }
        let prev = self.active_chamber;
        let target = match chamber {
            SpatialChamber::Orbital => NavTarget::Orbital,
            SpatialChamber::HardwareBay => {
                if self.hardware_bay.is_some() {
                    self.active_chamber = SpatialChamber::HardwareBay;
                    self.last_workspace_chamber = SpatialChamber::HardwareBay;
                    self.note_chamber_transition(prev, SpatialChamber::HardwareBay, window, cx);
                    cx.notify();
                    return;
                }
                NavTarget::Hardware(HardwareUnit::CpuCores)
            }
            SpatialChamber::ControlNexus => {
                if self.control_nexus.is_some() {
                    self.active_chamber = SpatialChamber::ControlNexus;
                    self.last_workspace_chamber = SpatialChamber::ControlNexus;
                    self.note_chamber_transition(prev, SpatialChamber::ControlNexus, window, cx);
                    cx.notify();
                    return;
                }
                NavTarget::Nexus(NexusSection::Overview)
            }
            SpatialChamber::StorageTopography => {
                if self.storage_topo.is_some() {
                    self.active_chamber = SpatialChamber::StorageTopography;
                    self.last_workspace_chamber = SpatialChamber::StorageTopography;
                    self.note_chamber_transition(prev, SpatialChamber::StorageTopography, window, cx);
                    cx.notify();
                    return;
                }
                NavTarget::Storage {
                    auto_scan_system: false,
                }
            }
            SpatialChamber::ProtocolsOverlay => {
                if self.protocols_overlay.is_some() {
                    self.active_chamber = SpatialChamber::ProtocolsOverlay;
                    self.last_workspace_chamber = SpatialChamber::ProtocolsOverlay;
                    self.note_chamber_transition(prev, SpatialChamber::ProtocolsOverlay, window, cx);
                    cx.notify();
                    return;
                }
                NavTarget::Protocol(ProtocolSection::OsdTaskbar)
            }
        };
        self.navigate_to(target, window, cx);
    }

    // =========================================================================
    // Keyboard Action Handlers
    // =========================================================================

    fn on_close_or_back(
        &mut self,
        _: &CloseOrBack,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cmd_palette_open {
            self.close_command_palette(window, cx);
            return;
        }
        if CorePilotGlobal::is_update_modal_open(cx) {
            // A running install keeps its modal: Escape does nothing until it ends (R4 §8).
            // The modal leaves with motion; `render` drops it once its leave has ended (R5 B13).
            if !CorePilotGlobal::update_installing(cx) {
                CorePilotGlobal::close_update_modal(cx);
                cx.notify();
            }
            return;
        }
        if self.active_chamber == SpatialChamber::Orbital {
            if let Some(ref orb) = self.orbital {
                let dismissed = orb.update(cx, |v, cx| v.dismiss_power_confirm(cx));
                if dismissed {
                    return;
                }
            }
            return;
        }
        self.switch_chamber(SpatialChamber::Orbital, window, cx);
    }

    fn on_root_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        let mods = ev.keystroke.modifiers;

        // Global Ctrl+K Command Palette toggle
        if mods.control && !mods.alt && key.eq_ignore_ascii_case("k") {
            self.toggle_command_palette(window, cx);
            cx.stop_propagation();
            return;
        }

        // Command Palette keyboard navigation (Up / Down / Enter / Esc)
        if self.cmd_palette_open {
            if key.eq_ignore_ascii_case("escape") {
                self.close_command_palette(window, cx);
                cx.stop_propagation();
                return;
            }
            let len = self.cmd_matches.len();
            if len > 0 {
                if key.eq_ignore_ascii_case("up") {
                    self.cmd_selected_ix = if self.cmd_selected_ix == 0 {
                        len - 1
                    } else {
                        self.cmd_selected_ix - 1
                    };
                    self.scroll_to_selected_command();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if key.eq_ignore_ascii_case("down") {
                    self.cmd_selected_ix = (self.cmd_selected_ix + 1) % len;
                    self.scroll_to_selected_command();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if key.eq_ignore_ascii_case("enter") {
                    if let Some(kind) = self.selected_command() {
                        self.execute_command(kind, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
            }
            return;
        }

        // Ctrl+1..6 instant chamber jumps
        if mods.control
            && !mods.alt
            && !mods.shift
            && !CorePilotGlobal::is_update_modal_open(cx)
        {
            let target = match key {
                "1" => Some(NavTarget::Orbital),
                "2" => Some(NavTarget::Hardware(HardwareUnit::CpuCores)),
                "3" => Some(NavTarget::Nexus(NexusSection::Overview)),
                "4" => Some(NavTarget::Storage {
                    auto_scan_system: false,
                }),
                "5" => Some(NavTarget::Protocol(ProtocolSection::Optimize)),
                "6" => Some(NavTarget::Protocol(ProtocolSection::Settings)),
                _ => None,
            };
            if let Some(target) = target {
                self.navigate_to(target, window, cx);
                cx.stop_propagation();
            }
        }
    }

    fn on_toggle_orbital(
        &mut self,
        _: &ToggleOrbital,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_focused_input(cx) {
            return;
        }
        let target_chamber = if self.active_chamber == SpatialChamber::Orbital {
            self.last_workspace_chamber
        } else {
            SpatialChamber::Orbital
        };
        self.switch_chamber(target_chamber, window, cx);
    }

    fn on_focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        move_focus(Window::focus_next, window, cx);
    }

    fn on_focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<Self>) {
        move_focus(Window::focus_prev, window, cx);
    }

    fn on_cycle_unit(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_focused_input(cx) || CorePilotGlobal::is_update_modal_open(cx) {
            return;
        }
        match self.active_chamber {
            SpatialChamber::HardwareBay => {
                if let Some(ref view) = self.hardware_bay {
                    view.update(cx, |v, cx| v.cycle_unit(delta, window, cx));
                }
            }
            SpatialChamber::ControlNexus => {
                if let Some(ref view) = self.control_nexus {
                    view.update(cx, |v, cx| v.cycle_section(delta, window, cx));
                }
            }
            SpatialChamber::ProtocolsOverlay => {
                if let Some(ref view) = self.protocols_overlay {
                    view.update(cx, |v, cx| v.cycle_section(delta, window, cx));
                }
            }
            SpatialChamber::Orbital | SpatialChamber::StorageTopography => {}
        }
    }

    fn on_prev_unit(&mut self, _: &PrevUnit, window: &mut Window, cx: &mut Context<Self>) {
        self.on_cycle_unit(-1, window, cx);
    }

    fn on_next_unit(&mut self, _: &NextUnit, window: &mut Window, cx: &mut Context<Self>) {
        self.on_cycle_unit(1, window, cx);
    }

    fn on_open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to(NavTarget::Protocol(ProtocolSection::Settings), window, cx);
    }

    fn on_quit_app(&mut self, _: &QuitApp, _window: &mut Window, cx: &mut Context<Self>) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.shutdown();
        cx.quit();
    }

    // =========================================================================
    // Theme Polarity, Language & Command Palette (`Ctrl+K`)
    // =========================================================================

    /// Theme switch (MASTER 6.2): the stage dips to α 0 over `dur::LEAVE`, then the tokens swap and
    /// the stage returns over `dur::ENTER` in the new polarity; the chamber is neither rebuilt nor
    /// reset (R4 §8). A second toggle during the dip returns to the polarity on screen, so the
    /// stage just comes back.
    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown_dark = Ef::of(cx).dark;
        let target_dark = self
            .theme_dip
            .map_or(shown_dark, |mode| mode == EndfieldMode::Obsidian);
        let next_mode = if target_dark {
            EndfieldMode::Alabaster
        } else {
            EndfieldMode::Obsidian
        };
        if !motion::motion_on(cx) {
            self.theme_dip = None;
            self._theme_task = None;
            self.apply_theme(next_mode, window, cx);
            return;
        }
        if (next_mode == EndfieldMode::Obsidian) == shown_dark {
            self.theme_dip = None;
            self._theme_task = None;
            cx.notify();
            return;
        }
        self.theme_dip = Some(next_mode);
        self._theme_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(dur::LEAVE))
                .await;
            let _ = this.update_in(cx, |shell, window, cx| {
                if let Some(mode) = shell.theme_dip.take() {
                    shell.apply_theme(mode, window, cx);
                }
            });
        }));
        cx.notify();
    }

    /// A view's theme request (R4.1 F), applied through the theme button's own path: the button is
    /// pressed unless `mode` is already the polarity the stage shows or is dipping to, so the stage
    /// ends on `mode` with the button's dip, swap and persist.
    fn request_theme(&mut self, mode: EndfieldMode, window: &mut Window, cx: &mut Context<Self>) {
        let shown = if Ef::of(cx).dark {
            EndfieldMode::Obsidian
        } else {
            EndfieldMode::Alabaster
        };
        if theme_request_presses(shown, self.theme_dip, mode) {
            self.toggle_theme(window, cx);
        }
    }

    fn apply_theme(&mut self, mode: EndfieldMode, window: &mut Window, cx: &mut Context<Self>) {
        apply_mode(mode, cx);
        self.request_eviction(window, cx);
        let rt = CorePilotGlobal::runtime(cx);
        let theme_str = match mode {
            EndfieldMode::Obsidian => "dark",
            EndfieldMode::Alabaster => "light",
        };
        rt.update_settings(|s| {
            s.theme = theme_str.to_string();
        });
        cx.notify();
    }

    fn toggle_language(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let current = cx.try_global::<Lang>().copied().unwrap_or_default();
        let next = match current {
            Lang::Zh => Lang::En,
            Lang::En => Lang::Zh,
        };
        cx.set_global(next);
        let rt = CorePilotGlobal::runtime(cx);
        let lang_str = if next.is_en() { "en" } else { "zh" };
        rt.update_settings(|s| {
            s.language = lang_str.to_string();
        });
        cx.notify();
    }

    fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cmd_palette_open {
            return;
        }
        let input = match self.cmd_input.clone() {
            Some(input) => input,
            None => {
                let input = cx.new(|cx| InputState::new(window, cx));
                self._cmd_input_sub = Some(cx.subscribe_in(&input, window, Self::on_cmd_input));
                self.cmd_input = Some(input.clone());
                input
            }
        };
        input.update(cx, |state, cx| state.set_value("", window, cx));
        self.cmd_query.clear();
        self.cmd_matches = filter_command_items("");
        self.cmd_selected_ix = 0;
        // Each open starts at the list's top, as the palette did before it kept its scroll.
        self.cmd_scroll.set_offset(point(px(0.0), px(0.0)));
        self.cmd_palette_open = true;
        self.cmd_focus_pending = true;
        cx.notify();
    }

    /// Gives the palette's input focus at the end of the draw after an open. Called once the stage
    /// is rendered, so this focus runs after the one the palette's trap takes when that draw makes
    /// it (deferred effects run in order): the input, inside the trap, gets the keyboard.
    fn focus_palette_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.cmd_focus_pending) {
            return;
        }
        if let Some(input) = self.cmd_input.as_ref() {
            let handle = input.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| handle.focus(window, cx));
        }
    }

    /// The highlighted palette command, if the filter matches anything.
    fn selected_command(&self) -> Option<CommandKind> {
        let last = self.cmd_matches.len().checked_sub(1)?;
        let item = self.cmd_matches[self.cmd_selected_ix.min(last)];
        Some(COMMAND_PALETTE_ITEMS[item].kind)
    }

    /// Brings the selected row into the palette list's view (a hover selection does not scroll).
    fn scroll_to_selected_command(&self) {
        self.cmd_scroll
            .scroll_to_item(list_child(&self.cmd_matches, self.cmd_selected_ix));
    }

    /// Acts only while the palette is open: the input of the copy leaving after a close is inert.
    fn on_cmd_input(
        &mut self,
        state: &Entity<InputState>,
        ev: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.cmd_palette_open {
            return;
        }
        match ev {
            InputEvent::Change => {
                let next = state.read(cx).value().to_string();
                if self.cmd_query != next {
                    self.cmd_matches = filter_command_items(&next);
                    self.cmd_query = next;
                    self.cmd_selected_ix = 0;
                    self.scroll_to_selected_command();
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => {
                if let Some(kind) = self.selected_command() {
                    self.execute_command(kind, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Query and selection stay until the next open (which clears them), so the palette copy
    /// leaving through its swap keeps showing the list that was open.
    fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cmd_palette_open {
            return;
        }
        self.cmd_palette_open = false;
        self.cmd_focus_pending = false;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cmd_palette_open {
            self.close_command_palette(window, cx);
        } else {
            self.open_command_palette(window, cx);
        }
    }

    /// Shows `text` as an `EfToast` on top of the stack (S6); the oldest beyond `TOAST_MAX` are
    /// dropped. The single place that mounts a toast, the shell's own and the views' alike.
    fn push_toast(&mut self, text: SharedString, tone: EfTone, cx: &mut Context<Self>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.toasts.insert(
            0,
            ShellToast {
                id: self.toast_seq,
                text,
                tone,
                born: Instant::now(),
            },
        );
        self.toasts.truncate(TOAST_MAX);
        self.pump_toasts(cx);
        cx.notify();
    }

    /// Applies what the views queued in the inbox: the toasts of `CorePilotGlobal::toast`, oldest
    /// first, so the newest ends on top, then the theme request of `CorePilotGlobal::request_theme`.
    fn drain_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (tone, text) in CorePilotGlobal::take_toasts(cx) {
            self.push_toast(text, tone, cx);
        }
        if let Some(mode) = CorePilotGlobal::take_theme_request(cx) {
            self.request_theme(mode, window, cx);
        }
    }

    /// Drops gone toasts and re-arms the single timer for the next phase change (none when empty).
    fn pump_toasts(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.toasts.retain(|toast| {
            toast_phase(now.saturating_duration_since(toast.born)) != ToastPhase::Gone
        });
        let wake = self
            .toasts
            .iter()
            .filter_map(|toast| toast_next_wake(now.saturating_duration_since(toast.born)))
            .min();
        self._toast_task = wake.map(|delay| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |shell, cx| {
                    shell.pump_toasts(cx);
                    cx.notify();
                });
            })
        });
    }

    fn run_bg_power_plan(
        &mut self,
        kind: CommandKind,
        plan: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let rt = CorePilotGlobal::runtime(cx);
        let plan_s = plan.to_string();
        let plan_label = match plan {
            "ultimate" => tf(lang, "卓越性能", "Ultimate Performance"),
            "high" => tf(lang, "高性能", "High Performance"),
            _ => tf(lang, "平衡模式", "Balanced"),
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(win_util::set_power_plan(plan_s)).await;
            let _ = this.update_in(cx, |shell, window, cx| {
                if let Some(ref orb) = shell.orbital {
                    orb.update(cx, |v, cx| v.refresh_power_plan(window, cx));
                }
                let failed = tf(lang, "电源计划切换失败", "Power Plan Switch Failed");
                match res {
                    Ok(Ok(())) => shell.push_toast(
                        toast_line(tf(lang, "电源计划已切换", "Power Plan Switched"), plan_label),
                        EfTone::Ok,
                        cx,
                    ),
                    Ok(Err(err)) => shell.push_toast(toast_line(failed, err), EfTone::Danger, cx),
                    Err(err) => shell.push_toast(toast_line(failed, err), EfTone::Danger, cx),
                }
            });
        });
        self.cmd_action_tasks.insert(kind, task);
    }

    fn execute_command(&mut self, kind: CommandKind, window: &mut Window, cx: &mut Context<Self>) {
        self.close_command_palette(window, cx);
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let rt = CorePilotGlobal::runtime(cx);

        match kind {
            CommandKind::NavOrbital => self.navigate_to(NavTarget::Orbital, window, cx),
            CommandKind::NavCpu => {
                self.navigate_to(NavTarget::Hardware(HardwareUnit::CpuCores), window, cx)
            }
            CommandKind::NavGpu => {
                self.navigate_to(NavTarget::Hardware(HardwareUnit::GpuEngine), window, cx)
            }
            CommandKind::NavFans => {
                self.navigate_to(NavTarget::Hardware(HardwareUnit::ThermalFans), window, cx)
            }
            CommandKind::NavSmu => {
                self.navigate_to(NavTarget::Hardware(HardwareUnit::AmdSmu), window, cx)
            }
            CommandKind::NavNexusPerf => {
                self.navigate_to(NavTarget::Nexus(NexusSection::Overview), window, cx)
            }
            CommandKind::NavNexusProcs => {
                self.navigate_to(NavTarget::Nexus(NexusSection::Processes), window, cx)
            }
            CommandKind::NavNexusReports => {
                self.navigate_to(NavTarget::Nexus(NexusSection::Reports), window, cx)
            }
            CommandKind::NavNexusServices => {
                self.navigate_to(NavTarget::Nexus(NexusSection::StartupSvc), window, cx)
            }
            CommandKind::NavStorage => self.navigate_to(
                NavTarget::Storage {
                    auto_scan_system: false,
                },
                window,
                cx,
            ),
            CommandKind::NavOptimize => {
                self.navigate_to(NavTarget::Protocol(ProtocolSection::Optimize), window, cx)
            }
            CommandKind::NavOsd => {
                self.navigate_to(NavTarget::Protocol(ProtocolSection::OsdTaskbar), window, cx)
            }
            CommandKind::NavSettings => {
                self.navigate_to(NavTarget::Protocol(ProtocolSection::Settings), window, cx)
            }
            CommandKind::ActionPowerUltimate => self.run_bg_power_plan(kind, "ultimate", window, cx),
            CommandKind::ActionPowerHigh => self.run_bg_power_plan(kind, "high", window, cx),
            CommandKind::ActionPowerBalanced => {
                self.run_bg_power_plan(kind, "balanced", window, cx)
            }
            CommandKind::ActionToggleOsd => {
                rt.toggle_osd_enabled();
                let now_on = rt.osd_config().enabled;
                let msg = if now_on {
                    tf(lang, "游戏叠加 OSD 已开启", "OSD Overlay Enabled")
                } else {
                    tf(lang, "游戏叠加 OSD 已关闭", "OSD Overlay Disabled")
                };
                self.push_toast(
                    toast_line(tf(lang, "叠加状态", "OSD Status"), msg),
                    EfTone::Neutral,
                    cx,
                );
            }
            CommandKind::ActionToggleTheme => self.toggle_theme(window, cx),
            CommandKind::ActionToggleLanguage => self.toggle_language(window, cx),
            CommandKind::ActionTrimRam => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    let res = rt
                        .spawn_bg(async {
                            let before = win_util::get_memory_detail().ok();
                            let r = win_util::free_working_sets().await;
                            let after = win_util::get_memory_detail().ok();
                            (r, before, after)
                        })
                        .await;
                    let failed = tf(lang, "释放内存失败", "Trim RAM Failed");
                    let _ = this.update(cx, |shell, cx| match res {
                        Ok((Ok(()), before, after)) => {
                            let freed_mb = match (before, after) {
                                (Some(b), Some(a)) => {
                                    a.avail.saturating_sub(b.avail) as f64 / (1024.0 * 1024.0)
                                }
                                _ => 0.0,
                            };
                            let msg = if lang.is_en() {
                                format!("Freed ~{freed_mb:.0} MB working sets")
                            } else {
                                format!("已释放约 {freed_mb:.0} MB 空闲内存")
                            };
                            shell.push_toast(
                                toast_line(tf(lang, "释放空闲内存", "Trim RAM"), &msg),
                                EfTone::Ok,
                                cx,
                            );
                        }
                        Ok((Err(e), _, _)) => {
                            shell.push_toast(toast_line(failed, e), EfTone::Danger, cx)
                        }
                        Err(e) => shell.push_toast(toast_line(failed, e), EfTone::Danger, cx),
                    });
                });
                self.cmd_action_tasks.insert(kind, task);
            }
            CommandKind::ActionPurgeStandby => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    let res = rt
                        .spawn_bg(async {
                            let before = win_util::get_memory_detail().ok();
                            let r = win_util::purge_standby().await;
                            let after = win_util::get_memory_detail().ok();
                            (r, before, after)
                        })
                        .await;
                    let failed = tf(lang, "清理缓存失败", "Purge Standby Failed");
                    let _ = this.update(cx, |shell, cx| match res {
                        Ok((Ok(()), before, after)) => {
                            let freed_mb = match (before, after) {
                                (Some(b), Some(a)) => {
                                    a.avail.saturating_sub(b.avail) as f64 / (1024.0 * 1024.0)
                                }
                                _ => 0.0,
                            };
                            let msg = if lang.is_en() {
                                format!("Purged ~{freed_mb:.0} MB standby cache")
                            } else {
                                format!("已清理约 {freed_mb:.0} MB 备用缓存")
                            };
                            shell.push_toast(
                                toast_line(tf(lang, "清理备用内存", "Purge Standby"), &msg),
                                EfTone::Ok,
                                cx,
                            );
                        }
                        Ok((Err(e), _, _)) => {
                            shell.push_toast(toast_line(failed, e), EfTone::Danger, cx)
                        }
                        Err(e) => shell.push_toast(toast_line(failed, e), EfTone::Danger, cx),
                    });
                });
                self.cmd_action_tasks.insert(kind, task);
            }
            CommandKind::ActionCleanTemp => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    let res = rt.spawn_bg(win_util::clean_temp()).await;
                    let failed = tf(lang, "清理临时文件失败", "Clean Temp Failed");
                    let _ = this.update(cx, |shell, cx| match res {
                        Ok(Ok(cleaned)) => {
                            let mb = cleaned.bytes as f64 / (1024.0 * 1024.0);
                            let msg = if lang.is_en() {
                                format!("Removed {} files ({mb:.1} MB)", cleaned.files)
                            } else {
                                format!("已清理 {} 个临时文件（{mb:.1} MB）", cleaned.files)
                            };
                            shell.push_toast(
                                toast_line(tf(lang, "临时文件清理完成", "Temp Cleaned"), &msg),
                                EfTone::Ok,
                                cx,
                            );
                        }
                        Ok(Err(e)) => shell.push_toast(toast_line(failed, e), EfTone::Danger, cx),
                        Err(e) => shell.push_toast(toast_line(failed, e), EfTone::Danger, cx),
                    });
                });
                self.cmd_action_tasks.insert(kind, task);
            }
            CommandKind::ActionFlushDns => {
                let task = cx.spawn_in(window, async move |this, cx| {
                    let res = rt.spawn_bg(win_util::flush_dns()).await;
                    let failed = tf(lang, "刷新 DNS 失败", "Flush DNS Failed");
                    let _ = this.update(cx, |shell, cx| match res {
                        Ok(Ok(())) => shell.push_toast(
                            toast_line(
                                tf(lang, "DNS 刷新完成", "DNS Flushed"),
                                tf(
                                    lang,
                                    "Windows DNS 解析缓存已刷新",
                                    "Windows DNS resolver cache flushed",
                                ),
                            ),
                            EfTone::Ok,
                            cx,
                        ),
                        Ok(Err(e)) => shell.push_toast(toast_line(failed, e), EfTone::Danger, cx),
                        Err(e) => shell.push_toast(toast_line(failed, e), EfTone::Danger, cx),
                    });
                });
                self.cmd_action_tasks.insert(kind, task);
            }
            CommandKind::ActionOneClickOptimize => {
                self.push_toast(
                    toast_line(
                        tf(lang, "一键优化启动", "One-Click Optimize"),
                        tf(
                            lang,
                            "正在后台执行内存释放、缓存清理、临时文件清理、DNS 刷新与高性能电源切换…",
                            "Running Trim RAM, Standby Purge, Clean Temp, Flush DNS, and High/Ultimate Power…",
                        ),
                    ),
                    EfTone::Neutral,
                    cx,
                );
                let task = cx.spawn_in(window, async move |this, cx| {
                    let res = rt
                        .spawn_bg(async {
                            let before = win_util::get_memory_detail().ok();
                            let _ = win_util::free_working_sets().await;
                            let _ = win_util::purge_standby().await;
                            let temp = win_util::clean_temp().await.ok();
                            let _ = win_util::flush_dns().await;
                            if win_util::set_power_plan("ultimate".to_string()).await.is_err() {
                                let _ = win_util::set_power_plan("high".to_string()).await;
                            }
                            let after = win_util::get_memory_detail().ok();
                            (before, after, temp)
                        })
                        .await;
                    let _ = this.update_in(cx, |shell, window, cx| {
                        if let Some(ref orb) = shell.orbital {
                            orb.update(cx, |v, cx| v.refresh_power_plan(window, cx));
                        }
                        if let Ok((before, after, temp)) = res {
                            let freed_mb = match (before, after) {
                                (Some(b), Some(a)) => {
                                    a.avail.saturating_sub(b.avail) as f64 / (1024.0 * 1024.0)
                                }
                                _ => 0.0,
                            };
                            let temp_mb = temp
                                .map(|c| c.bytes as f64 / (1024.0 * 1024.0))
                                .unwrap_or(0.0);
                            let msg = if lang.is_en() {
                                format!(
                                    "Reclaimed ~{freed_mb:.0} MB RAM · {temp_mb:.1} MB temp · DNS flushed"
                                )
                            } else {
                                format!(
                                    "释放内存 ~{freed_mb:.0} MB · 清理临时 {temp_mb:.1} MB · DNS 与电源已优化"
                                )
                            };
                            shell.push_toast(
                                toast_line(
                                    tf(lang, "一键优化完成", "One-Click Optimize Done"),
                                    &msg,
                                ),
                                EfTone::Ok,
                                cx,
                            );
                        }
                        cx.notify();
                    });
                });
                self.cmd_action_tasks.insert(kind, task);
            }
        }
    }

    fn render_spatial_bezel(
        &self,
        ef: &'static Ef,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let left = if self.active_chamber == SpatialChamber::Orbital {
            h_flex()
                .h_full()
                .gap(px(8.0))
                .items_center()
                .window_control_area(WindowControlArea::Drag)
                .child(div().size(px(6.0)).bg(ef.yellow))
                .child(ef_text(EfText::Counter, "COREPILOT", ef.ink, cx))
                .into_any_element()
        } else {
            BackCluster {
                label: tf(lang, "返回中枢", "HUB"),
                shell: cx.weak_entity(),
            }
            .into_any_element()
        };

        let min_control = win_control(
            "win-ctl-min",
            WindowControlArea::Min,
            EndfieldIcon::Minus,
            ef,
            window,
            cx,
        );
        let max_control = win_control(
            "win-ctl-max",
            WindowControlArea::Max,
            EndfieldIcon::Layers,
            ef,
            window,
            cx,
        );
        let (close_hover, close_hovered) = motion::hover_state("win-ctl-close", window, cx);
        let close_t = motion::toward("win-ctl-close", close_hovered, dur::HOVER_COLOR, window, cx);
        let theme_icon = if ef.dark {
            EndfieldIcon::Sun
        } else {
            EndfieldIcon::Moon
        };

        h_flex()
            .id("spatial-bezel")
            .relative()
            .flex_none()
            .w_full()
            .h(px(SPATIAL_BEZEL_HEIGHT))
            .items_center()
            .justify_between()
            .on_mouse_down_out(cx.listener(|this, _, _, _| {
                this.should_move = false;
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.should_move = !window.default_prevented();
                    GlobalState::suppress_text_selection(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.should_move = false;
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.should_move = false;
                    return;
                }
                if this.should_move {
                    this.should_move = false;
                    TextSelection::end(window, cx);
                    cx.stop_active_drag(window);
                    window.start_window_move();
                }
            }))
            // Left cluster: brand mark on the hub, back cluster in every other chamber
            .child(
                h_flex()
                    .flex_none()
                    .h_full()
                    .pl(px(14.0))
                    .gap(px(10.0))
                    .items_center()
                    .child(left),
            )
            // Center flexible drag surface (`WindowControlArea::Drag`)
            .child(
                div()
                    .id("bezel-drag-spacer")
                    .relative()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .on_double_click(|_, window, _| {
                        window.zoom_window();
                    }),
            )
            // Right cluster: palette trigger, theme toggle, native Min / Max / Close areas
            .child(
                h_flex()
                    .flex_none()
                    .h_full()
                    .items_center()
                    .gap(px(6.0))
                    .pr(px(6.0))
                    .child(CmdButton {
                        open: self.cmd_palette_open,
                        label: tf(lang, "命令", "CMD"),
                        shell: cx.weak_entity(),
                    })
                    .child(no_drag(
                        EfIconButton::new("bezel-theme", theme_icon, IconButtonKind::Dark)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            })),
                    ))
                    .child(min_control)
                    .child(max_control)
                    .child(
                        div()
                            .id("win-ctl-close")
                            .w(px(34.0))
                            .h(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .window_control_area(WindowControlArea::Close)
                            .on_hover(move |hovered, _, cx| set_flag(&close_hover, *hovered, cx))
                            .child(
                                div()
                                    .size(px(20.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(motion::mix(ef.ink, ef.danger, close_t))
                                    .child(endfield_icon(
                                        EndfieldIcon::Close,
                                        10.0,
                                        motion::mix(ef.canvas, Ef::dark().ink, close_t),
                                    )),
                            ),
                    ),
            )
    }

    /// Opacity of the Overdrive registration lines (S3). The sweep plays once, for `dur::PAGE`,
    /// after a chamber swap made in Overdrive; switching Overdrive on later never replays it.
    fn registration_alpha(&mut self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        if !self.reg_pending {
            return 0.0;
        }
        if !motion::overdrive(cx) {
            self.reg_pending = false;
            return 0.0;
        }
        let seconds = motion::clock("stage-reg", self.chamber_seq, dur::PAGE, window, cx);
        let frac = seconds * 1000.0 / dur::PAGE as f32;
        if frac >= 1.0 {
            self.reg_pending = false;
        }
        reg_opacity(frac)
    }

    fn render_stage(
        &self,
        ef: &'static Ef,
        lang: Lang,
        reg_alpha: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // The theme mode is not part of the key: a theme flip never rebuilds or resets the chamber
        // (R4 §8); its motion is the dip below.
        let key = Self::chamber_rank(self.active_chamber);
        // Rank 0 is the hub, drawn with its lens and power views (52-hub-line.md LC1).
        let orbital = self.orbital.clone();
        let views: [Option<AnyView>; 4] = [
            self.hardware_bay.clone().map(AnyView::from),
            self.control_nexus.clone().map(AnyView::from),
            self.storage_topo.clone().map(AnyView::from),
            self.protocols_overlay.clone().map(AnyView::from),
        ];
        let chamber = motion::swap(
            "stage",
            key,
            self.stage_dir,
            move |k, _, cx| match k.checked_sub(1) {
                None => orbital.as_ref().map(|hub| orbital_hub::stage(hub, cx)),
                Some(k) => {
                    let view = views.get(k as usize)?.clone()?;
                    Some(view.into_any_element())
                }
            },
            window,
            cx,
        );
        // Theme switch (MASTER 6.2): the chamber dips to α 0 over `LEAVE`, the tokens swap at the
        // bottom of the dip, and it returns over `ENTER`.
        let shown = motion::presence(
            "stage-theme-dip",
            self.theme_dip.is_none(),
            dur::LEAVE,
            window,
            cx,
        )
        .unwrap_or(0.0);
        let chamber = if shown < 1.0 {
            div()
                .size_full()
                .opacity(shown)
                .child(chamber)
                .into_any_element()
        } else {
            chamber
        };

        let mut stage = div()
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_hidden()
            .child(chamber);

        if reg_alpha > 0.0 {
            let line = ef.ring_line;
            stage = stage.child(
                div().absolute().inset_0().opacity(reg_alpha).child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| paint_registration(window, bounds, line),
                    )
                    .size_full(),
                ),
            );
        }

        let palette = {
            let shell = cx.weak_entity();
            let input = self.cmd_input.as_ref();
            let matches = self.cmd_matches.as_slice();
            let selected = self.cmd_selected_ix;
            let open = self.cmd_palette_open;
            let scroll = &self.cmd_scroll;
            motion::swap(
                "cmd-palette",
                u64::from(open),
                SwapDir::Forward,
                |key, window, cx| {
                    (key == 1).then(|| {
                        // Made on the first open frame, the trap takes focus (R4.1 H4).
                        let trap = open.then(|| focus::trap(PALETTE_TRAP_ID, window, cx));
                        let view = PaletteView {
                            shell: &shell,
                            input,
                            matches,
                            selected,
                            lang,
                            scroll,
                            trap: trap.as_ref(),
                        };
                        command_palette(view, window, cx)
                    })
                },
                window,
                cx,
            )
        };

        // Toast slots slide to their new place when a newer toast pushes them down
        // (MASTER 6.2 reflow: `LIST_SLIDE` with `LIST`); a new toast starts at its slot.
        let now = Instant::now();
        let tier = FxTier::current(cx);
        let mut toasts = Vec::with_capacity(self.toasts.len());
        for (slot, toast) in self.toasts.iter().enumerate() {
            let shown = toast_phase(now.saturating_duration_since(toast.born)) == ToastPhase::Shown;
            let (id, text, tone) = (toast.id as usize, toast.text.clone(), toast.tone);
            let top = ef_transition(
                ElementId::from(("shell-toast-y", id)),
                slot as f32 * TOAST_PITCH,
                Duration::from_millis(dur::LIST_SLIDE),
                CubicBezier::LIST_SLIDE,
                tier,
                window,
                cx,
            );
            toasts.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(top))
                    .h(px(TOAST_H))
                    .child(motion::swap(
                        ("shell-toast", id),
                        u64::from(shown),
                        // Leaves along its entrance axis (EfToast slides in from +x).
                        SwapDir::Forward,
                        move |key, _, _| {
                            (key == 1).then(|| {
                                EfToast::new(("shell-toast-body", id), text.clone())
                                    .tone(tone)
                                    .into_any_element()
                            })
                        },
                        window,
                        cx,
                    )),
            );
        }

        stage
            .when_some(self.updater_modal.clone(), |stage, modal| stage.child(modal))
            .child(div().absolute().inset_0().child(palette))
            .when(!toasts.is_empty(), |stage| {
                stage.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .children(toasts),
                )
            })
    }

    fn render_footer(
        &self,
        ef: &'static Ef,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hint = if self.active_chamber == SpatialChamber::Orbital {
            tf(lang, "CTRL+K 命令面板 · CTRL+1-6 跳转", "CTRL+K COMMANDS · CTRL+1-6 JUMP")
        } else {
            tf(
                lang,
                "ESC 返回中枢 · CTRL+K 命令面板 · Q/E 切换子页",
                "ESC HUB · CTRL+K COMMANDS · Q/E SWITCH",
            )
        };
        let rec_count = self.last_rec_count;
        let (hint_hover, hint_hovered) = motion::hover_state("footer-cmd-hint", window, cx);
        let hint_t = motion::toward("footer-cmd-hint", hint_hovered, dur::HOVER_COLOR, window, cx);

        h_flex()
            .id("corepilot-footer-strip")
            .flex_none()
            .w_full()
            .h(px(SHELL_FOOTER_H))
            .px(px(14.0))
            .items_center()
            .justify_between()
            .bg(ef.canvas)
            .border_t_1()
            .border_color(ef.line_soft)
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(div().size(px(6.0)).bg(ef.yellow))
                    .child(ef_text(EfText::Counter, VERSION_LABEL, ef.ink, cx))
                    .child(ef_text(
                        EfText::Label,
                        self.footer_meta.clone(),
                        ef.ink_secondary,
                        cx,
                    ))
                    .when(rec_count > 0, |row| {
                        row.child(
                            EfChip::new("footer-rec", format!("REC {rec_count}"), ChipKind::Status)
                                .tone(EfTone::Danger)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.navigate_to(
                                        NavTarget::Nexus(NexusSection::Reports),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .when(self.update_available, |row| {
                        row.child(
                            EfBadge::new(BadgeKind::New)
                                .label(tf(lang, "新版本可用", "UPDATE"))
                                .on_click(|_, window, cx| {
                                    CorePilotGlobal::open_update_modal(cx);
                                    window.refresh();
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .id("footer-cmd-hint")
                    .px(px(4.0))
                    .cursor_pointer()
                    .ef_text(EfText::Label, cx)
                    .text_color(motion::mix(ef.ink_muted, ef.ink, hint_t))
                    .on_hover(move |hovered, _, cx| set_flag(&hint_hover, *hovered, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_command_palette(window, cx);
                    }))
                    .child(spaced(hint)),
            )
    }
}

impl Render for RootShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ef = Ef::of(cx);
        let fonts = EndfieldFonts::try_global(cx).cloned().unwrap_or_default();
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();

        // Lazily mount the global update modal; it stays mounted while it leaves and is dropped
        // once its leave has ended (R5 B13), so closed cost = 0.
        let update_modal_open = CorePilotGlobal::is_update_modal_open(cx);
        let update_modal_presence = motion::leaving(
            "updater-modal-presence",
            update_modal_open,
            dur::LEAVE,
            window,
            cx,
        );
        if update_modal_open && self.updater_modal.is_none() {
            self.updater_modal = Some(cx.new(|cx| UpdaterModalView::new(window, cx)));
        } else if update_modal_presence.is_none() && self.updater_modal.is_some() {
            self.updater_modal = None;
        }

        // This frame starts the stage swap of an owed eviction; the timer starts after it.
        if self.evict_due {
            self.schedule_eviction(window, cx);
        }
        let meta_key = (lang, self.opt_enabled);
        if self.footer_meta_key != meta_key {
            self.footer_meta_key = meta_key;
            self.footer_meta = footer_meta(&self.cpu_short, lang, self.opt_enabled);
        }
        let reg_alpha = self.registration_alpha(window, cx);

        let shell = v_flex()
            .id("corepilot-root-shell")
            .key_context(ROOT_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::on_root_key_down))
            .on_action(cx.listener(Self::on_close_or_back))
            .on_action(cx.listener(Self::on_toggle_orbital))
            .on_action(cx.listener(Self::on_focus_next))
            .on_action(cx.listener(Self::on_focus_prev))
            .on_action(cx.listener(Self::on_prev_unit))
            .on_action(cx.listener(Self::on_next_unit))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_quit_app))
            .size_full()
            .font(fonts.sans_font(FontWeight::NORMAL))
            .bg(ef.canvas)
            .text_color(ef.ink_body)
            .child(self.render_spatial_bezel(ef, lang, window, cx))
            .child(self.render_stage(ef, lang, reg_alpha, window, cx))
            .child(self.render_footer(ef, lang, window, cx));
        // After the stage, so an opening palette's trap has taken its focus first.
        self.focus_palette_input(window, cx);
        shell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_phases_follow_hold_then_leave() {
        let ms = Duration::from_millis;
        assert_eq!(toast_phase(ms(0)), ToastPhase::Shown);
        assert_eq!(toast_phase(ms(dur::TOAST_HOLD - 1)), ToastPhase::Shown);
        assert_eq!(toast_phase(ms(dur::TOAST_HOLD)), ToastPhase::Leaving);
        assert_eq!(
            toast_phase(ms(dur::TOAST_HOLD + dur::LEAVE - 1)),
            ToastPhase::Leaving
        );
        assert_eq!(toast_phase(ms(dur::TOAST_HOLD + dur::LEAVE)), ToastPhase::Gone);
    }

    #[test]
    fn toast_wakes_at_each_phase_edge_then_stops() {
        let ms = Duration::from_millis;
        assert_eq!(toast_next_wake(ms(0)), Some(ms(dur::TOAST_HOLD)));
        assert_eq!(toast_next_wake(ms(1000)), Some(ms(dur::TOAST_HOLD - 1000)));
        assert_eq!(toast_next_wake(ms(dur::TOAST_HOLD)), Some(ms(dur::LEAVE)));
        assert_eq!(toast_next_wake(ms(dur::TOAST_HOLD + dur::LEAVE)), None);
    }

    #[test]
    fn toast_line_joins_title_and_message() {
        assert_eq!(toast_line("DNS Flushed", "done").as_ref(), "DNS Flushed · done");
        assert_eq!(toast_line("叠加状态", "已开启").as_ref(), "叠加状态 · 已开启");
        assert_eq!(toast_line("Trim RAM", "").as_ref(), "Trim RAM · ");
    }

    #[test]
    fn palette_filter_matches_every_token() {
        let kinds = |query: &str| -> Vec<CommandKind> {
            filter_command_items(query)
                .into_iter()
                .map(|ix| COMMAND_PALETTE_ITEMS[ix].kind)
                .collect()
        };
        assert_eq!(filter_command_items("   ").len(), COMMAND_PALETTE_ITEMS.len());
        assert_eq!(kinds("DNS flush"), vec![CommandKind::ActionFlushDns]);
        assert!(kinds("ctrl+4").contains(&CommandKind::NavStorage));
        assert!(kinds("风扇").contains(&CommandKind::NavFans));
        assert!(kinds("no-such-command").is_empty());
    }

    #[test]
    fn palette_sections_group_the_commands() {
        use PaletteSection::{Actions, Navigate, Toggles};
        let count = |section: PaletteSection| {
            COMMAND_PALETTE_ITEMS
                .iter()
                .filter(|entry| section_of(entry.kind) == section)
                .count()
        };
        assert_eq!((count(Navigate), count(Actions), count(Toggles)), (13, 8, 3));
        assert_eq!(Navigate.title(), ("导航", "NAVIGATE"));
        assert_eq!(Actions.title(), ("动作", "ACTIONS"));
        assert_eq!(Toggles.title(), ("开关", "TOGGLES"));

        let all: Vec<usize> = (0..COMMAND_PALETTE_ITEMS.len()).collect();
        assert_eq!(
            section_runs(&all),
            vec![(Navigate, 0, 13), (Actions, 13, 8), (Toggles, 21, 3)]
        );
        assert_eq!(
            section_runs(&[1, 14, 22]),
            vec![(Navigate, 0, 1), (Actions, 1, 1), (Toggles, 2, 1)]
        );
        assert!(section_runs(&[]).is_empty());
    }

    #[test]
    fn palette_list_child_counts_the_heads_above() {
        let all: Vec<usize> = (0..COMMAND_PALETTE_ITEMS.len()).collect();
        assert_eq!(list_child(&all, 0), 1);
        assert_eq!(list_child(&all, 13), 15);
        assert_eq!(list_child(&all, 21), 24);
        let few = [1, 14, 22];
        assert_eq!(list_child(&few, 0), 1);
        assert_eq!(list_child(&few, 1), 3);
        assert_eq!(list_child(&few, 2), 5);
    }

    #[test]
    fn palette_band_slant_is_the_wedge() {
        assert!((band_slant(30.0) - 8.571).abs() <= 0.001);
        // 42 × (12 / 42) is 12.000001 in f32.
        assert!((band_slant(42.0) - shape::WEDGE).abs() < 1e-4);
    }

    #[test]
    fn palette_hero_numeral_reads_the_shortcut_or_the_place() {
        let pair = |label: &str, numeral: &str| (label.to_string(), numeral.to_string());
        assert_eq!(hero_numeral(Some("Ctrl+2"), 2), pair("CTRL +", "2"));
        assert_eq!(hero_numeral(None, 8), pair("INDEX", "08"));
        assert_eq!(hero_numeral(None, 0), pair("INDEX", "00"));
    }

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() <= 1e-3 && (a.1 - b.1).abs() <= 1e-3
    }

    #[test]
    fn palette_holo_cam_keeps_the_screen_plane_and_halves_at_its_distance() {
        let cam = HoloCam {
            w: 1000.0,
            h: 800.0,
            yaw: 0.0,
            pitch: 0.0,
        };
        assert!(near(cam.project([700.0, 500.0, 0.0]), (700.0, 500.0)));
        assert!(near(cam.project([123.0, 45.0, 0.0]), (123.0, 45.0)));
        let d = 400.0 / 20.0_f32.to_radians().tan();
        // (200, 100) from the centre at z = d lands half as far.
        let (x, y) = cam.project([700.0, 500.0, d]);
        assert!((x - 600.0).abs() < 0.01 && (y - 450.0).abs() < 0.01);
    }

    #[test]
    fn palette_leaf_point_swings_about_its_hinge() {
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(p, q)| (p - q).abs() <= 1e-3);
        let edge_on = std::f32::consts::FRAC_PI_2;
        assert!(close(leaf_point(500.0, edge_on, 120.0, 300.0, 7.0), [507.0, 300.0, 120.0]));
        assert!(close(leaf_point(500.0, 0.0, 120.0, 300.0, 7.0), [380.0, 300.0, 7.0]));
    }

    #[test]
    fn palette_leaf_far_edge_is_shorter_and_left_of_the_hinge() {
        let (w, h) = (1346.0, 789.0);
        let cam = HoloCam {
            w,
            h,
            yaw: 0.0,
            pitch: 0.0,
        };
        let x_h = w - COL_W - HOLO_HINGE;
        let theta = HOLO_YAW.to_radians();
        let (y0, y1) = leaf_span(h);
        let at = |u: f32, y: f32| cam.project(leaf_point(x_h, theta, u, y, 0.0));
        let (far_top, far_bottom) = (at(HOLO_W, y0), at(HOLO_W, y1));
        let (hinge_top, hinge_bottom) = (at(0.0, y0), at(0.0, y1));
        assert!(far_bottom.1 - far_top.1 < hinge_bottom.1 - hinge_top.1);
        assert!(far_top.0 < x_h && far_bottom.0 < x_h);
        // The hinge itself lies in the screen plane.
        assert!(near(hinge_top, (x_h, y0)));
    }

    #[test]
    fn palette_leaf_span_sits_above_eye_level() {
        assert!(near(leaf_span(789.0), (109.5, 519.5)));
        assert!(near(leaf_span(400.0), (24.0, 434.0)));
    }

    #[test]
    fn palette_row_top_walks_heads_and_rows() {
        let all: Vec<usize> = (0..COMMAND_PALETTE_ITEMS.len()).collect();
        assert_eq!(row_top(&all, 0), 32.0);
        assert_eq!(row_top(&all, 12), 416.0);
        assert_eq!(row_top(&all, 13), 492.0);
        assert_eq!(row_top(&all, 21), 792.0);
        let few = [1, 14, 22];
        assert_eq!(row_top(&few, 0), 32.0);
        assert_eq!(row_top(&few, 1), 108.0);
        assert_eq!(row_top(&few, 2), 184.0);
    }

    #[test]
    fn palette_key_quad_pops_out_of_the_plate() {
        let up = key_quad(100.0, 468.0, 50.0, 1.0);
        assert!(quads_match(up, [(118.571, 28.0), (580.0, 33.0), (580.0, 67.0), (106.0, 72.0)]));
        let rest = key_quad(100.0, 468.0, 50.0, 0.0);
        assert!(quads_match(rest, [(144.571, 35.0), (580.0, 35.0), (580.0, 65.0), (136.0, 65.0)]));
    }

    #[test]
    fn palette_key_in_view_follows_the_scroll() {
        let list = Bounds::new(point(px(100.0), px(50.0)), size(px(468.0), px(300.0)));
        // 50 + 12 + 24 − 4 + 15 = 97.
        let key = key_in_view(list, 0.0, 24.0, 1.0).expect("the first row is in view");
        assert!(quads_match(key, key_quad(100.0, 468.0, 97.0, 1.0)));
        let scrolled = key_in_view(list, -40.0, 24.0, 1.0).expect("still in view");
        assert!(quads_match(scrolled, key_quad(100.0, 468.0, 57.0, 1.0)));
        assert!(key_in_view(list, -100.0, 24.0, 1.0).is_none());
        assert!(key_in_view(list, 0.0, 768.0, 1.0).is_none());
    }

    #[test]
    fn palette_ladder_spreads_the_matches() {
        assert!((ladder_u(0.0, 24) - 56.25).abs() < 1e-3);
        assert!((ladder_u(23.0, 24) - 803.75).abs() < 1e-3);
        assert!((ladder_u(0.0, 0) - 430.0).abs() < 1e-3);
    }

    fn quads_match(a: [(f32, f32); 4], b: [(f32, f32); 4]) -> bool {
        a.iter()
            .zip(b.iter())
            .all(|(p, q)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3)
    }

    #[test]
    fn palette_slash_leans_left_by_the_slope() {
        // 420 × SLOPE = 120; s0 = 1200 − 432 − 250 = 518.
        let [wide, thin] = slash_quads(1200.0, 420.0);
        assert!(quads_match(wide, [(518.0, 0.0), (614.0, 0.0), (494.0, 420.0), (398.0, 420.0)]));
        assert!(quads_match(thin, [(628.0, 0.0), (634.0, 0.0), (514.0, 420.0), (508.0, 420.0)]));
    }

    #[test]
    fn palette_foot_follows_the_plate_cut() {
        let foot = foot_quad(COL_W, 600.0);
        assert!(quads_match(foot, [(14.0, 570.0), (432.0, 570.0), (432.0, 600.0), (44.0, 600.0)]));
        // Its left side runs at 45°, along the cut.
        assert!(((foot[3].0 - foot[0].0) - (foot[3].1 - foot[0].1)).abs() < 1e-3);
    }

    #[test]
    fn palette_paint_area_needs_a_finite_pixel() {
        let area = |x: f32, w: f32| {
            paint_area(Bounds::new(point(px(x), px(3.0)), size(px(w), px(20.0))))
        };
        assert_eq!(area(2.0, 10.0), Some((2.0, 3.0, 10.0, 20.0)));
        assert_eq!(area(2.0, 0.5), None);
        assert_eq!(area(f32::NAN, 10.0), None);
    }

    #[test]
    fn stage_direction_per_transition() {
        assert_eq!(stage_dir(2, 0, Some((1.0, 0.0))), SwapDir::None);
        assert_eq!(stage_dir(0, 3, Some((0.5, -0.5))), SwapDir::Vector(0.5, -0.5));
        assert_eq!(stage_dir(0, 3, None), SwapDir::None);
        assert_eq!(stage_dir(1, 3, None), SwapDir::Forward);
        assert_eq!(stage_dir(4, 2, Some((1.0, 1.0))), SwapDir::Back);
    }

    #[test]
    fn theme_request_presses_the_button_only_off_its_target() {
        use EndfieldMode::{Alabaster, Obsidian};
        // At rest: a request for the mode shown does nothing, the other one presses.
        assert!(!theme_request_presses(Obsidian, None, Obsidian));
        assert!(theme_request_presses(Obsidian, None, Alabaster));
        assert!(!theme_request_presses(Alabaster, None, Alabaster));
        assert!(theme_request_presses(Alabaster, None, Obsidian));
        // During a dip toward Alabaster: asking for it again does nothing; asking for the mode
        // still on screen presses, which brings the stage back.
        assert!(!theme_request_presses(Obsidian, Some(Alabaster), Alabaster));
        assert!(theme_request_presses(Obsidian, Some(Alabaster), Obsidian));
    }

    #[test]
    fn trap_moves_repeat_until_inside_at_most_64_times() {
        // Ten tab stops in a ring; the trap holds stops 6 and 7.
        let in_trap = |at: &mut usize| (6..=7).contains(&*at);
        let next = |at: &mut usize| *at = (*at + 1) % 10;
        let prev = |at: &mut usize| *at = (*at + 9) % 10;
        let mut at = 2;
        assert!(repeat_until(&mut at, TRAP_MAX_REPEATS, next, in_trap));
        assert_eq!(at, 6);
        // Backwards the ring wraps: 1, 0, 9, 8, 7.
        let mut at = 2;
        assert!(repeat_until(&mut at, TRAP_MAX_REPEATS, prev, in_trap));
        assert_eq!(at, 7);
        // Already inside: no move.
        let mut at = 7;
        assert!(repeat_until(&mut at, TRAP_MAX_REPEATS, next, in_trap));
        assert_eq!(at, 7);
        // Reached on the last allowed move.
        let mut moves = 0_usize;
        assert!(repeat_until(&mut moves, TRAP_MAX_REPEATS, |m| *m += 1, |m| *m == 64));
        assert_eq!(moves, 64);
        // An overlay without a tab stop: 64 moves, then the caller focuses the trap itself.
        let mut moves = 0_usize;
        assert!(!repeat_until(&mut moves, TRAP_MAX_REPEATS, |m| *m += 1, |_| false));
        assert_eq!(moves, 64);
    }

    #[test]
    fn registration_opacity_keys() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        assert_eq!(reg_opacity(0.0), 0.0);
        assert!(close(reg_opacity(0.09), 0.196));
        assert!(close(reg_opacity(0.18), 0.392));
        assert!(close(reg_opacity(0.70), 0.196));
        assert!(close(reg_opacity(0.85), 0.098));
        assert_eq!(reg_opacity(1.0), 0.0);
        assert_eq!(reg_opacity(-0.5), 0.0);
        assert_eq!(reg_opacity(f32::NAN), 0.0);
    }
}
