//! Optimize protocol (`PROTOCOLS // 02`): one-click optimize, background cron scheduler,
//! memory-leak watcher and the 25 reversible deep tweaks.
//!
//! Built on the `ef` design system:
//! - `EfTabs` (Block) switches the four sub-tabs; the body swaps with `motion::swap`.
//! - Quick: the seven-step pipeline is an `EfFlowLane` of `EfFlowNode` stations joined by
//!   connectors that fill only when a step changes state; memory and power `EfPanel`s; the five
//!   action cards are `EfPlate`s in a two-column grid.
//! - Cron: one `EfPlate` per job with an expanding drawer for its settings; memory lists and the
//!   run history sit in the right column.
//! - Leaks: suspects and growers as `EfDataBand` rows with sparklines; kernel pools as `EfStat`s.
//! - Deep: zones of `EfPlate` rows with `EfToggle`s; destructive steps go through `EfConfirmBar`
//!   over an `EfScrim` (a click outside the bar cancels).
//!
//! Idle cost is zero: every animation is finite and only runs when its input changes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use corepilot_core::automation::{
    AutoStatus, LeakReport, LeakSuspect, MemLists, MemoryBreakdown,
};
use corepilot_core::store::{AutomationJobCfg, TweaksState};
use corepilot_core::{tweaks, win_util};
use corepilot_theme::ef::motion::{self, SwapDir};
use corepilot_theme::ef::shape;
use corepilot_theme::ef::{
    ButtonKind, ButtonSize, ChipKind, Ef, EfButton, EfChip, EfConfirmBar, EfDataBand, EfEmpty,
    EfFlowLane, EfFlowNode, EfHazardBanner, EfHue, EfNumeral, EfPanel, EfPlate, EfProgress,
    EfReadout, EfScrim, EfSectionTitle, EfSegmented, EfSparkline, EfStat, EfTab, EfTabs, EfText,
    EfToggle, EfTone, FlowState, PlateSize, ProgressKind, TabsKind, ef_text,
};
use corepilot_theme::{EndfieldIcon, Lang, endfield_icon, tf, tf_string};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Task, WeakEntity, Window, canvas, div, point, px, relative, size,
};

use crate::app_model::CorePilotGlobal;

const MB_F64: f64 = 1024.0 * 1024.0;
const GB_F64: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptTab {
    Quick,
    Cron,
    Leaks,
    Deep,
}

impl OptTab {
    const fn index(self) -> usize {
        match self {
            Self::Quick => 0,
            Self::Cron => 1,
            Self::Leaks => 2,
            Self::Deep => 3,
        }
    }

    const fn from_index(ix: usize) -> Self {
        match ix {
            0 => Self::Quick,
            1 => Self::Cron,
            2 => Self::Leaks,
            _ => Self::Deep,
        }
    }
}

// =============================================================================
// 7-Stage One-Click Optimize Pipeline Types
// =============================================================================

const HERO_STEP_COUNT: usize = 7;

const HERO_STEPS: &[(&str, &str)] = &[
    ("清理残留", "REAP"),
    ("释放内存", "TRIM RAM"),
    ("清理缓存", "PURGE"),
    ("临时文件", "TEMP"),
    ("刷新 DNS", "DNS"),
    ("游戏优化", "TWEAKS"),
    ("卓越性能", "ULTIMATE"),
];

/// Safe, reversible, zero-reboot gaming tweaks applied by One-Click when not yet on.
const RECOMMENDED_TWEAKS: &[&str] = &[
    "game_mode_on",
    "game_dvr_off",
    "network_throttling_off",
    "mmcss_gaming",
    "foreground_boost",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum StageState {
    Idle,
    Running,
    Done,
    Failed,
}

#[derive(Clone)]
struct OneClickOutcome {
    ok: bool,
    freed_bytes: u64,
    temp_files: u32,
    temp_bytes: u64,
    reaped_killed: u32,
    tweaks_enabled: usize,
    plan_switched: bool,
    failed_labels: Vec<String>,
}

enum OneClickEvent {
    StageStart(usize),
    StageDone(usize, bool, SharedString),
    MemUpdated(MemoryBreakdown),
    /// A recommended tweak was applied and its snapshot already persisted by the producer.
    TweaksSaved,
    PlanUpdated(String),
    Finished(OneClickOutcome),
}

// =============================================================================
// Cron Metadata (1:1 parity with origin/main:src/pages/Cron.tsx)
// =============================================================================

const CRON_ORDER: &[&str] = &[
    "purge_standby",
    "trim_ws",
    "clean_temp",
    "flush_dns",
    "leak_alert",
];

const CRON_INTERVALS: &[(u64, &str, &str)] = &[
    (10, "10 秒", "10s"),
    (60, "1 分钟", "1m"),
    (600, "10 分钟", "10m"),
    (1800, "30 分钟", "30m"),
    (3600, "1 小时", "1h"),
    (21_600, "6 小时", "6h"),
    (86_400, "每天", "Daily"),
];

const FREE_MB_PRESETS: &[u64] = &[512, 1024, 2048, 4096, 8192];
const STANDBY_MB_PRESETS: &[u64] = &[512, 1024, 2048, 4096, 8192, 10240];

struct CronTaskMeta {
    icon: EndfieldIcon,
    min_secs: u64,
    zh_title: &'static str,
    en_title: &'static str,
    zh_desc: &'static str,
    en_desc: &'static str,
    zh_min_why: &'static str,
    en_min_why: &'static str,
}

fn cron_meta(task: &str) -> CronTaskMeta {
    match task {
        "purge_standby" => CronTaskMeta {
            icon: EndfieldIcon::Refresh,
            min_secs: 300,
            zh_title: "清空待机内存 (Standby List)",
            en_title: "Purge Standby List",
            zh_desc: "把系统缓存的待机页面归还为空闲内存，缓解大型游戏的卡顿",
            en_desc: "Return cached standby pages to free memory; helps stutter in big games",
            zh_min_why: "过于频繁会丢掉 Windows 文件缓存导致更多读盘，推荐用“条件触发”仅在空闲不足时清理",
            en_min_why: "Too frequent throws away Windows' file cache; prefer ISLC condition trigger",
        },
        "trim_ws" => CronTaskMeta {
            icon: EndfieldIcon::Memory,
            min_secs: 300,
            zh_title: "定时释放工作集 (Trim Working Sets)",
            en_title: "Trim Working Sets",
            zh_desc: "让后台进程把暂时不用的驻留内存交回系统",
            en_desc: "Every process hands idle resident memory back to the system",
            zh_min_why: "过于频繁会让每个程序反复把内存读回来，界面与游戏都会变卡",
            en_min_why: "Too frequent forces every app to page memory back in, causing stutter",
        },
        "clean_temp" => CronTaskMeta {
            icon: EndfieldIcon::Trash,
            min_secs: 3600,
            zh_title: "清理临时文件",
            en_title: "Clean Temp Files",
            zh_desc: "删除用户与系统临时目录里的残留文件",
            en_desc: "Delete leftovers in user and system temp folders",
            zh_min_why: "临时文件不会每分钟堆积，频繁扫描只是无谓的磁盘读写",
            en_min_why: "Temp files do not accumulate every minute; avoid needless disk churn",
        },
        "flush_dns" => CronTaskMeta {
            icon: EndfieldIcon::Network,
            min_secs: 600,
            zh_title: "刷新 DNS 缓存",
            en_title: "Flush DNS Cache",
            zh_desc: "清空解析缓存，改善部分网站或联机节点无法连接的问题",
            en_desc: "Clear the local DNS resolver cache when sites fail to resolve",
            zh_min_why: "缓存本身能加快访问，频繁清空只会让每次打开网页都重新解析",
            en_min_why: "The cache speeds lookups up; flushing too often forces re-resolution",
        },
        _ => CronTaskMeta {
            icon: EndfieldIcon::Activity,
            min_secs: 60,
            zh_title: "内存泄漏提醒",
            en_title: "Memory-Leak Alerts",
            zh_desc: "后台按分钟追踪进程与内核池，发现持续单调增长时推送系统通知",
            en_desc: "Watches per-process private bytes and kernel pools for sustained leaks",
            zh_min_why: "检测依赖分钟级趋势斜率，更频繁的检查不会更早发现",
            en_min_why: "Detection works on minute-scale trends; faster ticks find nothing sooner",
        },
    }
}

// =============================================================================
// All 25 Reversible Deep Tweaks (1:1 parity with origin/main:src/pages/System.tsx)
// =============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum TweakZone {
    Performance,
    System,
    Security,
}

struct TweakSpec {
    id: &'static str,
    zone: TweakZone,
    needs_reboot: bool,
    zh_title: &'static str,
    en_title: &'static str,
    zh_desc: &'static str,
    en_desc: &'static str,
    zh_risk: &'static str,
    en_risk: &'static str,
}

const ALL_TWEAKS: &[TweakSpec] = &[
    // ---- Zone 0: Performance & Gaming (10) ----
    TweakSpec {
        id: "mmcss_gaming",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "游戏多媒体调度 (MMCSS)",
        en_title: "Gaming MMCSS Profile",
        zh_desc: "提高游戏线程的 MMCSS 调度与 GPU 优先级，减少系统后台预留占比",
        en_desc: "Higher MMCSS scheduling and GPU priority for active game threads",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "foreground_boost",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "前台程序优先",
        en_title: "Foreground Window Boost",
        zh_desc: "偏向前台窗口获得更长的 CPU 调度时间片，降低键鼠输入延迟与抖动",
        en_desc: "Longer CPU scheduling quanta for the active foreground window",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "network_throttling_off",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "关闭网络节流",
        en_title: "Disable Network Throttling",
        zh_desc: "取消多媒体播放期间的系统网络数据包限速，改善联机延迟",
        en_desc: "Removes multimedia network packet throttling for lower online latency",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "game_dvr_off",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "关闭 Game DVR 后台录制",
        en_title: "Disable Game DVR",
        zh_desc: "停止系统自带的后台游戏画面录制，节省显存并稳定帧时间",
        en_desc: "Stops built-in background game capture to steady frame times",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "ultimate_power_plan",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "卓越性能电源计划",
        en_title: "Ultimate Performance Plan",
        zh_desc: "解锁并切换至隐藏的 Windows 卓越性能计划，消除微休眠延迟",
        en_desc: "Unhides and activates Windows Ultimate Performance power scheme",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "game_mode_on",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "Windows 游戏模式",
        en_title: "Windows Game Mode",
        zh_desc: "确保游戏模式开启，游戏期间暂停后台更新安装与干扰通知",
        en_desc: "Ensures Windows Game Mode pauses updates and notifications while gaming",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "global_timer_res",
        zone: TweakZone::Performance,
        needs_reboot: true,
        zh_title: "全局计时器分辨率",
        en_title: "Global Timer Resolution",
        zh_desc: "让程序请求的高精度计时器全局生效，改善部分游戏帧时间稳定性（需重启）",
        en_desc: "Applies high-resolution timer requests globally for steadier frame pacing (reboot)",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "hags_on",
        zone: TweakZone::Performance,
        needs_reboot: true,
        zh_title: "硬件加速 GPU 计划 (HAGS)",
        en_title: "Hardware-Accelerated GPU Scheduling",
        zh_desc: "由显卡自行管理显存调度以降低渲染延迟，需较新显卡与驱动（需重启）",
        en_desc: "Lets the GPU schedule its own VRAM queues for lower latency (reboot)",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "mouse_accel_off",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "关闭鼠标加速",
        en_title: "Disable Mouse Acceleration",
        zh_desc: "关闭 Windows “提高指针精确度”，实现 1:1 原始瞄准手感",
        en_desc: "Turns off Enhance Pointer Precision for true 1:1 mouse movement",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "power_throttling_off",
        zone: TweakZone::Performance,
        needs_reboot: false,
        zh_title: "关闭电源节流 (EcoQoS)",
        en_title: "Disable Power Throttling",
        zh_desc: "不再用 EcoQoS 限速后台录屏/语音软件，台式机推荐（笔记本会增加耗电）",
        en_desc: "Stops EcoQoS from throttling background apps (recommended for desktops)",
        zh_risk: "",
        en_risk: "",
    },
    // ---- Zone 1: System Overhead Reduction (11) ----
    TweakSpec {
        id: "ntfs_lastaccess_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "关闭 NTFS 访问时间戳",
        en_title: "Disable NTFS Last-Access",
        zh_desc: "读取文件时不再额外写入最后访问时间，减少 SSD 冗余写入",
        en_desc: "Skips timestamp writes on every file read to cut SSD wear",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "sysmain_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "停用预读服务 (SysMain)",
        en_title: "Disable SysMain (Superfetch)",
        zh_desc: "停止后台预加载服务，减少高速 SSD 上的无谓磁盘活动",
        en_desc: "Stops the background prefetch service to cut SSD disk churn",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "search_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "停用 Windows 搜索索引",
        en_title: "Disable Search Indexing",
        zh_desc: "停止后台持续建立文件索引，消除索引飙升引起的 CPU/磁盘卡顿",
        en_desc: "Stops continuous file indexing to prevent sudden CPU and disk spikes",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "background_apps_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "禁止商店应用后台运行",
        en_title: "Block Background Store Apps",
        zh_desc: "阻止 UWP 商店应用常驻后台消耗资源（相关应用后台通知将停止）",
        en_desc: "Stops Microsoft Store apps from running silently in the background",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "startup_delay_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "取消开机启动延迟",
        en_title: "Remove Startup Delay",
        zh_desc: "登录后立即启动自启程序，不再等待 Windows 默认约 10 秒延迟",
        en_desc: "Launches startup apps immediately after logon instead of waiting ~10s",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "delivery_p2p_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "关闭更新 P2P 分发",
        en_title: "Disable Update P2P Delivery",
        zh_desc: "不再把 Windows 更新包上传给其他电脑，节省上行网络带宽",
        en_desc: "Stops Windows Update from uploading patches to other PCs",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "widgets_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "关闭 Windows 小组件",
        en_title: "Disable Windows Widgets",
        zh_desc: "停用小组件面板及其后台 WebView 进程（原生注册表写入，绕过 UCPD 拦截）",
        en_desc: "Disables Windows Widgets board and its background WebView process",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "edge_preload_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "禁止 Edge 预加载与后台驻留",
        en_title: "Stop Edge Preloading",
        zh_desc: "禁止 Edge 开机静默预加载，关闭浏览器后不再驻留后台占用内存",
        en_desc: "Prevents Edge startup boost and background resident processes",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "transparency_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "关闭系统透明模糊效果",
        en_title: "Disable Windows Transparency",
        zh_desc: "关闭任务栏与窗口的亚克力模糊效果，略微减少合成器 GPU 开销",
        en_desc: "Turns off taskbar and window blur to save compositor GPU overhead",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "menu_delay_0",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "系统菜单零延迟弹出",
        en_title: "Instant System Menus",
        zh_desc: "取消右键与级联子菜单默认的 400ms 展开等待，操作更跟手",
        en_desc: "Removes the default 400ms hover wait on right-click and nested menus",
        zh_risk: "",
        en_risk: "",
    },
    TweakSpec {
        id: "telemetry_off",
        zone: TweakZone::System,
        needs_reboot: false,
        zh_title: "关闭诊断遥测服务",
        en_title: "Disable Diagnostic Telemetry",
        zh_desc: "停用 DiagTrack / dmwappushservice 后台诊断采集与上报",
        en_desc: "Stops background Windows diagnostic collection and upload services",
        zh_risk: "",
        en_risk: "",
    },
    // ---- Zone 2: Security / Danger Zone (4 — ALL require EfConfirmBar) ----
    TweakSpec {
        id: "vbs_off",
        zone: TweakZone::Security,
        needs_reboot: true,
        zh_title: "关闭内核隔离 / 内存完整性 (VBS/HVCI)",
        en_title: "Disable Core Isolation (VBS / HVCI)",
        zh_desc: "关闭基于虚拟化的内存保护开销，通常可提升游戏帧率（重启后生效）",
        en_desc: "Disables virtualization-based security overhead for higher FPS (reboot)",
        zh_risk: "会降低系统内核防护强度；部分高安全反作弊游戏可能要求保持开启。修改后需重启电脑生效，随时可一键还原。",
        en_risk: "Lowers kernel-level isolation; some anti-cheats require it enabled. Reboot required; one-click revert anytime.",
    },
    TweakSpec {
        id: "defender_rt_off",
        zone: TweakZone::Security,
        needs_reboot: false,
        zh_title: "关闭 Defender 实时防护",
        en_title: "Disable Windows Defender Real-Time",
        zh_desc: "暂停实时文件扫描，减少游戏加载与着色器编译时的磁盘卡顿",
        en_desc: "Pauses real-time AV scanning to remove disk stalls during game loads",
        zh_risk: "关闭后系统将暂停内置病毒实时拦截（若系统开启了“篡改保护”，此项可能会被拒绝修改）。",
        en_risk: "Leaves Windows without real-time malware protection until reverted (blocked if Tamper Protection is on).",
    },
    TweakSpec {
        id: "smartscreen_off",
        zone: TweakZone::Security,
        needs_reboot: false,
        zh_title: "关闭未知程序云端拦截 (SmartScreen)",
        en_title: "Disable SmartScreen Filter",
        zh_desc: "运行独立工具或未签名程序时不再触发云端校验与弹窗等待",
        en_desc: "Stops cloud reputation check delays when launching local unsigned tools",
        zh_risk: "下载并运行来源不明的程序时将不再弹出风险警告提示。",
        en_risk: "Downloaded unknown executables will launch without SmartScreen warnings.",
    },
    TweakSpec {
        id: "auto_update_off",
        zone: TweakZone::Security,
        needs_reboot: false,
        zh_title: "暂停 Windows 自动更新",
        en_title: "Pause Automatic Windows Updates",
        zh_desc: "阻止系统在游戏期间悄悄在后台下载安装补丁或计划重启",
        en_desc: "Blocks Windows from silently downloading updates or scheduling restarts",
        zh_risk: "系统将不再自动安装安全补丁，请记得定期手动检查 Windows 更新。",
        en_risk: "Security patches will not install automatically; check Windows Update manually.",
    },
];

// =============================================================================
// Formatting helpers
// =============================================================================

/// Number, decimal count and unit that `fmt_bytes` shows for a byte count.
fn bytes_parts(bytes: u64) -> (f64, usize, &'static str) {
    let b = bytes as f64;
    if bytes >= 1024 * 1024 * 1024 {
        (b / GB_F64, 2, "GB")
    } else if bytes >= 1024 * 1024 {
        (b / MB_F64, 0, "MB")
    } else if bytes >= 1024 {
        (b / 1024.0, 0, "KB")
    } else {
        (b, 0, "B")
    }
}

fn fmt_bytes(bytes: u64) -> String {
    let (value, decimals, unit) = bytes_parts(bytes);
    format!("{value:.decimals$} {unit}")
}

/// `fmt_bytes` text whose number glides under `id`; keyed per unit, so a unit change snaps.
fn glide_bytes(id: &str, bytes: u64, window: &mut Window, cx: &mut App) -> String {
    let (value, decimals, unit) = bytes_parts(bytes);
    let shown = motion::glide(format!("{id}-{unit}"), value as f32, window, cx);
    format!("{shown:.decimals$} {unit}")
}

/// `EfStat` of a byte count with its unit split out and the number gliding under `id` (per unit);
/// `—` when unknown.
fn bytes_stat(label: &'static str, bytes: Option<u64>, id: &str) -> EfStat {
    match bytes.map(bytes_parts) {
        Some((value, decimals, unit)) => EfStat::new(label, format!("{value:.decimals$}"))
            .unit(unit)
            .glide(format!("{id}-{unit}")),
        None => EfStat::new(label, "—"),
    }
}

fn fmt_countdown(secs: u64) -> String {
    if secs >= 3600 {
        format!(
            "{:02}:{:02}:{:02}",
            secs / 3600,
            (secs % 3600) / 60,
            secs % 60
        )
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

fn fmt_span(secs: u64, lang: Lang) -> String {
    if secs >= 3600 {
        tf_string(lang, format!("{} 小时", secs / 3600), format!("{}h", secs / 3600)).to_string()
    } else {
        let m = (secs / 60).max(1);
        tf_string(lang, format!("{m} 分钟"), format!("{m} min")).to_string()
    }
}

fn fmt_time_hms(epoch_ms: f64) -> String {
    let ms = epoch_ms as i64;
    match Local.timestamp_millis_opt(ms).single() {
        Some(dt) => dt.format("%H:%M:%S").to_string(),
        None => "—".to_string(),
    }
}

// =============================================================================
// Confirm modal target (security tweaks OR leak process restart/end)
// =============================================================================

#[derive(Clone)]
enum PendingConfirm {
    DangerTweak(&'static TweakSpec),
    RestartLeakProc { pid: u32, name: String },
    EndLeakProc { pid: u32, name: String },
}

/// One run-history row, formatted when the history changes instead of on every frame.
struct HistoryRow {
    /// Element id from the record identity, so a row keeps its id while newer runs push it down.
    key: SharedString,
    task: String,
    ok: bool,
    detail: SharedString,
    time: SharedString,
}

// =============================================================================
// ProtoOptimizeView
// =============================================================================

pub struct ProtoOptimizeView {
    is_active: bool,
    active_tab: OptTab,
    tab_dir: SwapDir,

    // Memory & Power Plan telemetry
    mem: Option<MemoryBreakdown>,
    power_plan: Option<String>,
    loading_stats: bool,

    // Hero 7-stage One-Click choreography
    busy_all: bool,
    hero_stage_states: [StageState; HERO_STEP_COUNT],
    hero_stage_badges: [Option<SharedString>; HERO_STEP_COUNT],
    hero_outcome: motion::Lingering<OneClickOutcome>,

    // Individual action cards
    card_busy: HashMap<&'static str, bool>,
    card_result: HashMap<&'static str, (bool, SharedString, u64)>,

    // Cron scheduler state
    cron_jobs: Vec<AutomationJobCfg>,
    cron_status: Option<AutoStatus>,
    cron_polled_at: Instant,
    cron_busy_job: Option<String>,
    /// The 30 newest history rows, rebuilt only when the history changes.
    cron_history: Vec<HistoryRow>,
    /// Job id -> (ok, "time · detail") of its latest run, rebuilt with `cron_history`.
    cron_last: HashMap<String, (bool, SharedString)>,

    // Leak watcher state
    leak_report: Option<LeakReport>,
    leak_loading: bool,
    /// Sparkline points per (suspect?, pid); an unchanged trend keeps its `Arc` (sparkline cache hit).
    leak_trends: HashMap<(bool, u32), Arc<[f32]>>,
    /// (pid, restart?) of the process action in flight.
    leak_busy: Option<(u32, bool)>,
    leak_action_msg: Option<(bool, SharedString)>,
    /// Bumped per action message so each new message replays the banner entrance.
    leak_msg_seq: u64,

    // Deep tweaks state
    tweaks_state: TweaksState,
    optimistic_tweaks: HashMap<&'static str, bool>,
    tweak_busy: Option<String>,
    restore_busy: bool,
    revert_all_busy: bool,
    deep_banner_msg: motion::Lingering<(bool, SharedString)>,
    /// Bumped per banner message so each new message replays the banner entrance.
    deep_banner_seq: u64,

    // Shared confirmation bar
    pending_confirm: motion::Lingering<PendingConfirm>,

    // Owned async tasks (cancelled when the view drops). One-shot operations are detached
    // instead: each is bounded, holds only a weak view handle and persists its own result, so a
    // newer operation can never cancel an older one and strand its busy flag.
    _stats_task: Option<Task<()>>,
    /// Latest power-plan request; a newer pick supersedes the older continuation.
    _power_task: Option<Task<()>>,
    _cron_poll_task: Option<Task<()>>,
    _leak_poll_task: Option<Task<()>>,
    _cron_run_task: Option<Task<()>>,
}

impl ProtoOptimizeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rt = CorePilotGlobal::runtime(cx);
        let tweaks_state = rt.tweaks();
        let cron_jobs = rt.settings().automation;

        let mut view = Self {
            is_active: true,
            active_tab: OptTab::Quick,
            tab_dir: SwapDir::Forward,
            mem: None,
            power_plan: None,
            loading_stats: true,
            busy_all: false,
            hero_stage_states: [StageState::Idle; HERO_STEP_COUNT],
            hero_stage_badges: std::array::from_fn(|_| None),
            hero_outcome: motion::Lingering::new(),
            card_busy: HashMap::new(),
            card_result: HashMap::new(),
            cron_jobs,
            cron_status: None,
            cron_polled_at: Instant::now(),
            cron_busy_job: None,
            cron_history: Vec::new(),
            cron_last: HashMap::new(),
            leak_report: None,
            leak_loading: false,
            leak_trends: HashMap::new(),
            leak_busy: None,
            leak_action_msg: None,
            leak_msg_seq: 0,
            tweaks_state,
            optimistic_tweaks: HashMap::new(),
            tweak_busy: None,
            restore_busy: false,
            revert_all_busy: false,
            deep_banner_msg: motion::Lingering::new(),
            deep_banner_seq: 0,
            pending_confirm: motion::Lingering::new(),
            _stats_task: None,
            _power_task: None,
            _cron_poll_task: None,
            _leak_poll_task: None,
            _cron_run_task: None,
        };
        view.refresh_system_stats(window, cx);
        view
    }

    /// Pause all background tab pollers when the Protocols chamber or Optimize
    /// sub-tab is hidden (`0` timer wakeups / `0` CPU when inactive), and resume
    /// cleanly on `false -> true`.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.is_active == active {
            return;
        }
        self.is_active = active;
        if !active {
            self._cron_poll_task = None;
            self._leak_poll_task = None;
            return;
        }
        match self.active_tab {
            OptTab::Cron => self.start_cron_polling_ctx(cx),
            OptTab::Leaks => self.start_leak_polling_ctx(cx),
            OptTab::Quick | OptTab::Deep => {}
        }
        cx.notify();
    }

    fn switch_tab(&mut self, next: OptTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab == next {
            return;
        }
        self.tab_dir = if next.index() > self.active_tab.index() {
            SwapDir::Forward
        } else {
            SwapDir::Back
        };
        self.active_tab = next;

        // Cancel background tab pollers immediately when leaving their tab (0 idle cost).
        if next != OptTab::Cron {
            self._cron_poll_task = None;
        }
        if next != OptTab::Leaks {
            self._leak_poll_task = None;
        }

        match next {
            OptTab::Quick => self.refresh_system_stats(window, cx),
            OptTab::Cron => self.start_cron_polling(window, cx),
            OptTab::Leaks => self.start_leak_polling(window, cx),
            OptTab::Deep => {
                let rt = CorePilotGlobal::runtime(cx);
                self.tweaks_state = rt.tweaks();
            }
        }
        cx.notify();
    }

    fn refresh_system_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading_stats = true;
        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    let mem = rt_bg.memory_breakdown().await;
                    let plan = win_util::get_power_plan().await.ok();
                    (mem, plan)
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.loading_stats = false;
                if let Ok((mem, plan)) = res {
                    view.mem = mem;
                    view.power_plan = plan;
                }
                cx.notify();
            });
        });
        self._stats_task = Some(task);
        cx.notify();
    }

    fn set_power_plan(&mut self, plan: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let prev = self.power_plan.clone();
        self.power_plan = Some(plan.to_string());
        cx.notify();

        let rt = CorePilotGlobal::runtime(cx);
        let plan_s = plan.to_string();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    match win_util::set_power_plan(plan_s).await {
                        Ok(()) => Ok(()),
                        Err(_) => Err(win_util::get_power_plan().await.ok()),
                    }
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                match res {
                    Ok(Ok(())) => view.power_plan = Some(plan.to_string()),
                    Ok(Err(actual)) => view.power_plan = actual.or(prev),
                    Err(_) => view.power_plan = prev,
                }
                cx.notify();
            });
        });
        self._power_task = Some(task);
    }

    // =========================================================================
    // Hero 7-Stage One-Click Optimize (async_channel streaming choreography)
    // =========================================================================

    fn run_one_click_all(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy_all {
            return;
        }
        self.busy_all = true;
        self.hero_outcome.set(None);
        self.hero_stage_states = [StageState::Idle; HERO_STEP_COUNT];
        self.hero_stage_badges = std::array::from_fn(|_| None);
        cx.notify();

        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        let rt_fg = rt.clone();
        let already_applied = self.tweaks_state.applied.clone();
        let (tx, rx) = async_channel::unbounded::<OneClickEvent>();

        // Producer on Tokio background runtime (zero GPUI foreground blocking).
        rt.spawn_bg(async move {
            let mut failed_labels: Vec<String> = Vec::new();
            let before = rt_bg.memory_breakdown().await;

            // Stage 0: Reap orphaned agent/MCP helper trees (8088ba1)
            let _ = tx.send(OneClickEvent::StageStart(0)).await;
            let reaped_killed = match rt_bg.reap_leftovers().await {
                Ok(r) => {
                    let badge = if r.killed > 0 {
                        tf_string(lang, format!("-{} 进程", r.killed), format!("-{} proc", r.killed))
                    } else {
                        SharedString::from(tf(lang, "无残留", "CLEAN"))
                    };
                    let _ = tx.send(OneClickEvent::StageDone(0, true, badge)).await;
                    r.killed
                }
                Err(_) => {
                    failed_labels.push(tf(lang, "清理残留进程", "End leftovers").into());
                    let _ = tx
                        .send(OneClickEvent::StageDone(0, false, SharedString::from("ERR")))
                        .await;
                    0
                }
            };

            // Stage 1: Free Working Sets
            let _ = tx.send(OneClickEvent::StageStart(1)).await;
            match win_util::free_working_sets().await {
                Ok(()) => {
                    let _ = tx
                        .send(OneClickEvent::StageDone(
                            1,
                            true,
                            SharedString::from(tf(lang, "已释放", "TRIMMED")),
                        ))
                        .await;
                }
                Err(_) => {
                    failed_labels.push(tf(lang, "释放内存", "Free memory").into());
                    let _ = tx
                        .send(OneClickEvent::StageDone(1, false, SharedString::from("ERR")))
                        .await;
                }
            }

            // Stage 2: RAMMap order — Flush Modified List -> Purge Standby -> 400ms settle -> measure NOW!
            let _ = tx.send(OneClickEvent::StageStart(2)).await;
            let _ = rt_bg.flush_modified_list().await;
            let purge_ok = win_util::purge_standby().await.is_ok();
            rt_bg.sleep(Duration::from_millis(400)).await;
            let after_mem = rt_bg.memory_breakdown().await;
            let freed_bytes = match (&before, &after_mem) {
                (Some(b), Some(a)) => a.avail.saturating_sub(b.avail),
                _ => 0,
            };
            if let Some(m) = after_mem {
                let _ = tx.send(OneClickEvent::MemUpdated(m)).await;
            }
            if purge_ok {
                let badge = if freed_bytes >= 1024 * 1024 {
                    SharedString::from(format!("+{}", fmt_bytes(freed_bytes)))
                } else {
                    SharedString::from(tf(lang, "缓存已清", "PURGED"))
                };
                let _ = tx.send(OneClickEvent::StageDone(2, true, badge)).await;
            } else {
                failed_labels.push(tf(lang, "清理缓存", "Clear cache").into());
                let _ = tx
                    .send(OneClickEvent::StageDone(2, false, SharedString::from("ERR")))
                    .await;
            }

            // Stage 3 & Stage 4 in parallel: Clean Temp || Flush DNS
            let _ = tx.send(OneClickEvent::StageStart(3)).await;
            let _ = tx.send(OneClickEvent::StageStart(4)).await;
            let tmp_handle = rt_bg.spawn_bg(win_util::clean_temp());
            let dns_handle = rt_bg.spawn_bg(win_util::flush_dns());
            let tmp_res = tmp_handle.await.ok().and_then(Result::ok);
            let dns_ok = dns_handle.await.ok().is_some_and(|r| r.is_ok());

            let (temp_files, temp_bytes) = match tmp_res {
                Some(c) => {
                    let badge = tf_string(
                        lang,
                        format!("{} 文件", c.files),
                        format!("{} files", c.files),
                    );
                    let _ = tx.send(OneClickEvent::StageDone(3, true, badge)).await;
                    (c.files, c.bytes)
                }
                None => {
                    failed_labels.push(tf(lang, "清理临时文件", "Clean temp").into());
                    let _ = tx
                        .send(OneClickEvent::StageDone(3, false, SharedString::from("ERR")))
                        .await;
                    (0, 0)
                }
            };
            if dns_ok {
                let _ = tx
                    .send(OneClickEvent::StageDone(
                        4,
                        true,
                        SharedString::from("DNS OK"),
                    ))
                    .await;
            } else {
                failed_labels.push(tf(lang, "刷新 DNS", "Flush DNS").into());
                let _ = tx
                    .send(OneClickEvent::StageDone(4, false, SharedString::from("ERR")))
                    .await;
            }

            // Stage 5: Apply safe reversible RECOMMENDED gaming tweaks. Each snapshot is persisted
            // here, not by the view, so it survives the view closing mid-run.
            let _ = tx.send(OneClickEvent::StageStart(5)).await;
            let mut tweaks_enabled = 0usize;
            let mut tweaks_failed = false;
            for &tid in RECOMMENDED_TWEAKS {
                if already_applied.get(tid).copied().unwrap_or(false) {
                    continue;
                }
                match tweaks::tweak_apply_async(tid.to_string()).await {
                    Ok(snap) => {
                        tweaks_enabled += 1;
                        rt_bg.update_tweaks(|st| {
                            st.applied.insert(tid.to_string(), true);
                            if !snap.is_empty() {
                                st.snapshots.insert(tid.to_string(), snap);
                            }
                        });
                        let _ = tx.send(OneClickEvent::TweaksSaved).await;
                    }
                    Err(_) => {
                        tweaks_failed = true;
                    }
                }
            }
            if tweaks_failed {
                failed_labels.push(tf(lang, "推荐游戏优化", "Gaming tweaks").into());
                let _ = tx
                    .send(OneClickEvent::StageDone(5, false, SharedString::from("ERR")))
                    .await;
            } else {
                let badge = if tweaks_enabled > 0 {
                    tf_string(lang, format!("+{tweaks_enabled} 项"), format!("+{tweaks_enabled}"))
                } else {
                    SharedString::from(tf(lang, "已全开", "ALL ON"))
                };
                let _ = tx.send(OneClickEvent::StageDone(5, true, badge)).await;
            }

            // Stage 6: Switch to Ultimate Performance power plan
            let _ = tx.send(OneClickEvent::StageStart(6)).await;
            let plan_switched = match win_util::set_power_plan("ultimate".to_string()).await {
                Ok(()) => {
                    let _ = tx
                        .send(OneClickEvent::PlanUpdated("ultimate".to_string()))
                        .await;
                    let _ = tx
                        .send(OneClickEvent::StageDone(
                            6,
                            true,
                            SharedString::from(tf(lang, "卓越 ✓", "ULT ✓")),
                        ))
                        .await;
                    true
                }
                Err(_) => {
                    failed_labels.push(tf(lang, "卓越性能电源计划", "Ultimate plan").into());
                    let _ = tx
                        .send(OneClickEvent::StageDone(6, false, SharedString::from("ERR")))
                        .await;
                    false
                }
            };

            // Final memory breakdown refresh
            if let Some(final_mem) = rt_bg.memory_breakdown().await {
                let _ = tx.send(OneClickEvent::MemUpdated(final_mem)).await;
            }

            let ok = failed_labels.is_empty();
            let _ = tx
                .send(OneClickEvent::Finished(OneClickOutcome {
                    ok,
                    freed_bytes,
                    temp_files,
                    temp_bytes,
                    reaped_killed,
                    tweaks_enabled,
                    plan_switched,
                    failed_labels,
                }))
                .await;
        });

        // Consumer on GPUI foreground executor: streams every stage transition immediately.
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = rx.recv().await {
                let keep_going = this
                    .update_in(cx, |view, _, cx| {
                        match ev {
                            OneClickEvent::StageStart(ix) => {
                                if ix < HERO_STEP_COUNT {
                                    view.hero_stage_states[ix] = StageState::Running;
                                }
                            }
                            OneClickEvent::StageDone(ix, ok, badge) => {
                                if ix < HERO_STEP_COUNT {
                                    view.hero_stage_states[ix] = if ok {
                                        StageState::Done
                                    } else {
                                        StageState::Failed
                                    };
                                    view.hero_stage_badges[ix] = Some(badge);
                                }
                            }
                            OneClickEvent::MemUpdated(m) => {
                                view.mem = Some(m);
                            }
                            OneClickEvent::TweaksSaved => {
                                view.tweaks_state = rt_fg.tweaks();
                            }
                            OneClickEvent::PlanUpdated(plan) => {
                                view.power_plan = Some(plan);
                            }
                            OneClickEvent::Finished(outcome) => {
                                view.busy_all = false;
                                view.hero_outcome.set(Some(outcome));
                                cx.notify();
                                return false;
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn run_quick_card(
        &mut self,
        key: &'static str,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.card_busy.get(key).copied().unwrap_or(false) {
            return;
        }
        self.card_busy.insert(key, true);
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    let before = rt_bg.memory_breakdown().await;
                    let msg: Result<String, String> = match key {
                        "ws" => win_util::free_working_sets()
                            .await
                            .map(|()| String::new())
                            .map_err(|e| e.to_string()),
                        "standby" => {
                            let _ = rt_bg.flush_modified_list().await;
                            win_util::purge_standby()
                                .await
                                .map(|()| String::new())
                                .map_err(|e| e.to_string())
                        }
                        "temp" => win_util::clean_temp()
                            .await
                            .map(|c| {
                                if lang.is_en() {
                                    format!("Cleaned {} files · {}", c.files, fmt_bytes(c.bytes))
                                } else {
                                    format!("已清理 {} 个临时文件 · {}", c.files, fmt_bytes(c.bytes))
                                }
                            })
                            .map_err(|e| e.to_string()),
                        "dns" => win_util::flush_dns()
                            .await
                            .map(|()| {
                                tf(lang, "DNS 解析缓存已刷新", "DNS resolver cache flushed")
                                    .to_string()
                            })
                            .map_err(|e| e.to_string()),
                        _ => rt_bg
                            .reap_leftovers()
                            .await
                            .map(|r| {
                                if r.killed > 0 {
                                    if lang.is_en() {
                                        format!("Ended {} leftover helper processes", r.killed)
                                    } else {
                                        format!("已清理 {} 个残留助手进程（{} 棵进程树）", r.killed, r.trees)
                                    }
                                } else {
                                    tf(lang, "未发现孤立残留助手进程", "No orphaned helper processes found")
                                        .to_string()
                                }
                            })
                            .map_err(|e| e.to_string()),
                    };

                    if key == "ws" || key == "standby" {
                        rt_bg.sleep(Duration::from_millis(400)).await;
                    }
                    let fresh_mem = rt_bg.memory_breakdown().await;
                    let final_msg = match msg {
                        Ok(s) if s.is_empty() => {
                            let freed = match (&before, &fresh_mem) {
                                (Some(b), Some(a)) => a.avail.saturating_sub(b.avail),
                                _ => 0,
                            };
                            if key == "ws" {
                                Ok(if freed >= 1024 * 1024 {
                                    if lang.is_en() {
                                        format!("Freed {} idle RAM", fmt_bytes(freed))
                                    } else {
                                        format!("已回收空闲内存 +{}", fmt_bytes(freed))
                                    }
                                } else {
                                    tf(lang, "已释放进程工作集", "Working sets trimmed").to_string()
                                })
                            } else {
                                Ok(if freed >= 1024 * 1024 {
                                    if lang.is_en() {
                                        format!("Freed {} standby cache", fmt_bytes(freed))
                                    } else {
                                        format!("已清理待机缓存 +{}", fmt_bytes(freed))
                                    }
                                } else {
                                    tf(lang, "已清空 Standby 缓存", "Standby cache cleared")
                                        .to_string()
                                })
                            }
                        }
                        other => other,
                    };
                    (final_msg, fresh_mem)
                })
                .await;

            let _ = this.update_in(cx, |view, _, cx| {
                view.card_busy.insert(key, false);
                if let Ok((msg, fresh_mem)) = res {
                    if let Some(m) = fresh_mem {
                        view.mem = Some(m);
                    }
                    let prev_seq = view.card_result.get(key).map(|x| x.2).unwrap_or(0);
                    let entry = match msg {
                        Ok(s) => (true, SharedString::from(s), prev_seq.wrapping_add(1)),
                        Err(e) => (false, SharedString::from(e), prev_seq.wrapping_add(1)),
                    };
                    view.card_result.insert(key, entry);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // =========================================================================
    // Cron Scheduler Actions & Polling (strictly scoped to Cron tab)
    // =========================================================================

    fn start_cron_polling(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.start_cron_polling_ctx(cx);
    }

    fn start_cron_polling_ctx(&mut self, cx: &mut Context<Self>) {
        if !self.is_active {
            self._cron_poll_task = None;
            return;
        }
        let rt = CorePilotGlobal::runtime(cx);
        self.cron_jobs = rt.settings().automation;
        let rt_poll = rt.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                if first || !corepilot_core::ui_visibility::ui_occluded() {
                    first = false;
                    let st = rt_poll.automation_status().await;
                    let alive = this
                        .update(cx, |view, cx| {
                            if !view.is_active || view.active_tab != OptTab::Cron {
                                return false;
                            }
                            let changed = match view.cron_status.as_ref() {
                                None => true,
                                Some(prev) => {
                                    prev.history != st.history
                                        || prev.next != st.next
                                        || prev.mem.map(|m| {
                                            (
                                                m.free >> 24,
                                                m.standby >> 24,
                                                m.modified >> 24,
                                                m.total >> 24,
                                            )
                                        }) != st.mem.map(|m| {
                                            (
                                                m.free >> 24,
                                                m.standby >> 24,
                                                m.modified >> 24,
                                                m.total >> 24,
                                            )
                                        })
                                }
                            };
                            view.set_cron_status(st);
                            if changed {
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                } else {
                    let alive = this
                        .read_with(cx, |view, _| {
                            view.is_active && view.active_tab == OptTab::Cron
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_secs(2))
                    .await;
            }
        });
        self._cron_poll_task = Some(task);
    }

    fn patch_cron_job(
        &mut self,
        job_id: &str,
        patch: impl FnOnce(&mut AutomationJobCfg),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rt = CorePilotGlobal::runtime(cx);
        rt.update_settings(|s| {
            s.ensure_automation_defaults();
            if let Some(job) = s.automation.iter_mut().find(|j| j.id == job_id) {
                patch(job);
            }
        });
        self.cron_jobs = rt.settings().automation;
        cx.notify();
        // Pull fresh next-run timings right away.
        if self.active_tab == OptTab::Cron {
            self.start_cron_polling(window, cx);
        }
    }

    fn trigger_cron_now(&mut self, job_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.cron_busy_job.is_some() {
            return;
        }
        self.cron_busy_job = Some(job_id.clone());
        cx.notify();

        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let _ = rt_bg.run_automation_job_now(job_id).await;
            let st = rt_bg.automation_status().await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.cron_busy_job = None;
                view.set_cron_status(st);
                cx.notify();
            });
        });
        self._cron_run_task = Some(task);
    }

    /// Stores a fresh scheduler status; history rows and last-run lines are formatted again only
    /// when the history itself changed.
    fn set_cron_status(&mut self, st: AutoStatus) {
        if self.cron_status.as_ref().is_none_or(|prev| prev.history != st.history) {
            self.cron_history = st
                .history
                .iter()
                .take(30)
                .map(|rec| HistoryRow {
                    key: format!("cron-rec-{}-{}", rec.id, rec.at as u64).into(),
                    task: rec.task.clone(),
                    ok: rec.ok,
                    detail: rec.detail.clone().into(),
                    time: fmt_time_hms(rec.at).into(),
                })
                .collect();
            self.cron_last.clear();
            for rec in &st.history {
                self.cron_last.entry(rec.id.clone()).or_insert_with(|| {
                    (rec.ok, format!("{} · {}", fmt_time_hms(rec.at), rec.detail).into())
                });
            }
        }
        self.cron_status = Some(st);
        self.cron_polled_at = Instant::now();
    }

    // =========================================================================
    // Memory-Leak Watcher Actions & Polling (strictly scoped to Leaks tab)
    // =========================================================================

    fn start_leak_polling(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.start_leak_polling_ctx(cx);
    }

    fn start_leak_polling_ctx(&mut self, cx: &mut Context<Self>) {
        if !self.is_active {
            self._leak_poll_task = None;
            return;
        }
        self.leak_loading = true;
        let rt = CorePilotGlobal::runtime(cx);
        let rt_poll = rt.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                if first || !corepilot_core::ui_visibility::ui_occluded() {
                    first = false;
                    let rep = rt_poll.leak_report().await;
                    let alive = this
                        .update(cx, |view, cx| {
                            if !view.is_active || view.active_tab != OptTab::Leaks {
                                return false;
                            }
                            let changed = view.leak_loading
                                || view.leak_report.as_ref() != Some(&rep);
                            view.leak_loading = false;
                            if changed {
                                view.set_leak_report(rep);
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                } else {
                    let alive = this
                        .read_with(cx, |view, _| {
                            view.is_active && view.active_tab == OptTab::Leaks
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_secs(10))
                    .await;
            }
        });
        self._leak_poll_task = Some(task);
    }

    fn execute_leak_proc_action(
        &mut self,
        pid: u32,
        name: String,
        restart: bool,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.leak_busy.is_some() {
            return;
        }
        self.leak_busy = Some((pid, restart));
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    if restart {
                        win_util::restart_task(pid).await
                    } else {
                        win_util::end_task(pid)
                    }
                })
                .await;
            let fresh = rt_bg.leak_report().await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.leak_busy = None;
                view.set_leak_report(fresh);
                view.leak_msg_seq = view.leak_msg_seq.wrapping_add(1);
                view.leak_action_msg = match res {
                    Ok(Ok(())) => Some((
                        false,
                        if restart {
                            tf_string(lang, format!("已重启 {name} (PID {pid})"), format!("Restarted {name} (PID {pid})"))
                        } else {
                            tf_string(lang, format!("已结束 {name} (PID {pid})"), format!("Ended {name} (PID {pid})"))
                        },
                    )),
                    Ok(Err(e)) => Some((true, SharedString::from(e.to_string()))),
                    Err(e) => Some((true, SharedString::from(e.to_string()))),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Stores a leak report; each row's sparkline points are rebuilt only when its trend changed.
    fn set_leak_report(&mut self, rep: LeakReport) {
        let mut trends = HashMap::with_capacity(rep.suspects.len() + rep.growers.len());
        let rows = rep.suspects.iter().map(|s| (true, s));
        for (is_suspect, s) in rows.chain(rep.growers.iter().map(|s| (false, s))) {
            let key = (is_suspect, s.pid);
            let kept = self.leak_trends.remove(&key).filter(|old| {
                old.len() == s.trend.len() && old.iter().zip(&s.trend).all(|(&a, &b)| a == b as f32)
            });
            trends.insert(key, kept.unwrap_or_else(|| s.trend.iter().map(|&v| v as f32).collect()));
        }
        self.leak_trends = trends;
        self.leak_report = Some(rep);
    }

    // =========================================================================
    // Deep Tweaks Actions (optimistic spring toggles + snapshot persistence)
    // =========================================================================

    fn on_tweak_toggle_request(
        &mut self,
        spec: &'static TweakSpec,
        enable: bool,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tweak_busy.is_some() || self.revert_all_busy || self.restore_busy {
            return;
        }
        if enable && spec.zone == TweakZone::Security {
            self.pending_confirm.set(Some(PendingConfirm::DangerTweak(spec)));
            cx.notify();
            return;
        }
        if enable {
            self.apply_tweak(spec, lang, window, cx);
        } else {
            self.revert_tweak(spec, lang, window, cx);
        }
    }

    fn apply_tweak(
        &mut self,
        spec: &'static TweakSpec,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = spec.id.to_string();
        self.tweak_busy = Some(id.clone());
        self.optimistic_tweaks.insert(spec.id, true);
        self.deep_banner_msg.set(None);
        cx.notify();

        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        cx.spawn_in(window, async move |this, cx| {
            // The snapshot is persisted next to the write, so it survives the view closing.
            let res = rt
                .spawn_bg(async move {
                    tweaks::tweak_apply_async(id.clone()).await.map(|snapshot| {
                        rt_bg.update_tweaks(|st| {
                            st.applied.insert(id.clone(), true);
                            if !snapshot.is_empty() {
                                st.snapshots.insert(id, snapshot);
                            }
                        });
                    })
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.tweak_busy = None;
                view.optimistic_tweaks.remove(spec.id);
                match res {
                    Ok(Ok(())) => {
                        view.tweaks_state = rt.tweaks();
                        let title = if lang.is_en() {
                            spec.en_title
                        } else {
                            spec.zh_title
                        };
                        view.set_deep_banner(
                            false,
                            tf_string(
                                lang,
                                format!(
                                    "已应用：{title}{}",
                                    if spec.needs_reboot { "（重启后生效）" } else { "" }
                                ),
                                format!(
                                    "Applied: {title}{}",
                                    if spec.needs_reboot { " (reboot required)" } else { "" }
                                ),
                            ),
                        );
                    }
                    Ok(Err(e)) => view.set_deep_banner(true, e.to_string()),
                    Err(e) => view.set_deep_banner(true, e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revert_tweak(
        &mut self,
        spec: &'static TweakSpec,
        lang: Lang,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = spec.id.to_string();
        let snapshot = self
            .tweaks_state
            .snapshots
            .get(&id)
            .cloned()
            .unwrap_or_default();
        self.tweak_busy = Some(id.clone());
        self.optimistic_tweaks.insert(spec.id, false);
        self.deep_banner_msg.set(None);
        cx.notify();

        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    tweaks::tweak_revert_async(id.clone(), snapshot).await.map(|()| {
                        rt_bg.update_tweaks(|st| {
                            st.applied.insert(id.clone(), false);
                            st.snapshots.remove(&id);
                        });
                    })
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.tweak_busy = None;
                view.optimistic_tweaks.remove(spec.id);
                match res {
                    Ok(Ok(())) => {
                        view.tweaks_state = rt.tweaks();
                        let title = if lang.is_en() {
                            spec.en_title
                        } else {
                            spec.zh_title
                        };
                        view.set_deep_banner(
                            false,
                            tf_string(lang, format!("已还原默认：{title}"), format!("Reverted: {title}")),
                        );
                    }
                    Ok(Err(e)) => view.set_deep_banner(true, e.to_string()),
                    Err(e) => view.set_deep_banner(true, e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows `msg` in the deep-tab banner; every new message replays the banner entrance.
    fn set_deep_banner(&mut self, is_err: bool, msg: impl Into<SharedString>) {
        self.deep_banner_msg.set(Some((is_err, msg.into())));
        self.deep_banner_seq = self.deep_banner_seq.wrapping_add(1);
    }

    fn create_restore_point(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.restore_busy {
            return;
        }
        self.restore_busy = true;
        self.set_deep_banner(
            false,
            tf(
                lang,
                "正在创建 Windows 系统还原点（耗时约 5–15 秒）…",
                "Creating Windows System Restore Point (5–15s)…",
            ),
        );
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        cx.spawn_in(window, async move |this, cx| {
            let res = rt.spawn_bg(tweaks::create_restore_point_async()).await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.restore_busy = false;
                match res {
                    Ok(Ok(())) => view.set_deep_banner(
                        false,
                        tf(
                            lang,
                            "系统还原点创建成功（CorePilot 优化前）",
                            "System Restore Point created successfully",
                        ),
                    ),
                    Ok(Err(e)) => view.set_deep_banner(true, e.to_string()),
                    Err(e) => view.set_deep_banner(true, e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revert_all_applied(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        if self.revert_all_busy {
            return;
        }
        let items: Vec<(String, String)> = self
            .tweaks_state
            .applied
            .iter()
            .filter(|(id, &on)| on && tweaks::is_known_tweak(id))
            .map(|(id, _)| {
                let snap = self
                    .tweaks_state
                    .snapshots
                    .get(id)
                    .cloned()
                    .unwrap_or_default();
                (id.clone(), snap)
            })
            .collect();
        if items.is_empty() {
            self.set_deep_banner(
                false,
                tf(lang, "当前没有已启用的深度优化项需要还原", "No applied tweaks to revert"),
            );
            cx.notify();
            return;
        }

        self.revert_all_busy = true;
        cx.notify();
        let rt = CorePilotGlobal::runtime(cx);
        let rt_bg = rt.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn_bg(async move {
                    let mut reverted = Vec::new();
                    let mut failed = Vec::new();
                    for (id, snap) in items {
                        match tweaks::tweak_revert_async(id.clone(), snap).await {
                            Ok(()) => reverted.push(id),
                            Err(e) => failed.push(format!("{id}: {e}")),
                        }
                    }
                    // Persisted next to the writes, so it survives the view closing.
                    rt_bg.update_tweaks(|st| {
                        for id in &reverted {
                            st.applied.insert(id.clone(), false);
                            st.snapshots.remove(id);
                        }
                    });
                    (reverted.len(), failed)
                })
                .await;

            let _ = this.update_in(cx, |view, _, cx| {
                view.revert_all_busy = false;
                if let Ok((reverted, failed)) = res {
                    view.tweaks_state = rt.tweaks();
                    if failed.is_empty() {
                        view.set_deep_banner(
                            false,
                            tf_string(
                                lang,
                                format!("已将 {reverted} 项修改全部还原至初始快照/默认值"),
                                format!("Reverted all {reverted} tweaks to original snapshot/defaults"),
                            ),
                        );
                    } else {
                        view.set_deep_banner(
                            true,
                            format!("Reverted {reverted}, failed: {}", failed.join("; ")),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // =========================================================================
    // Rendering: Quick tab
    // =========================================================================

    /// Body of `tab`. Rendered inside `motion::swap`, so it also draws a tab while it leaves.
    /// `(hero_t, banner_t)` are the presences of the hero outcome and the deep-tab banner.
    fn render_tab(
        &self,
        tab: OptTab,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
        (hero_t, banner_t): (Option<f32>, Option<f32>),
    ) -> AnyElement {
        match tab {
            OptTab::Quick => self
                .render_quick_tab(lang, view, window, cx, hero_t)
                .into_any_element(),
            OptTab::Cron => self.render_cron_tab(lang, view, window, cx).into_any_element(),
            OptTab::Leaks => self.render_leaks_tab(lang, view, window, cx).into_any_element(),
            OptTab::Deep => self
                .render_deep_tab(lang, view, cx, banner_t)
                .into_any_element(),
        }
    }

    /// `hero_t`: the presence of the outcome banner `opt-hero-outcome`.
    fn render_hero_pipeline(
        &self,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
        hero_t: Option<f32>,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let states = self.hero_stage_states;
        let completed = states
            .iter()
            .filter(|s| matches!(s, StageState::Done | StageState::Failed))
            .count();
        let hero_label = if self.busy_all {
            tf(lang, "正在执行优化…", "OPTIMIZING…")
        } else if self.hero_outcome.shown() {
            tf(lang, "再次战备优化", "RUN AGAIN")
        } else {
            tf(lang, "一键全项优化", "OPTIMIZE ALL")
        };

        let mut stations = h_flex().w_full().items_center();
        for (i, &(zh, en)) in HERO_STEPS.iter().enumerate() {
            let state = states[i];
            if i > 0 {
                let finished = matches!(states[i - 1], StageState::Done | StageState::Failed);
                stations = stations.child(stage_connector(i - 1, finished, window, cx));
            }
            let detail = match (&self.hero_stage_badges[i], state) {
                (Some(badge), _) => badge.clone(),
                (None, StageState::Running) => SharedString::from(tf(lang, "执行中…", "ACTIVE…")),
                (None, _) => SharedString::from(tf(lang, "待命", "STANDBY")),
            };
            stations = stations.child(
                EfFlowNode::new(("opt-node", i), format!("{:02}", i + 1), tf(lang, zh, en))
                    .state(state.flow())
                    .detail(detail)
                    .width(124.0),
            );
        }

        EfFlowLane::new("01")
            .title(tf(lang, "一键全项战备优化", "ONE-CLICK COMBAT READINESS OPTIMIZE"))
            .child(
                v_flex()
                    .gap(px(12.))
                    .p(px(12.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                ef_text(
                                    EfText::Caption,
                                    tf(
                                        lang,
                                        "清理残留进程 → 释放内存 → 写回并清缓存 → 临时文件 ∥ 刷新 DNS → 推荐游戏优化 → 卓越性能",
                                        "Reap Leftovers → Trim RAM → Flush+Purge → Temp ∥ DNS → Gaming Tweaks → Ultimate Plan",
                                    ),
                                    ef.ink_secondary,
                                    cx,
                                )
                                .flex_1()
                                .min_w_0(),
                            )
                            .when(self.busy_all, |row| {
                                // Mounts with each run, so the counter flickers in every time.
                                row.child(motion::flicker(
                                    div().child(EfChip::new(
                                        "opt-hero-count",
                                        format!("{completed}/{HERO_STEP_COUNT}"),
                                        ChipKind::Code,
                                    )),
                                    "opt-hero-count-in",
                                    2,
                                    0,
                                    cx,
                                ))
                            })
                            .child(
                                EfButton::new("opt-hero-all", hero_label, ButtonKind::Primary)
                                    .size(ButtonSize::Large)
                                    .icon(EndfieldIcon::Bolt)
                                    .busy(self.busy_all)
                                    .on_click(click(view, move |this, window, cx| {
                                        this.run_one_click_all(lang, window, cx);
                                    })),
                            ),
                    )
                    .child(stations)
                    .when_some(hero_t.zip(self.hero_outcome.get()), |col, (t, out)| {
                        col.child(
                            EfHazardBanner::new("opt-hero-outcome", outcome_text(out, lang))
                                .tone(if out.ok { EfTone::Ok } else { EfTone::Danger })
                                .presence(t)
                                .collapse(true),
                        )
                    }),
            )
    }

    fn render_quick_tab(
        &self,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
        hero_t: Option<f32>,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let target_pct = self.mem.map(|m| m.load_pct as f32).unwrap_or(0.0);
        let shown_pct = motion::glide("opt-mem-pct", target_pct, window, cx).clamp(0.0, 100.0);
        let pipeline = self.render_hero_pipeline(lang, view, window, cx, hero_t);

        let (pct_text, frac, mem_caption) = if let Some(ref m) = self.mem {
            (
                format!("{:.0}", shown_pct.round()),
                (shown_pct / 100.0).clamp(0.0, 1.0),
                tf_string(
                    lang,
                    format!(
                        "已用 {} · 可用 {} / 总计 {}",
                        fmt_bytes(m.used),
                        fmt_bytes(m.avail),
                        fmt_bytes(m.total)
                    ),
                    format!(
                        "USED {} · AVAIL {} / TOTAL {}",
                        fmt_bytes(m.used),
                        fmt_bytes(m.avail),
                        fmt_bytes(m.total)
                    ),
                ),
            )
        } else {
            (
                "—".to_string(),
                0.0,
                SharedString::from(if self.loading_stats {
                    tf(lang, "正在读取物理内存状态…", "READING PHYSICAL MEMORY…")
                } else {
                    "—"
                }),
            )
        };
        let commit = match self.mem.and_then(|m| m.commit_used.zip(m.commit_limit)) {
            Some((u, l)) => format!("{} / {}", fmt_bytes(u), fmt_bytes(l)),
            None => "—".to_string(),
        };

        let cur_plan = self.power_plan.as_deref().unwrap_or("—");
        // A custom or unknown plan selects no segment, so all three stay clickable.
        let plan_seg_ix = match cur_plan {
            "balanced" => 0,
            "high" => 1,
            "ultimate" => 2,
            _ => 3,
        };
        let plan_name = match cur_plan {
            "balanced" => tf(lang, "平衡 (Balanced)", "Balanced"),
            "high" => tf(lang, "高性能 (High Performance)", "High Performance"),
            "ultimate" => tf(lang, "卓越性能 (Ultimate Performance)", "Ultimate Performance"),
            "other" => tf(lang, "自定义电源方案", "Custom Scheme"),
            _ => "—",
        };
        // A pick of a segment, new or already selected, applies its plan.
        let pick_plan =
            |this: &mut Self, ix: usize, window: &mut Window, cx: &mut Context<Self>| {
                let plan = match ix {
                    0 => "balanced",
                    1 => "high",
                    _ => "ultimate",
                };
                this.set_power_plan(plan, window, cx);
            };

        let quick_cards: [(&'static str, EndfieldIcon, &'static str, &'static str, &'static str); 5] = [
            (
                "ws",
                EndfieldIcon::Memory,
                tf(lang, "释放进程空闲内存", "Free Idle Process Memory"),
                tf(
                    lang,
                    "回收后台闲置程序占用但未使用的工作集内存，立即腾出更多可用空间",
                    "Trims unused working sets of idle apps to reclaim RAM immediately",
                ),
                tf(lang, "立即释放", "FREE RAM"),
            ),
            (
                "standby",
                EndfieldIcon::Refresh,
                tf(lang, "写回并清理备用缓存", "Flush & Clear Standby Cache"),
                tf(
                    lang,
                    "先写回已修改页面再清空 Standby 列表，缓解长时间游戏后的微卡顿",
                    "Flushes modified pages then purges standby cache to smooth gaming stutter",
                ),
                tf(lang, "立即清理", "CLEAR CACHE"),
            ),
            (
                "temp",
                EndfieldIcon::Trash,
                tf(lang, "清理系统临时文件", "Clean Temp Files"),
                tf(
                    lang,
                    "句柄锁定安全清理用户与系统临时垃圾（绝不跟随联接，自动跳过占用文件）",
                    "Race-free pinned-directory cleanup of user & Windows temp leftovers",
                ),
                tf(lang, "立即扫描清理", "CLEAN TEMP"),
            ),
            (
                "dns",
                EndfieldIcon::Network,
                tf(lang, "刷新 DNS 缓存", "Flush DNS Cache"),
                tf(
                    lang,
                    "刷新本机 DNS 地址解析缓存，改善联机匹配与网页访问速度",
                    "Refreshes local DNS resolver cache to improve online routing",
                ),
                tf(lang, "立即刷新", "FLUSH DNS"),
            ),
            (
                "reap",
                EndfieldIcon::Processes,
                tf(lang, "清理残留助手进程", "End Leftover Helper Trees"),
                tf(
                    lang,
                    "安全结束宿主已退出且满 2 分钟的孤立 MCP / Agent 助手树（保留用户服务）",
                    "Ends orphaned MCP/agent helper trees (>=2m old) while keeping user servers",
                ),
                tf(lang, "扫描清理", "REAP HELPERS"),
            ),
        ];

        // Crossing the warn / danger cell thresholds flickers the numeral once per crossing.
        let level: usize = if frac >= 0.88 {
            2
        } else if frac >= 0.75 {
            1
        } else {
            0
        };
        let numeral = EfNumeral::new(pct_text).unit("%");
        let numeral = if level > 0 {
            motion::flicker(div().child(numeral), ("opt-mem-lvl", level), 3, 0, cx)
        } else {
            numeral.into_any_element()
        };

        let memory_panel = EfPanel::new()
            .title(tf(lang, "物理内存压力与分布", "PHYSICAL MEMORY TELEMETRY"))
            .code("RAM")
            .fill()
            .child(
                h_flex()
                    .items_end()
                    .child(numeral)
                    .child(div().flex_1())
                    .child(
                        EfButton::new(
                            "opt-refresh-mem",
                            tf(lang, "刷新", "REFRESH"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .busy(self.loading_stats)
                        .on_click(click(view, |this, window, cx| {
                            this.refresh_system_stats(window, cx);
                        })),
                    ),
            )
            .child(ef_text(EfText::Caption, mem_caption, ef.ink_secondary, cx))
            .child(
                EfProgress::new("opt-mem-cells", frac, ProgressKind::Segmented(32))
                    .height(10.0)
                    .warn_at(0.75)
                    .danger_at(0.88),
            )
            .child(
                h_flex()
                    .gap(px(32.))
                    .child(div().flex_1().min_w_0().child(bytes_stat(
                        tf(lang, "待机缓存", "STANDBY"),
                        self.mem.and_then(|m| m.standby_list),
                        "opt-standby",
                    )))
                    .child(div().flex_1().min_w_0().child(bytes_stat(
                        tf(lang, "已修改", "MODIFIED"),
                        self.mem.and_then(|m| m.modified_list),
                        "opt-modified",
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(EfStat::new(tf(lang, "已提交 / 页面文件", "COMMITTED"), commit)),
                    ),
            );

        let power_panel = EfPanel::new()
            .title(tf(lang, "Windows 电源调度方案", "WINDOWS POWER PLAN"))
            .code("POWER")
            .fill()
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(ef_text(
                        EfText::LabelCjk,
                        tf(lang, "当前激活方案", "ACTIVE SCHEME"),
                        ef.ink_secondary,
                        cx,
                    ))
                    .child(ef_text(EfText::ModuleTitle, plan_name, ef.ink, cx))
                    .child(ef_text(
                        EfText::Caption,
                        tf(
                            lang,
                            "卓越性能消除处理器微休眠延迟，最适合台式机游戏场景",
                            "Ultimate Performance cuts CPU micro-sleep latency for desktop gaming",
                        ),
                        ef.ink_secondary,
                        cx,
                    )),
            )
            .child(
                EfSegmented::new(
                    "opt-pwr-seg",
                    vec![
                        tf(lang, "平衡", "Balanced").into(),
                        tf(lang, "高性能", "High Perf").into(),
                        tf(lang, "卓越性能", "Ultimate").into(),
                    ],
                    plan_seg_ix,
                )
                .on_change(change(view, pick_plan))
                .on_reselect(change(view, pick_plan)),
            );

        let cards = div().grid().grid_cols(2).gap(px(6.)).children(
            quick_cards
                .into_iter()
                .enumerate()
                .map(|(i, (key, icon, title, desc, btn_lbl))| {
                    let busy = self.card_busy.get(key).copied().unwrap_or(false);
                    EfPlate::new(format!("opt-qcard-{key}"), title)
                        .size(PlateSize::Tall)
                        .sub(desc)
                        .leading(endfield_icon(icon, 16.0, ef.plate_icon))
                        .when_some(self.card_result.get(key).cloned(), |plate, (ok, msg, seq)| {
                            plate.cluster(motion::flicker(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .max_w(px(240.))
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(6.))
                                            .bg(if ok { ef.ok } else { ef.danger }),
                                    )
                                    .child(
                                        ef_text(EfText::Caption, msg, ef.plate_ink_secondary, cx)
                                            .min_w_0()
                                            .truncate(),
                                    ),
                                format!("opt-qres-{key}-{seq}"),
                                2,
                                0,
                                cx,
                            ))
                        })
                        .cluster(
                            EfButton::new(
                                format!("opt-card-{key}"),
                                if busy { tf(lang, "执行中…", "BUSY…") } else { btn_lbl },
                                ButtonKind::Secondary,
                            )
                            .size(ButtonSize::Small)
                            .busy(busy)
                            .disabled(self.busy_all && !busy)
                            .on_click(click(view, move |this, window, cx| {
                                this.run_quick_card(key, lang, window, cx);
                            })),
                        )
                        .index(i)
                }),
        );

        v_flex()
            .w_full()
            .gap(px(16.))
            .child(pipeline)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(16.))
                    .items_stretch()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_grow(1.6)
                            .flex_shrink(1.)
                            .flex_basis(relative(0.))
                            .child(memory_panel),
                    )
                    .child(v_flex().min_w_0().flex_1().child(power_panel)),
            )
            .child(cards)
            .child(ef_text(
                EfText::Caption,
                tf(
                    lang,
                    "提示：释放内存/清理缓存会让被回收的内容在下次访问时重新加载，建议在游戏前或内存占用偏高时使用；如需后台自动守护清理，请切换至上方 [定时任务] 标签页。",
                    "Tip: Trimmed memory reloads on next access; best used before gaming or under pressure. Configure 24/7 automatic background trims in the Cron tab above.",
                ),
                ef.ink_muted,
                cx,
            ))
    }

    // =========================================================================
    // Rendering: Cron tab
    // =========================================================================

    fn render_cron_tab(
        &self,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let mut jobs = Vec::with_capacity(CRON_ORDER.len());
        let ordered = CRON_ORDER
            .iter()
            .filter_map(|&task| self.cron_jobs.iter().find(|j| j.task == task));
        for (i, job) in ordered.enumerate() {
            jobs.push(self.render_cron_job(i, job.clone(), lang, view, window, cx));
        }

        let ef = Ef::of(cx);
        let history_count = self.cron_history.len();

        let lists_panel = EfPanel::new()
            .title(tf(lang, "内存列表 (RAMMap)", "MEMORY LISTS"))
            .code("NTQSI");
        let lists_panel = match self.cron_status.as_ref().and_then(|s| s.mem) {
            Some(m) => {
                let total = m.total.max(1) as f32;
                lists_panel
                    .child(mem_list_block(
                        "cron-ml-free",
                        tf(lang, "空闲 (Free + Zero)", "Free + Zero"),
                        m.free,
                        total,
                        window,
                        cx,
                    ))
                    .child(mem_list_block(
                        "cron-ml-standby",
                        tf(lang, "待机缓存 (Standby)", "Standby (Cache)"),
                        m.standby,
                        total,
                        window,
                        cx,
                    ))
                    .child(mem_list_block(
                        "cron-ml-mod",
                        tf(lang, "已修改 (Modified)", "Modified"),
                        m.modified,
                        total,
                        window,
                        cx,
                    ))
            }
            None => lists_panel.child(ef_text(
                EfText::Caption,
                tf(
                    lang,
                    "正在读取系统内存列表（需管理员权限）…",
                    "Reading memory lists (requires Administrator)…",
                ),
                ef.ink_secondary,
                cx,
            )),
        };

        let history_panel = EfPanel::new()
            .title(tf(lang, "运行记录", "RUN HISTORY"))
            .code(history_count.to_string())
            .child(if self.cron_history.is_empty() {
                EfEmpty::new(tf(lang, "还没有运行过定时任务", "No automation runs yet"))
                    .into_any_element()
            } else {
                v_flex()
                    .children(self.cron_history.iter().enumerate().map(|(i, rec)| {
                        let meta = cron_meta(&rec.task);
                        EfDataBand::new(rec.key.clone(), tf(lang, meta.zh_title, meta.en_title))
                            .status(if rec.ok { EfTone::Ok } else { EfTone::Danger })
                            .trailing(ef_text(
                                EfText::Counter,
                                rec.time.clone(),
                                ef.on_dark_secondary,
                                cx,
                            ))
                            .secondary(rec.detail.clone())
                            .index(i)
                    }))
                    .into_any_element()
            });

        h_flex()
            .w_full()
            .gap(px(16.))
            .items_start()
            .child(
                v_flex()
                    .flex_grow(1.6)
                    .flex_shrink(1.)
                    .flex_basis(relative(0.))
                    .min_w_0()
                    .gap(px(6.))
                    .child(EfHazardBanner::new(
                        "cron-info",
                        tf(
                            lang,
                            "后台守护常驻（关闭主窗口至托盘同样生效）· 游戏运行时默认暂停内存操作以防卡顿",
                            "24/7 resident background scheduler (runs even when closed to tray) · pauses memory jobs during active games by default",
                        ),
                    ))
                    .children(jobs),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(12.))
                    .child(lists_panel)
                    .child(history_panel),
            )
    }

    fn render_cron_job(
        &self,
        i: usize,
        job: AutomationJobCfg,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let meta = cron_meta(&job.task);
        let drawer_id = format!("cron-drawer-{}", job.id);
        let t = motion::expand(drawer_id.clone(), job.enabled, 1.0, window, cx);
        let drawer = (job.enabled || t > 0.0).then(|| {
            let content = self.render_cron_drawer(&job, &meta, lang, view, window, cx);
            expand_drawer(&drawer_id, content, t, window, cx)
        });

        let ef = Ef::of(cx);
        let is_running_now = self.cron_busy_job.as_deref() == Some(job.id.as_str());
        let id_run = job.id.clone();
        let id_toggle = job.id.clone();
        let plate = EfPlate::new(format!("cron-job-{}", job.id), tf(lang, meta.zh_title, meta.en_title))
            .size(PlateSize::Tall)
            .sub(tf(lang, meta.zh_desc, meta.en_desc))
            .leading(endfield_icon(meta.icon, 16.0, ef.plate_icon))
            .cluster(
                EfButton::new(
                    format!("cron-run-{}", job.id),
                    tf(lang, "立即运行", "RUN NOW"),
                    ButtonKind::Secondary,
                )
                .size(ButtonSize::Small)
                .busy(is_running_now)
                .disabled(self.cron_busy_job.is_some() && !is_running_now)
                .on_click(click(view, move |this, window, cx| {
                    this.trigger_cron_now(id_run.clone(), window, cx);
                })),
            )
            .cluster(
                EfToggle::new(format!("cron-en-{}", job.id), job.enabled).on_change(change(
                    view,
                    move |this, enabled: bool, window, cx| {
                        this.patch_cron_job(&id_toggle, |j| j.enabled = enabled, window, cx);
                    },
                )),
            )
            .index(i);

        v_flex().child(plate).children(drawer)
    }

    fn render_cron_drawer(
        &self,
        job: &AutomationJobCfg,
        meta: &CronTaskMeta,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let ef = Ef::of(cx);
        let is_standby = job.task == "purge_standby";
        let is_leak = job.task == "leak_alert";
        let status = self.cron_status.as_ref();
        let elapsed = self.cron_polled_at.elapsed().as_secs();
        let next_rem = status
            .and_then(|s| s.next.get(&job.id).copied())
            .map(|sec| sec.saturating_sub(elapsed));
        let last_run = self.cron_last.get(&job.id).cloned();
        let live = status.and_then(|s| s.mem);

        let body = v_flex().bg(ef.surface_alt).p(px(12.)).gap(px(10.));
        let body = if is_standby {
            let id = job.id.clone();
            let trigger = h_flex()
                .items_center()
                .gap(px(8.))
                .child(ef_text(
                    EfText::LabelCjk,
                    tf(lang, "触发方式", "TRIGGER"),
                    ef.ink_secondary,
                    cx,
                ))
                .child(
                    EfSegmented::new(
                        "cron-standby-mode",
                        vec![
                            tf(lang, "条件触发 (ISLC)", "When Low (ISLC)").into(),
                            tf(lang, "固定间隔", "Interval").into(),
                        ],
                        if job.cond { 0 } else { 1 },
                    )
                    .on_change(change(view, move |this, ix: usize, window, cx| {
                        this.patch_cron_job(&id, |j| j.cond = ix == 0, window, cx);
                    })),
                );
            // The settings swap with the trigger: thresholds on the left segment, intervals on the right.
            let mode = motion::swap(
                format!("cron-mode-{}", job.id),
                u64::from(!job.cond),
                if job.cond { SwapDir::Back } else { SwapDir::Forward },
                |k, _, cx| {
                    Some(if k == 0 {
                        self.render_mb_pickers(job, live, lang, view, cx)
                    } else {
                        self.render_intervals(job, meta, lang, view, cx)
                    })
                },
                window,
                cx,
            );
            body.child(trigger).child(mode)
        } else {
            body.child(self.render_intervals(job, meta, lang, view, cx))
        };

        body.child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .when(!is_leak, |row| {
                    let id = job.id.clone();
                    row.child(
                        EfToggle::new(format!("cron-skip-{}", job.id), job.skip_in_game).on_change(
                            change(view, move |this, on: bool, window, cx| {
                                this.patch_cron_job(&id, |j| j.skip_in_game = on, window, cx);
                            }),
                        ),
                    )
                    .child(ef_text(
                        EfText::Caption,
                        tf(lang, "游戏运行时暂停（防止帧率卡顿）", "Pause while a game runs"),
                        ef.ink_body,
                        cx,
                    ))
                })
                .child(div().flex_1())
                .when_some(next_rem, |row, secs| {
                    row.child(EfReadout::new(tf_string(
                        lang,
                        format!("下次 {}", fmt_countdown(secs)),
                        format!("Next {}", fmt_countdown(secs)),
                    )))
                }),
        )
        .when_some(last_run, |body, (ok, line)| {
            body.child(ef_text(
                EfText::Counter,
                line,
                if ok { ef.ink_secondary } else { ef.danger },
                cx,
            ))
        })
    }

    /// Interval-mode settings: the interval tabs (no tab active when the stored interval is not a
    /// preset) and the minimum-interval note.
    fn render_intervals(
        &self,
        job: &AutomationJobCfg,
        meta: &CronTaskMeta,
        lang: Lang,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let id = job.id.clone();
        let selected = CRON_INTERVALS
            .iter()
            .position(|&(secs, _, _)| secs == job.every_secs);
        let intervals = CRON_INTERVALS
            .iter()
            .map(|&(secs, zh, en)| EfTab::new(tf(lang, zh, en)).disabled(secs < meta.min_secs))
            .collect();
        let tabs = EfTabs::new(
            format!("cron-iv-{}", job.id),
            TabsKind::Capsule,
            intervals,
            selected.unwrap_or(0),
        )
        .on_select(change(view, move |this, ix: usize, window, cx| {
            if let Some(&(secs, _, _)) = CRON_INTERVALS.get(ix) {
                this.patch_cron_job(&id, |j| j.every_secs = secs, window, cx);
            }
        }));
        v_flex()
            .gap(px(6.))
            .child(if selected.is_some() { tabs } else { tabs.none_selected() })
            .child(ef_text(
                EfText::Caption,
                tf_string(
                    lang,
                    format!(
                        "最短 {}：{}",
                        fmt_span(meta.min_secs, lang),
                        meta.zh_min_why
                    ),
                    format!(
                        "Min {}: {}",
                        fmt_span(meta.min_secs, lang),
                        meta.en_min_why
                    ),
                ),
                ef.ink_muted,
                cx,
            ))
            .into_any_element()
    }

    /// Condition-mode settings of the standby job: the free and standby thresholds.
    fn render_mb_pickers(
        &self,
        job: &AutomationJobCfg,
        live: Option<MemLists>,
        lang: Lang,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        v_flex()
            .gap(px(10.))
            .child(self.render_mb_picker(MbField::Free, job, live.map(|m| m.free), lang, view, cx))
            .child(self.render_mb_picker(
                MbField::Standby,
                job,
                live.map(|m| m.standby),
                lang,
                view,
                cx,
            ))
            .into_any_element()
    }

    fn render_mb_picker(
        &self,
        field: MbField,
        job: &AutomationJobCfg,
        live: Option<u64>,
        lang: Lang,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> Div {
        let ef = Ef::of(cx);
        let cur = field.get(job);
        let (min, max) = field.bounds();
        let prefix = field.id();
        let on_pick = |next: u64| {
            let id = job.id.clone();
            click(view, move |this, window, cx| {
                this.patch_cron_job(&id, |j| field.set(j, next), window, cx);
            })
        };

        v_flex()
            .gap(px(6.))
            .child(ef_text(EfText::Caption, field.label(cur, live, lang), ef.ink_body, cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        EfButton::new(
                            format!("{prefix}-dec"),
                            format!("-{MB_STEP}"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .disabled(cur <= min)
                        .on_click(on_pick(field.stepped(cur, false))),
                    )
                    .children(field.presets().iter().map(|&val| {
                        EfChip::new(format!("{prefix}-p-{val}"), mb_label(val), ChipKind::Filter)
                            .selected(cur == val)
                            .on_click(on_pick(val))
                    }))
                    .child(
                        EfButton::new(
                            format!("{prefix}-inc"),
                            format!("+{MB_STEP}"),
                            ButtonKind::Secondary,
                        )
                        .size(ButtonSize::Small)
                        .disabled(cur >= max)
                        .on_click(on_pick(field.stepped(cur, true))),
                    ),
            )
    }

    // =========================================================================
    // Rendering: Leaks tab
    // =========================================================================

    fn render_leaks_tab(
        &self,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let rep = self.leak_report.as_ref();
        let observed = rep.map_or_else(
            || SharedString::from("—"),
            |r| {
                tf_string(
                    lang,
                    format!("已观察 {} 分钟", r.minutes),
                    format!("{} MIN OBSERVED", r.minutes),
                )
            },
        );

        let header = EfPanel::new()
            .title(tf(lang, "进程与内核内存泄漏监测", "MEMORY-LEAK WATCHER"))
            .code(observed)
            .child(
                h_flex()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        ef_text(
                            EfText::Caption,
                            tf(
                                lang,
                                "释放内存不能修复泄漏：泄漏程序会把内存挤进页面文件并继续增长。这里每分钟采样所有进程的私有内存与内核池，持续单调增长才会判为疑似泄漏；重启该进程才能真正归还内存。",
                                "Trimming RAM cannot fix a leak: leaking apps just spill into the pagefile and keep growing. This tracks per-process private bytes and kernel pools every minute; restart a leaking process to truly reclaim its memory.",
                            ),
                            ef.ink_secondary,
                            cx,
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(
                        EfButton::new("leak-refresh", tf(lang, "刷新", "REFRESH"), ButtonKind::Secondary)
                            .size(ButtonSize::Small)
                            .busy(self.leak_loading)
                            .on_click(click(view, |this, window, cx| {
                                this.start_leak_polling(window, cx);
                            })),
                    ),
            )
            .when_some(self.leak_action_msg.clone(), |panel, (is_err, msg)| {
                panel.child(
                    EfHazardBanner::new(("leak-action-msg", self.leak_msg_seq), msg)
                        .tone(if is_err { EfTone::Danger } else { EfTone::Ok }),
                )
            });

        // The loading note hands over to the report when the first report arrives.
        let body = motion::swap(
            "leak-body",
            u64::from(rep.is_some()),
            SwapDir::None,
            |k, window, cx| {
                if k == 0 {
                    Some(self.render_leak_loading(lang, cx))
                } else {
                    rep.map(|r| self.render_leak_report(r, lang, view, window, cx))
                }
            },
            window,
            cx,
        );

        v_flex().w_full().gap(px(12.)).child(header).child(body)
    }

    fn render_leak_loading(&self, lang: Lang, cx: &App) -> AnyElement {
        let ef = Ef::of(cx);
        v_flex()
            .gap(px(8.))
            .when(self.leak_loading, |loading| {
                loading.child(EfProgress::new("leak-loading", 0.0, ProgressKind::Indeterminate))
            })
            .child(ef_text(
                EfText::Caption,
                tf(lang, "正在读取内存泄漏基线…", "Loading memory-leak report…"),
                ef.ink_secondary,
                cx,
            ))
            .into_any_element()
    }

    fn render_leak_report(
        &self,
        r: &LeakReport,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let empty_title = if r.minutes < r.needed_minutes {
            tf_string(
                lang,
                format!("正在建立基线（{}/{} 分钟）", r.minutes, r.needed_minutes),
                format!("Building baseline ({}/{} min)", r.minutes, r.needed_minutes),
            )
        } else {
            SharedString::from(tf(lang, "未发现持续内存泄漏", "No memory leaks detected"))
        };
        // The empty note and the suspect rows swap when the first suspect appears or the last goes.
        let suspects_body = motion::swap(
            "leak-suspects",
            u64::from(r.suspects.is_empty()),
            SwapDir::None,
            |k, window, cx| {
                Some(if k == 1 {
                    EfEmpty::new(empty_title.clone())
                        .desc(tf(
                            lang,
                            "至少 15 分钟内增长 ≥300 MB、斜率 ≥4 MB/min 且持续单调上升的进程才会出现在这里。",
                            "Processes growing >=300 MB at >=4 MB/min steadily for >=15 minutes appear here.",
                        ))
                        .into_any_element()
                } else {
                    self.render_leak_rows(&r.suspects, true, lang, view, window, cx)
                })
            },
            window,
            cx,
        );
        let suspects = EfPanel::new()
            .title(tf(lang, "疑似泄漏进程", "SUSPECTED LEAKS"))
            .code("SUSPECT")
            .child(suspects_body);
        let watch = (!r.growers.is_empty()).then(|| {
            let rows = self.render_leak_rows(&r.growers, false, lang, view, window, cx);
            motion::enter(
                div().child(
                    EfPanel::new()
                        .title(tf(lang, "持续增长中（尚未达到泄漏标准）", "GROWING (WATCHLIST)"))
                        .code("WATCH")
                        .child(rows),
                ),
                "leak-watch-in",
                (0.0, motion::ENTER_RISE),
                0,
                cx,
            )
        });
        let kernel_warn_t = r.kernel.as_ref().and_then(|k| {
            motion::leaving(
                "leak-kernel-warn-presence",
                k.leak,
                motion::dur::LEAVE,
                window,
                cx,
            )
        });

        v_flex()
            .gap(px(12.))
            .child(suspects)
            .children(watch)
            .when_some(r.kernel.as_ref(), |col, k| {
                let non_paged = bytes_stat(
                    tf(lang, "非分页池 (Non-Paged)", "NON-PAGED POOL"),
                    Some(k.nonpaged),
                    "leak-k-nonpaged",
                )
                .tone(if k.leak { EfTone::Danger } else { EfTone::Neutral });
                // Turning to Danger flickers the stat once.
                let non_paged = if k.leak {
                    motion::flicker(div().child(non_paged), "leak-k-nonpaged-warn", 3, 0, cx)
                } else {
                    non_paged.into_any_element()
                };
                col.child(
                    EfPanel::new()
                        .title(tf(lang, "Windows 内核内存池", "KERNEL MEMORY POOLS"))
                        .code("KERNEL")
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(32.))
                                .child(stat_col(
                                    non_paged,
                                    format!("{:+.2} MB/min", k.nonpaged_slope_mb_per_min),
                                    cx,
                                ))
                                .child(stat_col(
                                    bytes_stat(
                                        tf(lang, "分页池 (Paged)", "PAGED POOL"),
                                        Some(k.paged),
                                        "leak-k-paged",
                                    ),
                                    format!("{:+.2} MB/min", k.paged_slope_mb_per_min),
                                    cx,
                                ))
                                .child(stat_col(
                                    bytes_stat(
                                        tf(lang, "系统提交量 (Committed)", "COMMITTED"),
                                        Some(k.commit),
                                        "leak-k-commit",
                                    ),
                                    format!("/ {}", fmt_bytes(k.commit_limit)),
                                    cx,
                                )),
                        )
                        .when_some(kernel_warn_t, |panel, t| {
                            panel.child(
                                EfHazardBanner::new(
                                    "leak-kernel-warn",
                                    tf(
                                        lang,
                                        "警告：非分页池体积偏大且持续上升，通常是内核驱动泄漏（常见于网卡、杀毒或外设驱动）。建议更新或卸载近期安装的驱动，并重启系统回收内核池。",
                                        "Warning: Non-paged pool is large and climbing — usually a kernel driver leak (NIC/AV/peripheral). Update or remove recent drivers and reboot to reclaim.",
                                    ),
                                )
                                .tone(EfTone::Danger)
                                .presence(t)
                                .collapse(true),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    /// Suspect or grower rows; byte counters and the slope glide per process.
    fn render_leak_rows(
        &self,
        rows: &[LeakSuspect],
        is_suspect: bool,
        lang: Lang,
        view: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let ef = Ef::of(cx);
        let kind = if is_suspect { "sus" } else { "grow" };
        let mut list = v_flex();
        for (i, s) in rows.iter().enumerate() {
            let pid = s.pid;
            let id = format!("leak-{kind}-{pid}");
            let growth = glide_bytes(&format!("{id}-growth"), s.growth_bytes, window, cx);
            let private = glide_bytes(&format!("{id}-private"), s.private_bytes, window, cx);
            let slope = motion::glide(format!("{id}-slope"), s.slope_mb_per_min as f32, window, cx);
            let trend = self.leak_trends.get(&(is_suspect, pid)).cloned().unwrap_or_default();
            let restart_busy = self.leak_busy == Some((pid, true));
            let end_busy = self.leak_busy == Some((pid, false));
            let name_restart = s.name.clone();
            let name_end = s.name.clone();
            list = list.child(
                EfDataBand::new(id, s.name.clone())
                    .status(if is_suspect { EfTone::Danger } else { EfTone::Notice })
                    .secondary(tf_string(
                        lang,
                        format!("PID {} · 已观察 {} 分钟", s.pid, s.minutes),
                        format!("PID {} · {} min observed", s.pid, s.minutes),
                    ))
                    .spark(EfSparkline::new(format!("leak-spark-{kind}-{pid}"), trend, EfHue::Vram))
                    .value(format!("+{growth}"))
                    .trailing(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(ef_text(EfText::Counter, private, ef.on_dark_secondary, cx))
                            .child(ef_text(
                                EfText::Counter,
                                format!("{slope:.1} MB/min"),
                                ef.on_dark_secondary,
                                cx,
                            ))
                            .child(
                                EfButton::new(
                                    format!("leak-rst-{pid}"),
                                    tf(lang, "重启", "RESTART"),
                                    ButtonKind::Secondary,
                                )
                                .size(ButtonSize::Small)
                                .busy(restart_busy)
                                .disabled(self.leak_busy.is_some() && !restart_busy)
                                .on_click(click(view, move |this, _, cx| {
                                    this.pending_confirm.set(Some(PendingConfirm::RestartLeakProc {
                                        pid,
                                        name: name_restart.clone(),
                                    }));
                                    cx.notify();
                                })),
                            )
                            .child(
                                EfButton::new(
                                    format!("leak-end-{pid}"),
                                    tf(lang, "结束", "END"),
                                    ButtonKind::Danger,
                                )
                                .size(ButtonSize::Small)
                                .busy(end_busy)
                                .disabled(self.leak_busy.is_some() && !end_busy)
                                .on_click(click(view, move |this, _, cx| {
                                    this.pending_confirm.set(Some(PendingConfirm::EndLeakProc {
                                        pid,
                                        name: name_end.clone(),
                                    }));
                                    cx.notify();
                                })),
                            ),
                    )
                    .index(i),
            );
        }
        list.into_any_element()
    }

    // =========================================================================
    // Rendering: Deep tab
    // =========================================================================

    /// `banner_t`: the presence of the banner `tweak-banner`.
    fn render_deep_tab(
        &self,
        lang: Lang,
        view: &WeakEntity<Self>,
        cx: &App,
        banner_t: Option<f32>,
    ) -> impl IntoElement {
        let ef = Ef::of(cx);
        let total_tweaks = ALL_TWEAKS.len();
        let applied_count = ALL_TWEAKS
            .iter()
            .filter(|t| self.tweaks_state.applied.get(t.id).copied().unwrap_or(false))
            .count();
        let tweak_busy = self.tweak_busy.is_some();
        let perf_rows = self.tweak_rows(TweakZone::Performance, lang, view);
        let sys_rows = self.tweak_rows(TweakZone::System, lang, view);
        let sec_rows = self.tweak_rows(TweakZone::Security, lang, view);

        let safety_bar = EfPanel::new().child(
            h_flex()
                .items_center()
                .gap(px(8.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(ef_text(
                            EfText::Section,
                            tf_string(
                                lang,
                                format!("可逆系统深度调优 · 当前已启用 {applied_count}/{total_tweaks} 项"),
                                format!("REVERSIBLE SYSTEM TWEAKS · {applied_count}/{total_tweaks} ACTIVE"),
                            ),
                            ef.ink,
                            cx,
                        ))
                        .child(ef_text(
                            EfText::Caption,
                            tf(
                                lang,
                                "每次修改前自动备份原始注册表与服务快照，原生 Win32 写入，关闭开关即可无损还原",
                                "Automatically captures pre-apply registry/service snapshots; native Win32 writes, one-click restore",
                            ),
                            ef.ink_secondary,
                            cx,
                        )),
                )
                .child(
                    EfButton::new(
                        "tweak-restore-point",
                        if self.restore_busy {
                            tf(lang, "正在创建还原点…", "CREATING…")
                        } else {
                            tf(lang, "创建系统还原点", "CREATE RESTORE POINT")
                        },
                        ButtonKind::Secondary,
                    )
                    .size(ButtonSize::Small)
                    .busy(self.restore_busy)
                    .disabled(!self.restore_busy && tweak_busy)
                    .on_click(click(view, move |this, window, cx| {
                        this.create_restore_point(lang, window, cx);
                    })),
                )
                .child(
                    EfButton::new(
                        "tweak-revert-all",
                        if self.revert_all_busy {
                            tf(lang, "正在还原…", "REVERTING…")
                        } else {
                            tf(lang, "全部还原默认", "REVERT ALL")
                        },
                        ButtonKind::Danger,
                    )
                    .size(ButtonSize::Small)
                    .busy(self.revert_all_busy)
                    .disabled(!self.revert_all_busy && (applied_count == 0 || tweak_busy))
                    .on_click(click(view, move |this, window, cx| {
                        this.revert_all_applied(lang, window, cx);
                    })),
                ),
        );

        v_flex()
            .w_full()
            .gap(px(12.))
            .child(safety_bar)
            .when_some(
                banner_t.zip(self.deep_banner_msg.get().cloned()),
                |col, (t, (is_err, msg))| {
                    col.child(
                        EfHazardBanner::new(("tweak-banner", self.deep_banner_seq), msg)
                            .tone(if is_err { EfTone::Danger } else { EfTone::Ok })
                            .presence(t)
                            .collapse(true),
                    )
                },
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        EfSectionTitle::new(tf(lang, "游戏与性能调优 (10 项)", "PERFORMANCE & GAMING (10)"))
                            .tag(format!("{} ITEMS", perf_rows.len()))
                            .index("01"),
                    )
                    .children(perf_rows),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        EfSectionTitle::new(tf(
                            lang,
                            "系统精简与后台降耗 (11 项)",
                            "SYSTEM OVERHEAD REDUCTION (11)",
                        ))
                        .tag(format!("{} ITEMS", sys_rows.len()))
                        .index("02"),
                    )
                    .children(sys_rows),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        EfHazardBanner::new(
                            "tweak-danger-zone",
                            tf(
                                lang,
                                "高危与安全权衡区 · SECURITY / DANGER ZONE (4 项)",
                                "SECURITY / DANGER ZONE (4 ITEMS)",
                            ),
                        )
                        .desc(tf(
                            lang,
                            "以下选项会降低 Windows 安全防护级别或暂停自动更新，仅建议在明确了解后果的专用游戏环境启用。开启前必须二次确认，关闭随时无损还原。",
                            "These tweaks weaken Windows security features or pause updates. Explicit confirmation required to enable; one-click revert anytime.",
                        ))
                        .tone(EfTone::Danger),
                    )
                    .children(sec_rows),
            )
    }

    fn tweak_rows(&self, zone: TweakZone, lang: Lang, view: &WeakEntity<Self>) -> Vec<Div> {
        ALL_TWEAKS
            .iter()
            .filter(|t| t.zone == zone)
            .enumerate()
            .map(|(i, spec)| self.render_tweak_row(i, spec, lang, view))
            .collect()
    }

    fn render_tweak_row(
        &self,
        i: usize,
        spec: &'static TweakSpec,
        lang: Lang,
        view: &WeakEntity<Self>,
    ) -> Div {
        let applied = self
            .optimistic_tweaks
            .get(spec.id)
            .copied()
            .unwrap_or_else(|| self.tweaks_state.applied.get(spec.id).copied().unwrap_or(false));
        let has_snap = self.tweaks_state.snapshots.contains_key(spec.id);
        let is_busy = self.tweak_busy.as_deref() == Some(spec.id);

        let plate = EfPlate::new(format!("tweak-{}", spec.id), tf(lang, spec.zh_title, spec.en_title))
            .sub(tf(lang, spec.zh_desc, spec.en_desc))
            .tone(if applied { EfTone::Ok } else { EfTone::Neutral })
            .when(spec.needs_reboot, |plate| {
                plate.cluster(EfChip::new(
                    format!("tweak-reboot-{}", spec.id),
                    tf(lang, "需重启", "REBOOT"),
                    ChipKind::Code,
                ))
            })
            .when(applied && has_snap, |plate| {
                plate.cluster(EfChip::new(
                    format!("tweak-snap-{}", spec.id),
                    tf(lang, "已存快照", "SNAPSHOT"),
                    ChipKind::Code,
                ))
            })
            .cluster(
                EfToggle::new(format!("tweak-sw-{}", spec.id), applied)
                    .disabled(is_busy)
                    .on_change(change(view, move |this, next: bool, window, cx| {
                        this.on_tweak_toggle_request(spec, next, lang, window, cx);
                    })),
            )
            .index(i);

        div().relative().child(plate).when(is_busy, |row| {
            row.child(
                div().absolute().left_0().right_0().bottom_0().child(
                    EfProgress::new(
                        format!("tweak-busy-{}", spec.id),
                        0.0,
                        ProgressKind::Indeterminate,
                    )
                    .height(2.0),
                ),
            )
        })
    }

    // =========================================================================
    // Rendering: confirm bar
    // =========================================================================

    /// The pending confirm bar over a scrim covering the whole view: a click outside the bar cancels.
    /// `t` is its presence, shared by the bar and its scrim; while it leaves (`shown` false) its
    /// confirm does nothing.
    fn render_confirm(
        &self,
        confirm: PendingConfirm,
        lang: Lang,
        cx: &Context<Self>,
        t: f32,
        shown: bool,
    ) -> EfScrim {
        let bar = match confirm {
            PendingConfirm::DangerTweak(spec) => EfConfirmBar::new(
                "tweak-danger-confirm",
                tf_string(
                    lang,
                    format!("确认启用高危修改：{}？", spec.zh_title),
                    format!("Confirm Security Tweak: {}?", spec.en_title),
                ),
            )
            .desc(tf(lang, spec.zh_risk, spec.en_risk))
            .confirm_label(tf(lang, "我了解风险，开启", "APPLY TWEAK"))
            .on_confirm(cx.listener(move |this, _, window, cx| {
                if !shown || !this.pending_confirm.shown() {
                    return;
                }
                this.pending_confirm.set(None);
                this.apply_tweak(spec, lang, window, cx);
            })),
            PendingConfirm::RestartLeakProc { pid, name } => EfConfirmBar::new(
                "leak-restart-confirm",
                tf_string(
                    lang,
                    format!("重启疑似泄漏进程 {name} (PID {pid})？"),
                    format!("Restart {name} (PID {pid})?"),
                ),
            )
            .desc(tf(
                lang,
                "将结束进程并以相同路径重新启动，所有泄漏的内存会立即归还。未保存的数据会丢失。",
                "Ends and relaunches the process to reclaim all leaked memory. Unsaved data will be lost.",
            ))
            .confirm_label(tf(lang, "确认重启", "RESTART"))
            .on_confirm(cx.listener(move |this, _, window, cx| {
                if !shown || !this.pending_confirm.shown() {
                    return;
                }
                this.pending_confirm.set(None);
                this.execute_leak_proc_action(pid, name.clone(), true, lang, window, cx);
            })),
            PendingConfirm::EndLeakProc { pid, name } => EfConfirmBar::new(
                "leak-end-confirm",
                tf_string(
                    lang,
                    format!("结束进程 {name} (PID {pid})？"),
                    format!("End process {name} (PID {pid})?"),
                ),
            )
            .desc(tf(
                lang,
                "立即终止该进程以回收内存，未保存的数据将丢失。",
                "Terminates the process immediately to reclaim memory. Unsaved work will be lost.",
            ))
            .confirm_label(tf(lang, "确认结束", "END PROCESS"))
            .on_confirm(cx.listener(move |this, _, window, cx| {
                if !shown || !this.pending_confirm.shown() {
                    return;
                }
                this.pending_confirm.set(None);
                this.execute_leak_proc_action(pid, name.clone(), false, lang, window, cx);
            })),
        };
        let cancel = |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.pending_confirm.set(None);
            cx.notify();
        };
        EfScrim::new("opt-confirm-scrim")
            .free()
            .presence(t)
            .on_click(cx.listener(cancel))
            .child(
                bar.danger(true)
                    .presence(t)
                    .cancel_label(tf(lang, "取消", "CANCEL"))
                    .on_cancel(cx.listener(cancel)),
            )
    }
}

/// `Context::listener` for clicks on elements built inside `motion::swap`, where only `&mut App`
/// is at hand.
fn click(
    view: &WeakEntity<ProtoOptimizeView>,
    f: impl Fn(&mut ProtoOptimizeView, &mut Window, &mut Context<ProtoOptimizeView>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| {
        view.update(cx, |this, cx| f(this, window, cx)).ok();
    }
}

/// `click` for ef handlers that pass a value by copy (`bool`, `usize`).
fn change<A: 'static>(
    view: &WeakEntity<ProtoOptimizeView>,
    f: impl Fn(&mut ProtoOptimizeView, A, &mut Window, &mut Context<ProtoOptimizeView>) + 'static,
) -> impl Fn(A, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |value, window, cx| {
        view.update(cx, |this, cx| f(this, value, window, cx)).ok();
    }
}

impl StageState {
    const fn flow(self) -> FlowState {
        match self {
            Self::Idle => FlowState::Idle,
            Self::Running => FlowState::Running,
            Self::Done => FlowState::Done,
            Self::Failed => FlowState::Failed,
        }
    }
}

/// One-click summary line shown in the outcome banner.
fn outcome_text(out: &OneClickOutcome, lang: Lang) -> SharedString {
    let freed_str = if out.freed_bytes >= 1024 * 1024 {
        fmt_bytes(out.freed_bytes)
    } else {
        tf(lang, "已很干净", "Already lean").to_string()
    };
    let files = out.temp_files;
    let temp = fmt_bytes(out.temp_bytes);
    let fail_note = if out.failed_labels.is_empty() {
        String::new()
    } else {
        tf_string(
            lang,
            format!(" · 失败：{}", out.failed_labels.join("、")),
            format!(" · Failed: {}", out.failed_labels.join(", ")),
        )
        .to_string()
    };
    tf_string(
        lang,
        format!(
            "释放内存 {freed_str} · 清理临时文件 {files} 个 ({temp}) · 游戏优化 {}{} · 电源计划 {}{fail_note}",
            if out.tweaks_enabled > 0 {
                format!("新启用 {} 项", out.tweaks_enabled)
            } else {
                "已全部启用".to_string()
            },
            if out.reaped_killed > 0 {
                format!(" · 清理 {} 个残留进程", out.reaped_killed)
            } else {
                String::new()
            },
            if out.plan_switched { "卓越性能 ✓" } else { "未切换" },
        ),
        format!(
            "Freed {freed_str} RAM · Temp {files} files ({temp}) · Tweaks {}{} · Plan {}{fail_note}",
            if out.tweaks_enabled > 0 {
                format!("+{} enabled", out.tweaks_enabled)
            } else {
                "All on".to_string()
            },
            if out.reaped_killed > 0 {
                format!(" · Reaped {} procs", out.reaped_killed)
            } else {
                String::new()
            },
            if out.plan_switched { "Ultimate ✓" } else { "Unchanged" },
        ),
    )
}

/// Rail between two pipeline stations; the yellow fill eases in only when the left step finishes.
fn stage_connector(i: usize, finished: bool, window: &mut Window, cx: &mut App) -> Div {
    let ef = Ef::of(cx);
    let fill = motion::toward(("opt-seg", i), finished, motion::dur::PAGE, window, cx);
    let arrow = ef.yellow_arrow;
    div()
        .relative()
        .flex_1()
        .min_w(px(12.))
        .h(px(2.))
        .bg(ef.ring_line)
        .child(div().absolute().left_0().top_0().h_full().w(relative(fill)).bg(ef.yellow_bar))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    if f32::from(bounds.size.width) < 28.0 {
                        return;
                    }
                    let c = bounds.center();
                    let arrow_box =
                        Bounds::new(point(c.x - px(2.5), c.y - px(4.)), size(px(5.), px(8.)));
                    if let Some(path) = shape::play_path(arrow_box) {
                        window.paint_path(path, arrow);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
}

/// Drawer body clipped to `t` of its measured height while `motion::expand` runs; auto height at rest.
fn expand_drawer(id: &str, content: Div, t: f32, window: &mut Window, cx: &mut App) -> Div {
    let measured = window.use_keyed_state(format!("{id}-h"), cx, |_, _| 0.0_f32);
    let full = *measured.read(cx);
    let probe = canvas(
        move |bounds, _, cx| {
            let height = f32::from(bounds.size.height);
            measured.update(cx, |stored, cx| {
                if (*stored - height).abs() > 0.5 {
                    *stored = height;
                    cx.notify();
                }
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0();
    div().overflow_hidden().when(t < 1.0, |clip| clip.h(px(full * t))).child(motion::enter(
        content.relative().child(probe),
        format!("{id}-in"),
        (0.0, 8.0),
        0,
        cx,
    ))
}

/// One memory-list block of the cron tab: label and size, then a segmented bar; size and fill glide.
fn mem_list_block(
    id: &'static str,
    label: &'static str,
    bytes: u64,
    total: f32,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let ef = Ef::of(cx);
    let size_text = glide_bytes(id, bytes, window, cx);
    let target = (bytes as f32 / total).clamp(0.0, 1.0);
    let frac = motion::glide(format!("{id}-frac"), target, window, cx).clamp(0.0, 1.0);
    v_flex()
        .gap(px(4.))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .child(ef_text(EfText::Caption, label, ef.ink_secondary, cx))
                .child(ef_text(EfText::Counter, size_text, ef.ink, cx)),
        )
        .child(EfProgress::new(id, frac, ProgressKind::Segmented(22)).height(8.0))
}

/// Kernel-pool stat column: the stat, then its sub line in `Caption`, `ink_secondary`.
fn stat_col(stat: impl IntoElement, sub: String, cx: &App) -> Div {
    let ef = Ef::of(cx);
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.))
        .child(stat)
        .child(ef_text(EfText::Caption, sub, ef.ink_secondary, cx))
}

/// Step of the `-` / `+` threshold buttons, in MB.
const MB_STEP: u64 = 256;

/// The two ISLC thresholds of the standby purge job.
#[derive(Clone, Copy)]
enum MbField {
    Free,
    Standby,
}

impl MbField {
    const fn id(self) -> &'static str {
        match self {
            Self::Free => "cron-free-mb",
            Self::Standby => "cron-standby-mb",
        }
    }

    const fn bounds(self) -> (u64, u64) {
        match self {
            Self::Free => (256, 16_384),
            Self::Standby => (0, 32_768),
        }
    }

    const fn presets(self) -> &'static [u64] {
        match self {
            Self::Free => FREE_MB_PRESETS,
            Self::Standby => STANDBY_MB_PRESETS,
        }
    }

    fn get(self, job: &AutomationJobCfg) -> u64 {
        match self {
            Self::Free => job.free_mb,
            Self::Standby => job.standby_mb,
        }
    }

    fn set(self, job: &mut AutomationJobCfg, mb: u64) {
        match self {
            Self::Free => job.free_mb = mb,
            Self::Standby => job.standby_mb = mb,
        }
    }

    fn stepped(self, cur: u64, up: bool) -> u64 {
        let (min, max) = self.bounds();
        if up {
            cur.saturating_add(MB_STEP).min(max)
        } else {
            cur.saturating_sub(MB_STEP).max(min)
        }
    }

    fn label(self, mb: u64, live: Option<u64>, lang: Lang) -> SharedString {
        let live = live.map(fmt_bytes);
        let zh_now = live.as_ref().map(|s| format!(" · 当前 {s}")).unwrap_or_default();
        let en_now = live.as_ref().map(|s| format!(" · now {s}")).unwrap_or_default();
        match self {
            Self::Free => tf_string(
                lang,
                format!("空闲内存低于 {mb} MB{zh_now}"),
                format!("Free below {mb} MB{en_now}"),
            ),
            Self::Standby => tf_string(
                lang,
                format!("且待机列表高于 {mb} MB{zh_now}"),
                format!("and standby above {mb} MB{en_now}"),
            ),
        }
    }
}

fn mb_label(val: u64) -> String {
    if val >= 1024 && val.is_multiple_of(1024) {
        format!("{} GB", val / 1024)
    } else {
        format!("{val} MB")
    }
}

impl Render for ProtoOptimizeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = cx.try_global::<Lang>().copied().unwrap_or_default();
        let enabled_cron = self.cron_jobs.iter().filter(|j| j.enabled).count();
        let applied_cnt = ALL_TWEAKS
            .iter()
            .filter(|t| self.tweaks_state.applied.get(t.id).copied().unwrap_or(false))
            .count();
        let leak_badge = match self.leak_report.as_ref() {
            Some(r) if !r.suspects.is_empty() => format!("!{}", r.suspects.len()),
            Some(r) => format!("{}m", r.minutes),
            None => "MON".to_string(),
        };

        let view = cx.entity().downgrade();
        let tabs = EfTabs::new(
            "opt-sub-tabs",
            TabsKind::Block,
            vec![
                EfTab::new(tf(lang, "快速优化", "QUICK OPTIMIZE")),
                EfTab::new(tf(lang, "定时任务", "CRON"))
                    .badge(format!("{enabled_cron}/{}", CRON_ORDER.len())),
                EfTab::new(tf(lang, "内存泄漏", "LEAKS")).badge(leak_badge),
                EfTab::new(tf(lang, "深度调优", "DEEP TWEAKS"))
                    .badge(format!("{applied_cnt}/{}", ALL_TWEAKS.len())),
            ],
            self.active_tab.index(),
        )
        .on_select(change(&view, |this, ix: usize, window, cx| {
            this.switch_tab(OptTab::from_index(ix), window, cx);
        }));

        let confirm_shown = self.pending_confirm.shown();
        let confirm_t = motion::leaving(
            "opt-confirm-presence",
            confirm_shown,
            motion::dur::BAND_OUT,
            window,
            cx,
        );
        if confirm_t.is_none() && !self.pending_confirm.shown() {
            self.pending_confirm.clear();
        }
        let confirm = confirm_t.zip(self.pending_confirm.get().cloned());
        let hero_t = motion::leaving(
            "opt-hero-outcome-presence",
            self.hero_outcome.shown(),
            motion::dur::LEAVE,
            window,
            cx,
        );
        if hero_t.is_none() && !self.hero_outcome.shown() {
            self.hero_outcome.clear();
        }
        let banner_t = motion::leaving(
            "tweak-banner-presence",
            self.deep_banner_msg.shown(),
            motion::dur::LEAVE,
            window,
            cx,
        );
        if banner_t.is_none() && !self.deep_banner_msg.shown() {
            self.deep_banner_msg.clear();
        }

        // Both the entering tab and the one leaving are drawn from the live state.
        let this = &*self;
        let body = motion::swap(
            "opt-tab",
            this.active_tab.index() as u64,
            this.tab_dir,
            |k, window, cx| {
                let tab = OptTab::from_index(usize::try_from(k).unwrap_or(usize::MAX));
                Some(this.render_tab(tab, lang, &view, window, cx, (hero_t, banner_t)))
            },
            window,
            cx,
        );

        div()
            .relative()
            .size_full()
            .child(
                v_flex()
                    .size_full()
                    .gap(px(12.))
                    .child(tabs)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scrollbar()
                            .child(v_flex().w_full().pb(px(16.)).child(body)),
                    ),
            )
            .when_some(confirm, |root, (t, confirm)| {
                root.child(self.render_confirm(confirm, lang, cx, t, confirm_shown))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proto_optimize_outcome_text_full_run() {
        let out = OneClickOutcome {
            ok: true,
            freed_bytes: 512 * 1024 * 1024,
            temp_files: 12,
            temp_bytes: 3 * 1024 * 1024,
            reaped_killed: 2,
            tweaks_enabled: 3,
            plan_switched: true,
            failed_labels: Vec::new(),
        };
        assert_eq!(
            outcome_text(&out, Lang::Zh).as_ref(),
            "释放内存 512 MB · 清理临时文件 12 个 (3 MB) · 游戏优化 新启用 3 项 · 清理 2 个残留进程 · 电源计划 卓越性能 ✓"
        );
        assert_eq!(
            outcome_text(&out, Lang::En).as_ref(),
            "Freed 512 MB RAM · Temp 12 files (3 MB) · Tweaks +3 enabled · Reaped 2 procs · Plan Ultimate ✓"
        );
    }

    #[test]
    fn proto_optimize_outcome_text_lean_with_failures() {
        let out = OneClickOutcome {
            ok: false,
            freed_bytes: 1000,
            temp_files: 0,
            temp_bytes: 0,
            reaped_killed: 0,
            tweaks_enabled: 0,
            plan_switched: false,
            failed_labels: vec!["清理缓存".to_string(), "刷新 DNS".to_string()],
        };
        assert_eq!(
            outcome_text(&out, Lang::Zh).as_ref(),
            "释放内存 已很干净 · 清理临时文件 0 个 (0 B) · 游戏优化 已全部启用 · 电源计划 未切换 · 失败：清理缓存、刷新 DNS"
        );
        assert_eq!(
            outcome_text(&out, Lang::En).as_ref(),
            "Freed Already lean RAM · Temp 0 files (0 B) · Tweaks All on · Plan Unchanged · Failed: 清理缓存, 刷新 DNS"
        );
    }

    #[test]
    fn proto_optimize_bytes_parts_keep_fmt_bytes_text() {
        assert_eq!(fmt_bytes(1000), "1000 B");
        assert_eq!(fmt_bytes(2048), "2 KB");
        assert_eq!(fmt_bytes(1536 * 1024 * 1024), "1.50 GB");
        assert_eq!(bytes_parts(5 * 1024 * 1024), (5.0, 0, "MB"));
        assert_eq!(bytes_parts(3 * 1024 * 1024 * 1024).2, "GB");
    }

    #[test]
    fn proto_optimize_mb_label_and_steps() {
        assert_eq!(mb_label(512), "512 MB");
        assert_eq!(mb_label(1024), "1 GB");
        assert_eq!(mb_label(1536), "1536 MB");
        assert_eq!(mb_label(10_240), "10 GB");
        assert_eq!(MbField::Free.stepped(256, false), 256);
        assert_eq!(MbField::Free.stepped(512, false), 256);
        assert_eq!(MbField::Free.stepped(16_300, true), 16_384);
        assert_eq!(MbField::Standby.stepped(100, false), 0);
        assert_eq!(MbField::Standby.stepped(32_768, true), 32_768);
    }
}
