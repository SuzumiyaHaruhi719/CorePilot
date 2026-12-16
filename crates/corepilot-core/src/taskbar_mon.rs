//! **Native Win32/GDI taskbar monitor.**
//!
//! A borderless, layered, click-through tool window docked over a free area of
//! the Windows taskbar (TrafficMonitor / LiteMonitor style) showing a compact
//! grid of system metrics: per-metric cells "CPU 26.7%" / "CPU 63.6°C", each a
//! white LABEL + a threshold-colored VALUE, two rows by default (single row when
//! `tbSingleLine`), columns flowing horizontally.
//!
//! **Why native GDI, on its own thread.** A prior attempt drew this surface in a
//! SECOND transparent WebView2 window. That window — like CorePilot's corner OSD
//! window — leaks GDI objects upstream (tauri#11525) AND, crucially, was
//! created / recycled / moved on the Tauri MAIN thread; a transparent WebView2
//! window touched on the main thread is CorePilot's known freeze class (GDI leak
//! and main-thread create-hang). This module replaces it with a pure Win32 layered
//! window that:
//!
//!   * runs on its OWN dedicated `std::thread` with its OWN message loop
//!     (`RegisterClassW` + `CreateWindowExW` + `GetMessageW`/`DispatchMessageW`),
//!   * NEVER calls any Tauri / main-thread API (no `run_on_main_thread`, no
//!     `get_webview_window`) — the main thread never touches this window,
//!   * reads CorePilot's in-process sampler snapshots DIRECTLY each tick
//!     ([`crate::sampler::metrics_snapshot`] / [`crate::sampler::sensors_snapshot`]
//!     / [`crate::gpu::gpu_oc_info_snapshot`]) — no IPC,
//!   * owner-draws via GDI with cached `HFONT`/`HBRUSH` (created once, recreated
//!     only when size/bold/bg change — never per-paint, so no GDI churn / leak),
//!   * color-keys its background ([`SetLayeredWindowAttributes`] `LWA_COLORKEY`)
//!     so it blends into the taskbar.
//!
//! The window is created hidden; each ~1 s timer tick reads [`CONFIG`] and
//! `ShowWindow(SW_SHOWNOACTIVATE)` / `SW_HIDE`s it per `enabled`, so toggling the
//! feature never creates / destroys a window (no create-hang, no GDI churn).
//!
//! **Config** is pushed from the frontend via [`tbmon_config`] (modeled on
//! `perf_recorder::perf_recorder_config`): a flat-args command that overwrites a
//! shared [`CONFIG`] static the render thread reads each tick. Threshold coloring
//! (safe / warn / crit) is computed Rust-side, a port of the frontend
//! `osdThresholds.stateOf`.
//!
//! Docking uses [`SHAppBarMessage`]`(ABM_GETTASKBARPOS)` — robust on Win11 24H2
//! where `TrayNotifyWnd` is NOT a child of `Shell_TrayWnd` (which broke the prior
//! `FindWindowEx` approach). It returns the PRIMARY taskbar's edge + rect, which
//! is exactly where we dock (the spec's "dock on the primary taskbar's monitor").

use std::collections::hash_map::DefaultHasher;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use once_cell::sync::Lazy;
use parking_lot::Mutex;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_LINING_FIGURES,
    DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, EndPaint, FillRect, GetDC, GetTextExtentPoint32W, InvalidateRect,
    MonitorFromWindow, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW,
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_BOLD,
    FW_NORMAL, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, SHQueryUserNotificationState, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP,
    ABM_GETTASKBARPOS, APPBARDATA, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumChildWindows,
    FindWindowW, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowRect, IsWindow,
    KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST,
    IDC_ARROW, LWA_COLORKEY, MSG, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY,
    WM_ENDSESSION, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Ensures the native window thread is spawned at most once.
static STARTED: AtomicBool = AtomicBool::new(false);
static TBMON_HWND: AtomicIsize = AtomicIsize::new(0);
static ENABLED_FLAG: AtomicBool = AtomicBool::new(false);
static FS_HIDDEN_FLAG: AtomicBool = AtomicBool::new(false);

/// Timer id for the ~1 s repaint / re-dock tick.
const TICK_TIMER: usize = 1;
/// Tick period (ms).
const TICK_MS: u32 = 1000;
/// Cheap tray-edge watch between ticks (only armed while visible and bar-right).
const TRAY_TIMER: usize = 2;
const TRAY_MS: u32 = 250;
/// Custom message posted when config changes so disabled windows wake cleanly.
const WM_APP_CONFIG: u32 = WM_APP + 1;
/// Custom message posted on app shutdown to destroy the taskbar monitor window cleanly.
const WM_APP_QUIT: u32 = WM_APP + 2;
/// UTF-16 class name `"TrayNotifyWnd"` for zero-allocation `EnumChildWindows` matching.
const TRAY_CLASS_U16: [u16; 13] = [
    b'T' as u16,
    b'r' as u16,
    b'a' as u16,
    b'y' as u16,
    b'N' as u16,
    b'o' as u16,
    b't' as u16,
    b'i' as u16,
    b'f' as u16,
    b'y' as u16,
    b'W' as u16,
    b'n' as u16,
    b'd' as u16,
];

/// True when the taskbar monitor is enabled and not hidden behind a fullscreen
/// game, i.e. actively consuming `corepilot-sampler` snapshots.
pub fn is_enabled() -> bool {
    ENABLED_FLAG.load(Ordering::Relaxed) && !FS_HIDDEN_FLAG.load(Ordering::Relaxed)
}

/// Request clean shutdown of the taskbar monitor window + thread.
pub fn shutdown() {
    if ENABLED_FLAG.swap(false, Ordering::Relaxed) {
        crate::sidecar::refresh_interval();
    }
    let raw = TBMON_HWND.swap(0, Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_APP_QUIT,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}
/// Consecutive ticks the raw fullscreen reading must agree before the plate's
/// hide-for-fullscreen state flips (see `RenderState::fs_hidden`).
const FS_DEBOUNCE_TICKS: u8 = 2;

/// One measured, colored value segment — UTF-16 (no trailing NUL), width,
/// field class, and cached DirectWrite layout reused directly in `WM_PAINT`.
struct Seg {
    w16: Vec<u16>,
    color: COLORREF,
    width: i32,
    class: FieldClass,
    layout: Option<IDWriteTextLayout>,
}

/// One category GROUP, OSD-plate style: category index + theme color + value segments.
struct Group {
    cat: usize,
    label_color: COLORREF,
    values: Vec<Seg>,
}

/// One drawable unit (a device label letter/name or one reading) with its
/// ABSOLUTE device-px position and cached DirectWrite layout, precomputed in
/// `tick` so `WM_PAINT` creates zero COM objects and zero heap allocations.
struct Cell {
    w16: Vec<u16>,
    color: COLORREF,
    x: i32,
    y: i32,
    /// One letter of a stacked upright device label (C / P / U), drawn in the small label font.
    small: bool,
    layout: Option<IDWriteTextLayout>,
}

/// Cached per-category static label measurements + DirectWrite layouts, rebuilt
/// only when `(size, bold, dpi, use_d2d)` changes.
#[derive(Default)]
struct CachedCatLabel {
    w16: Vec<u16>,
    w: i32,
    h: i32,
    horiz_layout: Option<IDWriteTextLayout>,
    letters: Vec<(Vec<u16>, i32, i32, Option<IDWriteTextLayout>)>,
}

const CAT_LABELS: [&str; 6] = ["FPS", "CPU", "GPU", "RAM", "DISK", "NET"];

/// OSD category index (matches osdPalette.ts order fps,cpu,gpu,mem,disk,net) →
/// the per-theme color array pushed from the frontend.
const CAT_CPU: usize = 1;
const CAT_GPU: usize = 2;

/// The kind of numeric field a value occupies, used to size its fixed field box
/// from a WORST-CASE template string (so the right-align gutter never breathes as
/// the live reading changes). `ClockPower` is shared by CPU clock and GPU power so
/// those two column-lock across rows even though their magnitudes differ.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldClass {
    /// Utilization %, e.g. `100.0%`.
    Percent,
    /// Temperature, e.g. `100.0°C`.
    Temp,
    /// CPU clock OR GPU power — the shared Block-A 3rd field, e.g. `9999MHz`/`999W`.
    ClockPower,
    /// Memory amount, e.g. `999.9 GB`.
    Mem,
    /// Net rate (normalized to MB/s), e.g. `999.9 MB/s`.
    NetRate,
    /// Anything else — sized to the live string only (no worst-case template).
    Other,
}

/// Map a metric key to its numeric field class (for worst-case field sizing).
fn field_class(key: &str) -> FieldClass {
    match key {
        "cpu.util" | "gpu.util" | "mem.util" | "gpu.fan" | "gpu.vramPct" | "disk.util" => {
            FieldClass::Percent
        }
        "cpu.temp" | "gpu.temp" => FieldClass::Temp,
        "cpu.freq" | "gpu.power" | "cpu.power" | "gpu.coreClock" | "gpu.memClock" => {
            FieldClass::ClockPower
        }
        "mem.used" | "gpu.vramUsed" => FieldClass::Mem,
        "net.up" | "net.down" | "disk.read" | "disk.write" => FieldClass::NetRate,
        _ => FieldClass::Other,
    }
}

/// Worst-case template string for a field class, measured once per tick to fix
/// that column's width so the right-anchored plate never breathes as digits change.
fn field_template(class: FieldClass) -> Option<&'static str> {
    match class {
        FieldClass::Percent => Some("100%"),
        FieldClass::Temp => Some("100\u{00B0}C"),
        FieldClass::ClockPower => Some("9999MHz"),
        FieldClass::Mem => Some("999.9 GB"),
        FieldClass::NetRate => Some("\u{25B2}999.9 MB/s"),
        FieldClass::Other => None,
    }
}

/// Map a metric key to its (category index, display label). The category label
/// is shown once per group (OSD-plate style); the index selects the theme color.
fn cat_of(key: &str) -> (usize, &'static str) {
    match key.split('.').next().unwrap_or("") {
        "fps" => (0, "FPS"),
        "cpu" => (CAT_CPU, "CPU"),
        "gpu" => (CAT_GPU, "GPU"),
        "mem" => (3, "RAM"),
        "disk" => (4, "DISK"),
        "net" => (5, "NET"),
        _ => (CAT_CPU, "CPU"),
    }
}

/// Taskbar-monitor config pushed from the frontend (the tb* OSD store fields).
/// Colors are parsed to `COLORREF` at push time (cheap per-paint reads). Defaults
/// match `store/osd.ts` TASKBAR_DEFAULTS / TBMON_DEFAULTS so the window stays
/// hidden (`enabled = false`) until the frontend pushes a config.
struct TbConfig {
    /// Master switch (`tbEnabled`). Window shows iff this is true.
    enabled: bool,
    /// false = two rows (default), true = one row.
    single_line: bool,
    /// Dock to the left or right end of the bar's free area ("left" / "right").
    bar_right: bool,
    /// Horizontal offset (logical px) nudging the plate along the bar.
    offset: i32,
    /// Custom-layout master switch (size/bold/spacing below only apply when on).
    custom_layout: bool,
    /// Cell font size (pt).
    size: i32,
    /// Bold cell text.
    bold: bool,
    /// Gap between cells / columns (px).
    item_space: i32,
    /// Gap between a cell's label and its value (px).
    inner_space: i32,
    /// Plate padding (px).
    padding: i32,
    /// Threshold value coloring (`tbColorsEnabled`). When false, all values render
    /// in the neutral label color instead of the safe/warn/crit colors.
    colors_enabled: bool,
    /// Background (color-key), label and the three value-state colors.
    bg: COLORREF,
    label: COLORREF,
    safe: COLORREF,
    warn: COLORREF,
    crit: COLORREF,
    /// Per-category OSD THEME colors (osdPalette.ts order fps,cpu,gpu,mem,disk,net),
    /// pushed from the frontend so category labels inherit the active OSD theme.
    theme: [COLORREF; 6],
    /// Load-% / temperature warn+crit thresholds (port of the frontend stateOf).
    warn_load: f64,
    crit_load: f64,
    warn_temp: f64,
    crit_temp: f64,
    /// Enabled metric keys, in pair order (e.g. cpu.util, cpu.temp, …).
    metrics: Vec<String>,
}

impl Default for TbConfig {
    fn default() -> Self {
        // Mirrors store/osd.ts TASKBAR_DEFAULTS + TBMON_DEFAULTS (disabled until
        // pushed). Colors are #RRGGBB → COLORREF (0x00BBGGRR).
        TbConfig {
            enabled: false,
            single_line: false,
            bar_right: true,
            offset: 0,
            custom_layout: true,
            size: 9,
            bold: true,
            item_space: 6,
            inner_space: 8,
            padding: 2,
            colors_enabled: false,
            bg: rgb(0x0B, 0x0F, 0x16),
            label: rgb(0x14, 0x14, 0x14),
            safe: rgb(0x00, 0x80, 0x40),
            warn: rgb(0xB5, 0x75, 0x00),
            crit: rgb(0xC0, 0x30, 0x30),
            // Neutral light-grey until the frontend pushes the real OSD theme
            // colors (it does so on mount + on every theme change).
            theme: [rgb(0xE6, 0xE6, 0xE6); 6],
            warn_load: 60.0,
            crit_load: 85.0,
            warn_temp: 50.0,
            crit_temp: 70.0,
            metrics: vec![
                "cpu.util".into(),
                "cpu.temp".into(),
                "cpu.freq".into(),
                "mem.used".into(),
                "gpu.util".into(),
                "gpu.temp".into(),
                "net.up".into(),
                "net.down".into(),
            ],
        }
    }
}

/// Pack 8-bit R/G/B into a Win32 `COLORREF` (0x00BBGGRR).
fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

/// Parse a `#RRGGBB` hex string into a `COLORREF`, returning `fallback` on any
/// parse failure (short string, bad hex, …). Tolerates a missing leading `#`.
fn parse_color(s: &str, fallback: COLORREF) -> COLORREF {
    let h = s.trim().trim_start_matches('#');
    // Validate as exactly six ASCII hex digits BEFORE slicing — a 6-BYTE non-ASCII
    // string from the free-text color input would otherwise panic on the byte
    // slices `h[0..2]` etc. (not UTF-8 char boundaries).
    if h.len() != 6 || !h.is_ascii() || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return fallback;
    }
    match u32::from_str_radix(h, 16) {
        Ok(v) => rgb(
            ((v >> 16) & 0xFF) as u8,
            ((v >> 8) & 0xFF) as u8,
            (v & 0xFF) as u8,
        ),
        Err(_) => fallback,
    }
}

/// The shared config the render thread reads each tick. Default = disabled, so
/// the window stays hidden until the frontend pushes via [`tbmon_config`].
static CONFIG: Lazy<Mutex<TbConfig>> = Lazy::new(|| Mutex::new(TbConfig::default()));

/// **Push taskbar-monitor config from the frontend.** Modeled exactly on
/// `perf_recorder::perf_recorder_config`: a flat-args command (no `AppHandle`,
/// never fails) that overwrites the shared [`CONFIG`]. The frontend calls it on
/// mount (reading the persisted store) and whenever the tb* config changes. The
/// native render thread reads `CONFIG` each ~1 s tick. Colors arrive as `#RRGGBB`
/// and are parsed to `COLORREF` here (with the default-palette fallback).
#[allow(clippy::too_many_arguments)]
pub fn tbmon_config(
    enabled: bool,
    single_line: bool,
    bar_position: String,
    offset: i32,
    custom_layout: bool,
    size: i32,
    bold: bool,
    item_space: i32,
    inner_space: i32,
    padding: i32,
    colors_enabled: bool,
    bg: String,
    label: String,
    safe: String,
    warn: String,
    crit: String,
    theme_fps: String,
    theme_cpu: String,
    theme_gpu: String,
    theme_mem: String,
    theme_disk: String,
    theme_net: String,
    warn_load: f64,
    crit_load: f64,
    warn_temp: f64,
    crit_temp: f64,
    metrics: Vec<String>,
) {
    let d = TbConfig::default();
    let mut cfg = CONFIG.lock();
    cfg.enabled = enabled;
    cfg.single_line = single_line;
    cfg.bar_right = bar_position.eq_ignore_ascii_case("right");
    // Clamp the offset to the same 0..=150 range the UI enforces so a large
    // persisted value can't overflow / wrap the device-pixel docking math below.
    cfg.offset = offset.clamp(0, 150);
    cfg.custom_layout = custom_layout;
    // Clamp the layout numbers to the same sane 0..150 range the UI enforces so a
    // bad value can't produce a giant font / negative spacing.
    cfg.size = size.clamp(4, 72);
    cfg.bold = bold;
    cfg.item_space = item_space.clamp(0, 150);
    cfg.inner_space = inner_space.clamp(0, 150);
    cfg.padding = padding.clamp(0, 150);
    cfg.colors_enabled = colors_enabled;
    cfg.bg = parse_color(&bg, d.bg);
    cfg.label = parse_color(&label, d.label);
    cfg.safe = parse_color(&safe, d.safe);
    cfg.warn = parse_color(&warn, d.warn);
    cfg.crit = parse_color(&crit, d.crit);
    cfg.theme = [
        parse_color(&theme_fps, d.theme[0]),
        parse_color(&theme_cpu, d.theme[1]),
        parse_color(&theme_gpu, d.theme[2]),
        parse_color(&theme_mem, d.theme[3]),
        parse_color(&theme_disk, d.theme[4]),
        parse_color(&theme_net, d.theme[5]),
    ];
    cfg.warn_load = warn_load;
    cfg.crit_load = crit_load;
    cfg.warn_temp = warn_temp;
    cfg.crit_temp = crit_temp;
    cfg.metrics = metrics;
    drop(cfg);

    let was_enabled = ENABLED_FLAG.swap(enabled, Ordering::Relaxed);
    if was_enabled != enabled {
        if enabled {
            crate::sampler::wake();
        }
        crate::sidecar::refresh_interval();
    }

    // Wake the taskbar thread immediately (timers are killed while disabled!).
    let raw = TBMON_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_APP_CONFIG,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// A snapshot of the small config fields the render thread needs for one tick,
/// cloned out of the lock so GDI work never holds [`CONFIG`].
struct TickCfg {
    enabled: bool,
    single_line: bool,
    bar_right: bool,
    offset: i32,
    size: i32,
    bold: bool,
    item_space: i32,
    inner_space: i32,
    padding: i32,
    colors_enabled: bool,
    bg: COLORREF,
    label: COLORREF,
    safe: COLORREF,
    warn: COLORREF,
    crit: COLORREF,
    theme: [COLORREF; 6],
    warn_load: f64,
    crit_load: f64,
    warn_temp: f64,
    crit_temp: f64,
    metrics: Vec<String>,
}

impl TickCfg {
    /// Clone the live config under the lock, applying the `custom_layout`
    /// gating the frontend uses (when off, size/bold/spacing fall back to the
    /// TBMON defaults — same gating the frontend's `tbCustomLayout` applies).
    fn read() -> TickCfg {
        let cfg = CONFIG.lock();
        let d = TbConfig::default();
        let custom = cfg.custom_layout;
        TickCfg {
            enabled: cfg.enabled,
            single_line: cfg.single_line,
            bar_right: cfg.bar_right,
            offset: cfg.offset,
            size: if custom { cfg.size } else { d.size },
            bold: if custom { cfg.bold } else { d.bold },
            item_space: if custom { cfg.item_space } else { d.item_space },
            inner_space: if custom {
                cfg.inner_space
            } else {
                d.inner_space
            },
            padding: if custom { cfg.padding } else { d.padding },
            colors_enabled: cfg.colors_enabled,
            bg: cfg.bg,
            label: cfg.label,
            safe: cfg.safe,
            warn: cfg.warn,
            crit: cfg.crit,
            theme: cfg.theme,
            warn_load: cfg.warn_load,
            crit_load: cfg.crit_load,
            warn_temp: cfg.warn_temp,
            crit_temp: cfg.crit_temp,
            metrics: cfg.metrics.clone(),
        }
    }
}

/// 0 = safe, 1 = warn, 2 = crit — a port of the frontend `osdThresholds.stateOf`
/// (crit wins, then warn, else safe; a missing/non-finite reading is safe).
fn state_of(v: Option<f64>, warn: f64, crit: f64) -> u8 {
    match v {
        Some(v) if v.is_finite() => {
            if v >= crit {
                2
            } else if v >= warn {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// Threshold kind for a metric key — `Some(true)` = temperature, `Some(false)` =
/// load, `None` = always safe (freq / byte-rates). Port of `thresholdKind`.
fn threshold_temp(key: &str) -> Option<bool> {
    if key == "cpu.temp" || key == "gpu.temp" {
        return Some(true);
    }
    if key.ends_with(".util") || key == "gpu.fan" || key == "gpu.vramPct" {
        return Some(false);
    }
    None
}

/// Format a NET byte rate in a SINGLE fixed unit (always `MB/s`, 1 decimal) so
/// up and down share one field width and align on the decimal point — instead of
/// the old per-magnitude unit (`MB/s` for up, `KB/s` for down) that produced
/// different widths → ragged columns. Sub-0.1 MB/s shows as `0.0 MB/s` (the field
/// stays uniform). Returns `None` for an unavailable value (→ no cell).
fn fmt_rate(v: Option<u64>) -> Option<String> {
    let mb = v? as f64 / (1024.0 * 1024.0);
    Some(format!("{:.1} MB/s", mb))
}

/// Port of `format.ts` `formatBytes`: largest fitting binary unit, `digits`
/// decimals. `<= 0` → "0 B".
fn fmt_bytes(bytes: f64, digits: usize) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if !bytes.is_finite() || bytes <= 0.0 {
        return "0 B".into();
    }
    let i = ((bytes.ln() / 1024_f64.ln()).floor() as usize).min(UNITS.len() - 1);
    let scaled = bytes / 1024_f64.powi(i as i32);
    format!("{:.*} {}", digits, scaled, UNITS[i])
}

/// The metric readings the cells are built from, pulled once per tick from the
/// in-process sampler / GPU snapshots (same sources as `osd.ts` / the perf
/// recorder). No IPC, no hardware re-sample.
struct Readings {
    cpu_util: Option<f64>,
    cpu_temp: Option<f64>,
    cpu_clock: Option<f64>,
    cpu_power: Option<f64>,
    mem_used: Option<u64>,
    mem_pct: Option<f64>,
    gpu_util: Option<f64>,
    gpu_temp: Option<f64>,
    gpu_power: Option<f64>,
    gpu_core_clock: Option<f64>,
    gpu_mem_clock: Option<f64>,
    gpu_fan: Option<f64>,
    gpu_vram_used: Option<u64>,
    gpu_vram_pct: Option<f64>,
    disk_util: Option<f64>,
    disk_read: Option<u64>,
    disk_write: Option<u64>,
    net_up: Option<u64>,
    net_down: Option<u64>,
}

impl Readings {
    /// `want_gpu`: a `gpu.*` metric is configured. Avoid stamping NVML demand
    /// when no GPU metric is displayed on the taskbar plate.
    fn read(want_gpu: bool) -> Readings {
        let metrics = crate::sampler::metrics_snapshot();
        let sensors = crate::sampler::sensors_snapshot();
        let gpu = if want_gpu {
            let g = crate::gpu::gpu_oc_info_snapshot();
            crate::telemetry::note_nvml_available(g.available);
            g
        } else {
            crate::gpu::GpuOcInfo::default()
        };

        let mem_pct = if metrics.mem_total > 0 {
            Some(metrics.mem_used as f64 / metrics.mem_total as f64 * 100.0)
        } else {
            None
        };
        // GPU util/temp/power: prefer NVML, else the PDH/sidecar aggregate (same
        // precedence as osd.ts).
        let gpu_util = if gpu.available {
            Some(gpu.utilization_gpu as f64)
        } else {
            sensors.gpu_pct.map(|v| v as f64)
        };
        let gpu_temp = if gpu.available {
            Some(gpu.temperature as f64)
        } else {
            sensors.gpu_temp.map(|v| v as f64)
        };
        let gpu_power = if gpu.available {
            Some(gpu.power_usage_w)
        } else {
            sensors.gpu_power.map(|v| v as f64)
        };

        // GPU clocks / fan come only from NVML (no PDH/sidecar equivalent); they're
        // available iff the NVML query succeeded. A 0 clock means "unknown" — treat
        // it as unavailable (matches osd.ts `d.gpu?.graphicsClock ? … : null`).
        let gpu_core_clock = if gpu.available && gpu.graphics_clock > 0 {
            Some(gpu.graphics_clock as f64)
        } else {
            None
        };
        let gpu_mem_clock = if gpu.available && gpu.mem_clock > 0 {
            Some(gpu.mem_clock as f64)
        } else {
            None
        };
        let gpu_fan = if gpu.available {
            Some(gpu.fan_speed_pct as f64)
        } else {
            None
        };
        // VRAM: prefer NVML's used/total, else the PDH/sidecar dedicated-VRAM figures
        // (sensors.vram_used / vram_total). pct + used require a positive total.
        let (vram_used_b, vram_total_b) = if gpu.available && gpu.mem_total_bytes > 0 {
            (Some(gpu.mem_used_bytes), Some(gpu.mem_total_bytes))
        } else {
            (sensors.vram_used, sensors.vram_total)
        };
        let gpu_vram_pct = match (vram_used_b, vram_total_b) {
            (Some(u), Some(t)) if t > 0 => Some(u as f64 / t as f64 * 100.0),
            _ => None,
        };
        let gpu_vram_used = match vram_total_b {
            Some(t) if t > 0 => vram_used_b,
            _ => None,
        };

        Readings {
            cpu_util: Some(metrics.cpu_overall as f64),
            cpu_temp: sensors.cpu_temp.map(|v| v as f64),
            cpu_clock: sensors.cpu_clock,
            cpu_power: sensors.cpu_power.map(|v| v as f64),
            mem_used: Some(metrics.mem_used),
            mem_pct,
            gpu_util,
            gpu_temp,
            gpu_power,
            gpu_core_clock,
            gpu_mem_clock,
            gpu_fan,
            gpu_vram_used,
            gpu_vram_pct,
            disk_util: sensors.disk_pct.map(|v| v as f64),
            disk_read: sensors.disk_read,
            disk_write: sensors.disk_write,
            net_up: sensors.net_up,
            net_down: sensors.net_down,
        }
    }

    /// The raw numeric reading a metric's threshold state is computed from
    /// (mirrors `osdThresholds.rawOf`). `None` for keys with no threshold kind.
    fn raw_of(&self, key: &str) -> Option<f64> {
        match key {
            "cpu.util" => self.cpu_util,
            "cpu.temp" => self.cpu_temp,
            "gpu.util" => self.gpu_util,
            "gpu.temp" => self.gpu_temp,
            "gpu.fan" => self.gpu_fan,
            "gpu.vramPct" => self.gpu_vram_pct,
            "mem.util" => self.mem_pct,
            "disk.util" => self.disk_util,
            _ => None,
        }
    }

    /// The display LABEL + VALUE for a metric key (mirrors the OSD cell labels +
    /// `osd.ts` formatters). `None` when momentarily unavailable
    /// (the cell is skipped, matching the React "—" / null handling minus the
    /// dash so the bar stays clean).
    fn cell_text(&self, key: &str) -> Option<(&'static str, String)> {
        match key {
            "cpu.util" => self.cpu_util.map(|v| ("CPU", format!("{:.0}%", v))),
            "cpu.temp" => self.cpu_temp.map(|v| ("CPU", format!("{:.0}°C", v))),
            "cpu.freq" => self.cpu_clock.map(|v| ("CCLK", format!("{:.0}MHz", v))),
            "cpu.power" => self.cpu_power.map(|v| ("CPU", format!("{:.0}W", v))),
            "mem.used" => self.mem_used.map(|v| ("RAM", fmt_bytes(v as f64, 1))),
            "mem.util" => self.mem_pct.map(|v| ("RAM", format!("{:.0}%", v))),
            "gpu.util" => self.gpu_util.map(|v| ("GPU", format!("{:.0}%", v))),
            "gpu.temp" => self.gpu_temp.map(|v| ("GPU", format!("{:.0}°C", v))),
            "gpu.power" => self.gpu_power.map(|v| ("GPU", format!("{:.0}W", v))),
            "gpu.coreClock" => self.gpu_core_clock.map(|v| ("GPU", format!("{:.0}MHz", v))),
            "gpu.memClock" => self.gpu_mem_clock.map(|v| ("GPU", format!("{:.0}MHz", v))),
            "gpu.fan" => self.gpu_fan.map(|v| ("GPU", format!("{:.0}%", v))),
            "gpu.vramPct" => self.gpu_vram_pct.map(|v| ("GPU", format!("{:.0}%", v))),
            "gpu.vramUsed" => self.gpu_vram_used.map(|v| ("GPU", fmt_bytes(v as f64, 1))),
            "disk.util" => self.disk_util.map(|v| ("DISK", format!("{:.0}%", v))),
            // Disk read/write: a small "R"/"W" mini-label drawn inline with the rate
            // (same inline-glyph pattern as net.up/down's ▲/▼ — see `tick`).
            "disk.read" => fmt_rate(self.disk_read).map(|s| ("R", s)),
            "disk.write" => fmt_rate(self.disk_write).map(|s| ("W", s)),
            "net.up" => fmt_rate(self.net_up).map(|s| ("\u{25B2}", s)),
            "net.down" => fmt_rate(self.net_down).map(|s| ("\u{25BC}", s)),
            // FPS / frame pacing is game-injected only (ETW present events); there is
            // no desktop source, so these stay valid offerable keys that render
            // nothing on the taskbar — exactly like the OSD off-game.
            "fps" | "fps.low1" | "fps.low01" | "fps.frametime" => None,
            _ => None,
        }
    }

    /// Threshold-driven value color for a metric key: non-threshold metrics
    /// always render safe; temp/load use the matching warn/crit thresholds.
    fn color_of(&self, key: &str, cfg: &TickCfg) -> COLORREF {
        // Threshold coloring disabled → render every value in the neutral label
        // color (bg / label stay as configured; only the value color is flattened).
        if !cfg.colors_enabled {
            return cfg.label;
        }
        match threshold_temp(key) {
            None => cfg.safe,
            Some(is_temp) => {
                let raw = self.raw_of(key);
                let st = if is_temp {
                    state_of(raw, cfg.warn_temp, cfg.crit_temp)
                } else {
                    state_of(raw, cfg.warn_load, cfg.crit_load)
                };
                match st {
                    2 => cfg.crit,
                    1 => cfg.warn,
                    _ => cfg.safe,
                }
            }
        }
    }
}

/// Per-thread render state: the window handle, the cached GDI objects, the last
/// config "signature" that drove them (so they're recreated only on change), and
/// the cells + grid geometry computed each tick and consumed by `WM_PAINT`.
struct RenderState {
    hwnd: HWND,
    font: HFONT,
    /// Small bold font for the stacked upright device-label letters on the GDI path.
    font_v: HFONT,
    bg_brush: HBRUSH,
    font_key: (i32, bool, u32),
    brush_key: COLORREF,
    cfg: TickCfg,
    /// Laid-out plate consumed by `WM_PAINT`: every label letter and value with
    /// absolute device-px `(x, y)` coordinates.
    cells_layout: Vec<Cell>,
    row_h: i32,
    visible: bool,
    last_digest: u64,
    last_bounds: (i32, i32, i32, i32),
    last_good: Option<(i32, i32, i32, i32)>,
    tray_hwnd: HWND,
    last_tray_left: Option<i32>,
    fs_hidden: bool,
    fs_streak: u8,
    tick_armed: bool,
    tray_armed: bool,
    buf_dc: HDC,
    buf_bmp: HBITMAP,
    /// Original 1×1 stock bitmap returned by the first `SelectObject(buf_dc, ..)`,
    /// restored before deleting `buf_bmp` so Win32 never rejects `DeleteObject`.
    orig_bmp: HGDIOBJ,
    buf_size: (i32, i32),

    use_d2d: bool,
    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    dc_target: Option<ID2D1DCRenderTarget>,
    text_format: Option<IDWriteTextFormat>,
    /// Small bold format for the stacked device-label letters.
    label_format: Option<IDWriteTextFormat>,
    fmt_key: (i32, bool, u32),
    d2d_brush: Option<ID2D1SolidColorBrush>,
    d2d_typography: Option<IDWriteTypography>,
    /// Cached worst-case template widths + category label layouts, keyed by
    /// `(size, bold, dpi, use_d2d)` so static text is never re-measured each tick.
    static_metrics_key: (i32, bool, u32, bool),
    template_widths: [i32; 6],
    cat_labels: [CachedCatLabel; 6],
}

impl Drop for RenderState {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
                self.font = HFONT::default();
            }
            if !self.font_v.is_invalid() {
                let _ = DeleteObject(self.font_v.into());
                self.font_v = HFONT::default();
            }
            if !self.bg_brush.is_invalid() {
                let _ = DeleteObject(self.bg_brush.into());
                self.bg_brush = HBRUSH::default();
            }
            if !self.buf_dc.is_invalid() && !self.orig_bmp.is_invalid() {
                SelectObject(self.buf_dc, self.orig_bmp);
                self.orig_bmp = HGDIOBJ::default();
            }
            if !self.buf_bmp.is_invalid() {
                let _ = DeleteObject(self.buf_bmp.into());
                self.buf_bmp = HBITMAP::default();
            }
            if !self.buf_dc.is_invalid() {
                let _ = DeleteDC(self.buf_dc);
                self.buf_dc = HDC::default();
            }
        }
    }
}

// SAFETY: the RenderState lives ONLY on the render thread (created in `start`'s
// closure, passed by raw pointer through the window's wndproc which runs on the
// same thread via `DispatchMessageW`). It is never shared across threads.
thread_local! {
    static RENDER: std::cell::RefCell<Option<RenderState>> = const { std::cell::RefCell::new(None) };
}

/// UTF-16, NUL-terminated, for the Win32 wide-string text APIs.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Effective DPI for `hwnd` via `GetDpiForWindow` (the per-monitor DPI of the
/// monitor this window is on — re-read each tick so a DPI change rescales the
/// font + offset). Falls back to 96 when the call returns 0.
unsafe fn dpi_of(hwnd: HWND) -> u32 {
    let dpi = GetDpiForWindow(hwnd);
    if dpi == 0 {
        96
    } else {
        dpi
    }
}

/// Measure a string in `hdc` (font already selected). Returns (w, h) device px.
unsafe fn measure(hdc: HDC, s: &str) -> (i32, i32) {
    let w = wide(s);
    // GetTextExtentPoint32W counts code units excluding the trailing NUL.
    let mut size = windows::Win32::Foundation::SIZE::default();
    let _ = GetTextExtentPoint32W(hdc, &w[..w.len() - 1], &mut size);
    (size.cx, size.cy)
}

/// Device-label letters are set smaller than the readings so three stacked
/// letters fit comfortably beside two value rows.
fn label_pt(size_pt: i32) -> f32 {
    (size_pt as f32 * 0.74).max(6.5)
}

unsafe fn rebuild_font(rs: &mut RenderState, size_pt: i32, bold: bool, dpi: u32) {
    if !rs.font.is_invalid() {
        let _ = DeleteObject(rs.font.into());
    }
    if !rs.font_v.is_invalid() {
        let _ = DeleteObject(rs.font_v.into());
    }
    let label_h = -((label_pt(size_pt) * dpi as f32 / 72.0).round() as i32);
    let face_v = wide("Segoe UI Variable Display");
    rs.font_v = CreateFontW(
        label_h,
        0,
        0,
        0,
        FW_BOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        ANTIALIASED_QUALITY,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR(face_v.as_ptr()),
    );
    let height = -((size_pt * dpi as i32 + 36) / 72);
    let weight = if bold { FW_BOLD.0 } else { FW_NORMAL.0 } as i32;
    let face = wide("Segoe UI Variable Text");
    rs.font = CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        ANTIALIASED_QUALITY,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR(face.as_ptr()),
    );
    rs.font_key = (size_pt, bold, dpi);
}

/// (Re)build the cached background brush + re-set the color-key for `bg`. Deletes
/// the previous brush.
unsafe fn rebuild_brush(rs: &mut RenderState, bg: COLORREF) {
    if !rs.bg_brush.is_invalid() {
        let _ = DeleteObject(rs.bg_brush.into());
    }
    rs.bg_brush = CreateSolidBrush(bg);
    rs.brush_key = bg;
    // Color-key transparency: the bg color becomes fully transparent so the plate
    // blends into the taskbar (only the text shows). Re-set whenever bg changes.
    let _ = SetLayeredWindowAttributes(rs.hwnd, bg, 0, LWA_COLORKEY);
}

/// Convert a Win32 `COLORREF` (0x00BBGGRR) into a D2D `D2D1_COLOR_F` (opaque).
fn colorref_to_d2d(c: COLORREF) -> D2D1_COLOR_F {
    let v = c.0;
    D2D1_COLOR_F {
        r: (v & 0xFF) as f32 / 255.0,
        g: ((v >> 8) & 0xFF) as f32 / 255.0,
        b: ((v >> 16) & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

/// Create the D2D factory, DWrite factory, DC render target and solid brush ONCE.
/// Any failure leaves `use_d2d = false` (the GDI fallback then runs) and NEVER
/// panics — every COM Result is matched. Idempotent: returns early if already set.
unsafe fn init_d2d(rs: &mut RenderState) {
    if rs.d2d_factory.is_some()
        && rs.dwrite_factory.is_some()
        && rs.dc_target.is_some()
        && rs.d2d_brush.is_some()
    {
        return;
    }
    if rs.d2d_factory.is_none() {
        match D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
            Ok(f) => rs.d2d_factory = Some(f),
            Err(e) => {
                tracing::warn!("taskbar monitor: D2D1CreateFactory failed: {e}");
                rs.use_d2d = false;
                return;
            }
        }
    }
    if rs.dwrite_factory.is_none() {
        match DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) {
            Ok(f) => rs.dwrite_factory = Some(f),
            Err(e) => {
                tracing::warn!("taskbar monitor: DWriteCreateFactory failed: {e}");
                rs.use_d2d = false;
                return;
            }
        }
    }
    let Some(factory) = rs.d2d_factory.as_ref() else {
        rs.use_d2d = false;
        return;
    };
    let Some(dwrite) = rs.dwrite_factory.as_ref() else {
        rs.use_d2d = false;
        return;
    };
    // DC render target: B8G8R8A8 / ALPHA_IGNORE, 96 dpi (1 DIP = 1 px) so all the
    // device-px layout math is unchanged.
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let target = match factory.CreateDCRenderTarget(&props) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("taskbar monitor: CreateDCRenderTarget failed: {e}");
            rs.use_d2d = false;
            return;
        }
    };
    // White brush; color is re-set per segment in paint.
    let brush = match target.CreateSolidColorBrush(
        &D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        None,
    ) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("taskbar monitor: CreateSolidColorBrush failed: {e}");
            rs.use_d2d = false;
            return;
        }
    };
    target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

    // Typography: tabular figures (uniform digit advance) + lining figures.
    if rs.d2d_typography.is_none() {
        let typo: IDWriteTypography = match dwrite.CreateTypography() {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("taskbar monitor: CreateTypography failed: {e}");
                rs.use_d2d = false;
                return;
            }
        };
        if typo
            .AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })
            .is_err()
            || typo
                .AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_LINING_FIGURES,
                    parameter: 1,
                })
                .is_err()
        {
            tracing::warn!("taskbar monitor: AddFontFeature failed");
            rs.use_d2d = false;
            return;
        }
        rs.d2d_typography = Some(typo);
    }

    rs.dc_target = Some(target);
    rs.d2d_brush = Some(brush);
    rs.use_d2d = true;
}

unsafe fn layout_seg(rs: &RenderState, text: &[u16]) -> Option<IDWriteTextLayout> {
    layout_with(rs, rs.text_format.as_ref()?, text)
}

unsafe fn layout_with(
    rs: &RenderState,
    fmt: &IDWriteTextFormat,
    text: &[u16],
) -> Option<IDWriteTextLayout> {
    let dwrite = rs.dwrite_factory.as_ref()?;
    let layout = dwrite
        .CreateTextLayout(text, fmt, f32::MAX, f32::MAX)
        .ok()?;
    if let Some(typo) = rs.d2d_typography.as_ref() {
        let range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: text.len() as u32,
        };
        let _ = layout.SetTypography(typo, range);
    }
    Some(layout)
}

unsafe fn rebuild_text_format(rs: &mut RenderState, size_pt: i32, bold: bool, dpi: u32) -> bool {
    let Some(dwrite) = rs.dwrite_factory.as_ref() else {
        return false;
    };
    let weight = if bold {
        DWRITE_FONT_WEIGHT_BOLD
    } else {
        DWRITE_FONT_WEIGHT_NORMAL
    };
    let size_dip = size_pt as f32 * dpi as f32 / 72.0;
    let family = wide("Segoe UI Variable Text");
    let locale = wide("");
    let family_v = wide("Segoe UI Variable Display");
    rs.label_format = dwrite
        .CreateTextFormat(
            PCWSTR(family_v.as_ptr()),
            None,
            DWRITE_FONT_WEIGHT_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            label_pt(size_pt) * dpi as f32 / 72.0,
            PCWSTR(locale.as_ptr()),
        )
        .ok();
    match dwrite.CreateTextFormat(
        PCWSTR(family.as_ptr()),
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size_dip,
        PCWSTR(locale.as_ptr()),
    ) {
        Ok(fmt) => {
            rs.text_format = Some(fmt);
            rs.fmt_key = (size_pt, bold, dpi);
            true
        }
        Err(e) => {
            tracing::warn!("taskbar monitor: CreateTextFormat failed: {e}");
            rs.text_format = None;
            false
        }
    }
}

unsafe fn measure_d2d_with_layout(
    rs: &RenderState,
    w16: &[u16],
) -> Option<(i32, i32, IDWriteTextLayout)> {
    let layout = layout_seg(rs, w16)?;
    let mut m = DWRITE_TEXT_METRICS::default();
    layout.GetMetrics(&mut m).ok()?;
    Some((m.width.ceil() as i32, m.height.ceil() as i32, layout))
}

unsafe fn measure_label_with_layout(
    rs: &RenderState,
    hdc: HDC,
    s: &str,
    w16: &[u16],
    use_d2d: bool,
) -> (i32, i32, Option<IDWriteTextLayout>) {
    if use_d2d {
        if let Some(fmt) = rs.label_format.as_ref() {
            if let Some(layout) = layout_with(rs, fmt, w16) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut m).is_ok() {
                    return (m.width.ceil() as i32, m.height.ceil() as i32, Some(layout));
                }
            }
        }
    }
    let old = SelectObject(hdc, rs.font_v.into());
    let (w, h) = measure(hdc, s);
    SelectObject(hdc, old);
    (w, h, None)
}

/// Rebuild cached worst-case column template widths and per-category stacked/
/// horizontal label metrics only when `(size, bold, dpi, use_d2d)` changes.
unsafe fn ensure_static_metrics(
    rs: &mut RenderState,
    hdc: HDC,
    size_pt: i32,
    bold: bool,
    dpi: u32,
    use_d2d: bool,
) {
    let key = (size_pt, bold, dpi, use_d2d);
    if rs.static_metrics_key == key {
        return;
    }
    const CLASSES: [FieldClass; 6] = [
        FieldClass::Percent,
        FieldClass::Temp,
        FieldClass::ClockPower,
        FieldClass::Mem,
        FieldClass::NetRate,
        FieldClass::Other,
    ];
    let mut tw = [0i32; 6];
    for (i, &cls) in CLASSES.iter().enumerate() {
        if let Some(t) = field_template(cls) {
            tw[i] = if use_d2d {
                let w16: Vec<u16> = t.encode_utf16().collect();
                measure_d2d_with_layout(rs, &w16)
                    .map(|m| m.0)
                    .unwrap_or_else(|| measure(hdc, t).0)
            } else {
                measure(hdc, t).0
            };
        }
    }
    let mut labels: [CachedCatLabel; 6] = std::array::from_fn(|_| CachedCatLabel::default());
    for (cat, &lbl) in CAT_LABELS.iter().enumerate() {
        let w16: Vec<u16> = lbl.encode_utf16().collect();
        let (lw, lh, hlay) = if use_d2d {
            if let Some((w, h, l)) = measure_d2d_with_layout(rs, &w16) {
                (w, h, Some(l))
            } else {
                let (w, h) = measure(hdc, lbl);
                (w, h, None)
            }
        } else {
            let (w, h) = measure(hdc, lbl);
            (w, h, None)
        };
        let mut letters = Vec::with_capacity(lbl.len());
        let mut ch_buf = [0u8; 4];
        for ch in lbl.chars() {
            let cs = ch.encode_utf8(&mut ch_buf);
            let cw16: Vec<u16> = cs.encode_utf16().collect();
            let (cw, ch_h, clay) = measure_label_with_layout(rs, hdc, cs, &cw16, use_d2d);
            letters.push((cw16, cw, ch_h, clay));
        }
        labels[cat] = CachedCatLabel {
            w16,
            w: lw,
            h: lh,
            horiz_layout: hlay,
            letters,
        };
    }
    rs.template_widths = tw;
    rs.cat_labels = labels;
    rs.static_metrics_key = key;
}

/// True ONLY when a genuine exclusive / borderless fullscreen app is on the
/// taskbar's own monitor. Reuses `fps::fullscreen_monitor` so the two tests
/// never drift.
unsafe fn foreground_is_fullscreen(plate_hwnd: HWND) -> bool {
    if let Ok(state) = SHQueryUserNotificationState() {
        if state == QUNS_RUNNING_D3D_FULL_SCREEN {
            return true;
        }
    }
    let fg = GetForegroundWindow();
    let Some(fg_mon) = crate::fps::fullscreen_monitor(fg) else {
        return false;
    };
    let bar_mon = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
        .map(|h| MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST))
        .unwrap_or_else(|_| MonitorFromWindow(plate_hwnd, MONITOR_DEFAULTTONEAREST));
    fg_mon.0 == bar_mon.0
}

unsafe fn sync_timers(rs: &mut RenderState, want_tick: bool, want_tray: bool) {
    if want_tick && !rs.tick_armed {
        SetTimer(Some(rs.hwnd), TICK_TIMER, TICK_MS, None);
        rs.tick_armed = true;
    } else if !want_tick && rs.tick_armed {
        let _ = KillTimer(Some(rs.hwnd), TICK_TIMER);
        rs.tick_armed = false;
    }
    if want_tray && !rs.tray_armed {
        SetTimer(Some(rs.hwnd), TRAY_TIMER, TRAY_MS, None);
        rs.tray_armed = true;
    } else if !want_tray && rs.tray_armed {
        let _ = KillTimer(Some(rs.hwnd), TRAY_TIMER);
        rs.tray_armed = false;
    }
}

/// One ~1 s tick: read config + readings, (re)build cells + grid geometry,
/// refresh the cached GDI objects on a config change, dock the window over the
/// taskbar, show/hide per `enabled`, and invalidate for a repaint. Runs entirely
/// on the render thread. Never touches the Tauri main thread.
unsafe fn tick() {
    let _span = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Taskbar);
    RENDER.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(rs) = borrow.as_mut() else { return };

        let cfg = TickCfg::read();

        // State 1 — Disabled: park the window, KILL ALL TIMERS (0 wakeups/sec!).
        if !cfg.enabled {
            let _ = ShowWindow(rs.hwnd, SW_HIDE);
            rs.visible = false;
            sync_timers(rs, false, false);
            rs.fs_hidden = false;
            rs.fs_streak = 0;
            if FS_HIDDEN_FLAG.swap(false, Ordering::Relaxed) {
                crate::sidecar::refresh_interval();
            }
            rs.cfg = cfg;
            return;
        }

        // State 2 — Fullscreen game on taskbar monitor: hide plate and KILL
        // the 250 ms tray-edge timer (0 4 Hz Win32 calls during gaming!).
        let raw_fs = foreground_is_fullscreen(rs.hwnd);
        if raw_fs == rs.fs_hidden {
            rs.fs_streak = 0;
        } else {
            rs.fs_streak += 1;
            if rs.fs_streak >= FS_DEBOUNCE_TICKS {
                rs.fs_hidden = raw_fs;
                rs.fs_streak = 0;
                let prev = FS_HIDDEN_FLAG.swap(raw_fs, Ordering::Relaxed);
                if prev != raw_fs {
                    if !raw_fs {
                        crate::sampler::wake();
                    }
                    crate::sidecar::refresh_interval();
                }
            }
        }
        if rs.fs_hidden {
            let _ = ShowWindow(rs.hwnd, SW_HIDE);
            rs.visible = false;
            sync_timers(rs, true, false);
            rs.cfg = cfg;
            return;
        }
        sync_timers(rs, true, cfg.bar_right);

        let dpi = dpi_of(rs.hwnd);

        // Skip NVML snapshot unless a `gpu.*` metric is actually configured!
        let readings = Readings::read(cfg.metrics.iter().any(|m| m.starts_with("gpu.")));
        let white = rgb(0xF2, 0xF2, 0xF2);

        // Step 1: Collect formatted value strings + colors BEFORE any DWrite/GDI calls.
        struct RawItem {
            cat: usize,
            disp: String,
            vcolor: COLORREF,
            class: FieldClass,
        }
        let mut raw_items: Vec<RawItem> = Vec::with_capacity(cfg.metrics.len());
        for key in &cfg.metrics {
            let Some((mini_label, value)) = readings.cell_text(key) else {
                continue;
            };
            let (cat, _) = cat_of(key);
            let disp = if key.starts_with("net.") || key == "disk.read" || key == "disk.write" {
                format!("{mini_label}{value}")
            } else {
                value
            };
            let vcolor = if cfg.colors_enabled {
                readings.color_of(key, &cfg)
            } else {
                white
            };
            raw_items.push(RawItem {
                cat,
                disp,
                vcolor,
                class: field_class(key),
            });
        }

        if raw_items.is_empty() {
            let _ = ShowWindow(rs.hwnd, SW_HIDE);
            rs.visible = false;
            // Disarm the 250 ms tray-edge timer when there is nothing to show.
            sync_timers(rs, true, false);
            rs.cells_layout = Vec::new();
            rs.cfg = cfg;
            return;
        }

        // Step 2: Hash formatted content + style + config + DPI BEFORE any
        // DirectWrite/GDI measurement or layout allocation!
        let mut hasher = DefaultHasher::new();
        cfg.bg.0.hash(&mut hasher);
        dpi.hash(&mut hasher);
        cfg.size.hash(&mut hasher);
        cfg.bold.hash(&mut hasher);
        cfg.single_line.hash(&mut hasher);
        cfg.bar_right.hash(&mut hasher);
        cfg.offset.hash(&mut hasher);
        cfg.inner_space.hash(&mut hasher);
        cfg.item_space.hash(&mut hasher);
        cfg.padding.hash(&mut hasher);
        for c in &cfg.theme {
            c.0.hash(&mut hasher);
        }
        for item in &raw_items {
            item.cat.hash(&mut hasher);
            item.disp.hash(&mut hasher);
            item.vcolor.0.hash(&mut hasher);
        }
        let content_digest = hasher.finish();

        // Pre-DWrite fast path: identical formatted readings + style while
        // already visible → 0 DirectWrite layouts, 0 GDI calls, and 0
        // SHAppBarMessage IPC unless TrayNotifyWnd actually moved!
        if rs.visible && rs.last_digest == content_digest && rs.last_bounds.2 > 0 {
            rs.cfg = cfg;
            if rs.cfg.bar_right {
                let tray_left = tray_notify_left(&mut rs.tray_hwnd);
                if tray_left != rs.last_tray_left {
                    rs.last_tray_left = tray_left;
                    let (_, _, w, h) = rs.last_bounds;
                    if let Some((x, y)) = dock_xy(w, h, true, rs.cfg.offset, dpi, tray_left) {
                        if (x, y, w, h) != rs.last_bounds {
                            rs.last_good = Some((x, y, w, h));
                            rs.last_bounds = (x, y, w, h);
                            let _ =
                                SetWindowPos(rs.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
                        }
                    }
                }
            }
            return;
        }

        if rs.font.is_invalid() || rs.font_key != (cfg.size, cfg.bold, dpi) {
            rebuild_font(rs, cfg.size, cfg.bold, dpi);
        }
        if rs.bg_brush.is_invalid() || rs.brush_key != cfg.bg {
            rebuild_brush(rs, cfg.bg);
        }

        init_d2d(rs);
        if rs.use_d2d
            && (rs.text_format.is_none() || rs.fmt_key != (cfg.size, cfg.bold, dpi))
            && !rebuild_text_format(rs, cfg.size, cfg.bold, dpi)
        {
            rs.use_d2d = false;
        }
        let use_d2d = rs.use_d2d;

        let inner = cfg.inner_space.max(0);
        let item = cfg.item_space.max(0);
        let pad = cfg.padding.max(0);

        let hdc = GetDC(Some(rs.hwnd));
        let old = SelectObject(hdc, rs.font.into());
        ensure_static_metrics(rs, hdc, cfg.size, cfg.bold, dpi, use_d2d);

        let mut row_h = 1;
        let mut groups: Vec<Group> = Vec::with_capacity(6);
        for ri in raw_items {
            let w16: Vec<u16> = ri.disp.encode_utf16().collect();
            let (vw, vh, layout) = if use_d2d {
                if let Some((w, h, l)) = measure_d2d_with_layout(rs, &w16) {
                    (w, h, Some(l))
                } else {
                    let (w, h) = measure(hdc, &ri.disp);
                    (w, h, None)
                }
            } else {
                let (w, h) = measure(hdc, &ri.disp);
                (w, h, None)
            };
            row_h = row_h.max(vh);
            let vseg = Seg {
                w16,
                color: ri.vcolor,
                width: vw,
                class: ri.class,
                layout,
            };
            if let Some(g) = groups.iter_mut().find(|g| g.cat == ri.cat) {
                g.values.push(vseg);
            } else {
                row_h = row_h.max(rs.cat_labels[ri.cat].h);
                groups.push(Group {
                    cat: ri.cat,
                    label_color: cfg.theme[ri.cat],
                    values: vec![vseg],
                });
            }
        }
        SelectObject(hdc, old);
        let _ = ReleaseDC(Some(rs.hwnd), hdc);

        // === Regular device grid (ea140a8): cached stacked upright device labels ===
        groups.sort_by_key(|g| g.cat);
        let rows: i32 = if cfg.single_line { 1 } else { 2 };
        let row_gap = (inner / 3).max(0);
        let band_h = rows * row_h + (rows - 1) * row_gap;

        let mut cells_layout: Vec<Cell> = Vec::new();
        let mut x = pad;
        let label_y = pad + (band_h - row_h) / 2;
        let label_gap = (inner * 2 / 3).max(4);
        for (gi, g) in groups.into_iter().enumerate() {
            if gi > 0 {
                x += item;
            }
            let cached_lbl = &rs.cat_labels[g.cat];
            let col_w = cached_lbl.letters.iter().map(|m| m.1).max().unwrap_or(0);
            let line = cached_lbl.letters.iter().map(|m| m.2).max().unwrap_or(0);
            let n = cached_lbl.letters.len() as i32;
            let step = if n > 1 {
                ((band_h - line) / (n - 1)).min(line * 4 / 5)
            } else {
                0
            };
            if rows == 2 && n > 0 && (n == 1 || step * 2 >= line) {
                let top = pad + (band_h - (step * (n - 1) + line)) / 2;
                for (i, (cw16, cw, _, clay)) in cached_lbl.letters.iter().enumerate() {
                    cells_layout.push(Cell {
                        w16: cw16.clone(),
                        color: g.label_color,
                        x: x + (col_w - *cw) / 2,
                        y: top + step * i as i32,
                        small: true,
                        layout: clay.clone(),
                    });
                }
                x += col_w + label_gap;
            } else {
                cells_layout.push(Cell {
                    w16: cached_lbl.w16.clone(),
                    color: g.label_color,
                    x,
                    y: label_y,
                    small: false,
                    layout: cached_lbl.horiz_layout.clone(),
                });
                x += cached_lbl.w + label_gap;
            }
            let mut vals = g.values.into_iter();
            let mut ci = 0usize;
            loop {
                let mut col: Vec<Seg> = Vec::with_capacity(rows as usize);
                for _ in 0..rows {
                    if let Some(v) = vals.next() {
                        col.push(v);
                    } else {
                        break;
                    }
                }
                if col.is_empty() {
                    break;
                }
                if ci > 0 {
                    x += inner;
                }
                ci += 1;
                let col_w = col
                    .iter()
                    .map(|v| v.width.max(rs.template_widths[v.class as usize]))
                    .max()
                    .unwrap_or(0);
                let single = col.len() == 1;
                for (ri, v) in col.into_iter().enumerate() {
                    let y = if single {
                        label_y
                    } else {
                        pad + ri as i32 * (row_h + row_gap)
                    };
                    cells_layout.push(Cell {
                        w16: v.w16,
                        color: v.color,
                        x,
                        y,
                        small: false,
                        layout: v.layout,
                    });
                }
                x += col_w;
            }
        }

        let plate_w = x + pad;
        let plate_h = pad * 2 + band_h;

        rs.cells_layout = cells_layout;
        rs.row_h = row_h;
        rs.cfg = cfg;

        let tray_left = if rs.cfg.bar_right {
            tray_notify_left(&mut rs.tray_hwnd)
        } else {
            None
        };
        rs.last_tray_left = tray_left;

        // Dock over the taskbar's free area. On a SUCCESSFUL query, record the
        // geometry as last-good and show. On a TRANSIENT failure (`None`: bar
        // query failed / auto-hidden / sliver) DO NOT hide on a single bad tick —
        // re-show at the last good geometry instead, so a momentary appbar/tray
        // glitch never blinks the plate off the normal desktop. Only hide when we
        // have never had a good position (nothing to show yet).
        let (x, y, w, h) = match dock_xy(
            plate_w,
            plate_h,
            rs.cfg.bar_right,
            rs.cfg.offset,
            dpi,
            tray_left,
        ) {
            Some((x, y)) => {
                rs.last_good = Some((x, y, plate_w, plate_h));
                (x, y, plate_w, plate_h)
            }
            None => match rs.last_good {
                Some(g) => g,
                None => {
                    let _ = ShowWindow(rs.hwnd, SW_HIDE);
                    rs.visible = false;
                    return;
                }
            },
        };

        let bounds = (x, y, w, h);
        let size_changed = rs.last_bounds.2 != w || rs.last_bounds.3 != h;
        if !rs.visible || rs.last_bounds != bounds {
            let _ = SetWindowPos(rs.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
            rs.last_bounds = bounds;
        }
        let need_paint = !rs.visible || rs.last_digest != content_digest || size_changed;
        if !rs.visible {
            let _ = ShowWindow(rs.hwnd, SW_SHOWNOACTIVATE);
            rs.visible = true;
        }
        rs.last_digest = content_digest;
        if need_paint {
            // erase = false: paint() renders the full frame into the cached back
            // buffer and blits it in one op, so a background erase pass would only
            // add a visible transparent-flash window (the blink).
            let _ = InvalidateRect(Some(rs.hwnd), None, false);
        }
    });
}

/// Between ticks: if the tray's left edge moved (icons came or went), slide the
/// tray-docked plate to it right away. Armed ONLY when visible and bar-right.
/// Calls ONLY local `IsWindow` + `GetWindowRect` (0 `explorer.exe` IPC) unless
/// `TrayNotifyWnd`'s left edge actually changed!
unsafe fn retrack() {
    RENDER.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(rs) = borrow.as_mut() else { return };
        if !rs.cfg.enabled || rs.fs_hidden || !rs.cfg.bar_right || !rs.visible {
            return;
        }
        let Some((x0, y0, w, h)) = rs.last_good else {
            return;
        };
        let tray_left = tray_notify_left(&mut rs.tray_hwnd);
        if tray_left == rs.last_tray_left {
            return;
        }
        rs.last_tray_left = tray_left;
        let dpi = dpi_of(rs.hwnd);
        if let Some((x, y)) = dock_xy(w, h, true, rs.cfg.offset, dpi, tray_left) {
            if (x, y) != (x0, y0) {
                rs.last_good = Some((x, y, w, h));
                rs.last_bounds = (x, y, w, h);
                let _ = SetWindowPos(rs.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
            }
        }
    });
}

/// `EnumChildWindows` callback: when it reaches the `TrayNotifyWnd` (system
/// notification area), store its `HWND` in the `*mut HWND` passed via `lparam`
/// and stop. Compares UTF-16 directly on the stack (zero heap allocations).
unsafe extern "system" fn find_tray_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let mut buf = [0u16; 32];
    let n = GetClassNameW(hwnd, &mut buf);
    if n as usize == TRAY_CLASS_U16.len() && buf[..TRAY_CLASS_U16.len()] == TRAY_CLASS_U16 {
        *(lparam.0 as *mut HWND) = hwnd;
        return BOOL(0); // found → stop enumerating
    }
    BOOL(1) // keep going
}

/// Left edge (physical px) of the system notification area (`TrayNotifyWnd`), so
/// a right-docked plate can sit just LEFT of the clock/tray icons instead of
/// overlapping them. Caches the `TrayNotifyWnd` HWND so steady-state ticks do a
/// single `IsWindow` + `GetWindowRect` instead of `EnumChildWindows` every 250 ms.
unsafe fn tray_notify_left(cached: &mut HWND) -> Option<i32> {
    if !cached.0.is_null() && IsWindow(Some(*cached)).as_bool() {
        let mut r = RECT::default();
        if GetWindowRect(*cached, &mut r).is_ok() {
            return Some(r.left);
        }
    }
    *cached = HWND::default();
    let tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
    let mut found = HWND::default();
    let _ = EnumChildWindows(
        Some(tray),
        Some(find_tray_cb),
        LPARAM(&mut found as *mut HWND as isize),
    );
    if found.0.is_null() {
        return None;
    }
    *cached = found;
    let mut r = RECT::default();
    GetWindowRect(found, &mut r).ok().map(|()| r.left)
}

/// Compute the top-left device-pixel position for a `plate_w` × `plate_h` plate
/// docked over the primary taskbar's free area. Uses `SHAppBarMessage`
/// `(ABM_GETTASKBARPOS)` (robust on Win11 24H2).
unsafe fn dock_xy(
    plate_w: i32,
    plate_h: i32,
    bar_right: bool,
    offset: i32,
    dpi: u32,
    tray_left: Option<i32>,
) -> Option<(i32, i32)> {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) == 0 {
        return None;
    }
    let bar = abd.rc;
    let bw = (bar.right - bar.left).max(0);
    let bh = (bar.bottom - bar.top).max(0);
    // Auto-hide / zero-size sliver → no real on-bar room. Hide.
    if bw < 8 || bh < 8 {
        return None;
    }
    let edge = abd.uEdge;
    // `offset` is already clamped to 0..=150 at the IPC boundary; scale to device
    // px with saturating arithmetic so it can never wrap the layout math.
    let off_dev = (offset.max(0) as i64 * dpi as i64 / 96) as i32;
    let margin: i32 = 8;
    let end_gap = margin.saturating_add(off_dev);

    // Right-dock boundary for a horizontal bar: the LEFT edge of the notification
    // area (clock/tray icons) so the plate never overlaps it; fall back to the
    // bar's right edge when the tray can't be located.
    let right_bound = if bar_right {
        tray_left
            .filter(|&l| l > bar.left + 8 && l <= bar.right)
            .unwrap_or(bar.right)
    } else {
        bar.right
    };

    if edge == ABE_LEFT || edge == ABE_RIGHT {
        // Vertical (side) taskbar: dock the plate at the top or bottom end of the
        // bar, centered horizontally across its width. `bar_right` → bottom end.
        let x = bar.left + ((bw - plate_w).max(0)) / 2;
        let y = if bar_right {
            bar.bottom.saturating_sub(plate_h).saturating_sub(end_gap)
        } else {
            bar.top.saturating_add(end_gap)
        };
        let y = y.clamp(bar.top, (bar.bottom - plate_h).max(bar.top));
        return Some((x, y));
    }

    if edge == ABE_TOP || edge == ABE_BOTTOM {
        // Horizontal (top/bottom) taskbar: dock at the left or right end, centered
        // vertically across its height.
        let y = bar.top + ((bh - plate_h).max(0)) / 2;
        let x = if bar_right {
            right_bound.saturating_sub(plate_w).saturating_sub(end_gap)
        } else {
            bar.left.saturating_add(end_gap)
        };
        let x = x.clamp(bar.left, (bar.right - plate_w).max(bar.left));
        return Some((x, y));
    }

    // Unknown edge — fall back on the bar's aspect: treat tall-as-wide as side.
    if bh >= bw {
        let x = bar.left + ((bw - plate_w).max(0)) / 2;
        let y = if bar_right {
            bar.bottom.saturating_sub(plate_h).saturating_sub(end_gap)
        } else {
            bar.top.saturating_add(end_gap)
        };
        let y = y.clamp(bar.top, (bar.bottom - plate_h).max(bar.top));
        Some((x, y))
    } else {
        let y = bar.top + ((bh - plate_h).max(0)) / 2;
        let x = if bar_right {
            right_bound.saturating_sub(plate_w).saturating_sub(end_gap)
        } else {
            bar.left.saturating_add(end_gap)
        };
        let x = x.clamp(bar.left, (bar.right - plate_w).max(bar.left));
        Some((x, y))
    }
}

/// Owner-draw the plate: fill the color-keyed background, then per cell draw the
/// label (label color) + value (threshold color), columns flowing horizontally,
/// rows stacked. Tries the Direct2D/DirectWrite engine first (browser-grade
/// glyphs); on any D2D failure falls back to the GDI `HFONT`/`HBRUSH` path. The
/// color-key bg + same (x,y) positions are identical between the two engines.
unsafe fn paint(rs: &mut RenderState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(rs.hwnd, &mut ps);

    let mut rect = RECT::default();
    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(rs.hwnd, &mut rect);
    let (w, h) = (
        (rect.right - rect.left).max(1),
        (rect.bottom - rect.top).max(1),
    );

    // (Re)build the cached back buffer on size change only — never per paint.
    if rs.buf_dc.is_invalid() || rs.buf_size != (w, h) || rs.buf_bmp.is_invalid() {
        if rs.buf_dc.is_invalid() {
            rs.buf_dc = CreateCompatibleDC(Some(hdc));
        }
        let new_bmp = CreateCompatibleBitmap(hdc, w, h);
        if !new_bmp.is_invalid() && !rs.buf_dc.is_invalid() {
            // Select the new bitmap BEFORE deleting the old one — Win32 silently
            // rejects DeleteObject on a bitmap still selected into an HDC.
            let prev = SelectObject(rs.buf_dc, HGDIOBJ(new_bmp.0));
            if rs.orig_bmp.is_invalid() {
                rs.orig_bmp = prev;
            }
            if !rs.buf_bmp.is_invalid() {
                let _ = DeleteObject(rs.buf_bmp.into());
            }
            rs.buf_bmp = new_bmp;
            rs.buf_size = (w, h);
        } else if !new_bmp.is_invalid() {
            let _ = DeleteObject(new_bmp.into());
        }
    }

    // Compose the whole frame OFF-SCREEN, then blit once. Painting clear+text
    // straight onto the window DC let DWM composite the half-painted (fully
    // color-keyed → transparent) frame whenever composition churned — the
    // window-switch / tray / Start-menu blink.
    if !rs.buf_dc.is_invalid() && !rs.buf_bmp.is_invalid() {
        let mem = rs.buf_dc;
        let drawn = if rs.use_d2d {
            paint_d2d(rs, mem, &rect)
        } else {
            false
        };
        if !drawn {
            if rs.use_d2d {
                drop_d2d_target(rs);
            }
            paint_gdi(rs, mem, &rect);
        }
        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
    } else {
        let drawn = if rs.use_d2d {
            paint_d2d(rs, hdc, &rect)
        } else {
            false
        };
        if !drawn {
            if rs.use_d2d {
                drop_d2d_target(rs);
            }
            paint_gdi(rs, hdc, &rect);
        }
    }

    let _ = EndPaint(rs.hwnd, &ps);
}

unsafe fn drop_d2d_target(rs: &mut RenderState) {
    if rs.dc_target.is_some() && rs.d2d_brush.is_some() && rs.text_format.is_some() {
        rs.dc_target = None;
        rs.d2d_brush = None;
    }
}

unsafe fn paint_d2d(rs: &RenderState, hdc: HDC, rect: &RECT) -> bool {
    let (Some(target), Some(_fmt), Some(brush)) = (
        rs.dc_target.as_ref(),
        rs.text_format.as_ref(),
        rs.d2d_brush.as_ref(),
    ) else {
        return false;
    };

    if target.BindDC(hdc, rect).is_err() {
        return false;
    }
    target.BeginDraw();
    target.Clear(Some(&colorref_to_d2d(rs.cfg.bg)));

    for cell in &rs.cells_layout {
        let Some(layout) = cell.layout.as_ref() else {
            continue;
        };
        brush.SetColor(&colorref_to_d2d(cell.color));
        let mut origin = D2D1_BEZIER_SEGMENT::default().point1;
        origin.X = cell.x as f32;
        origin.Y = cell.y as f32;
        target.DrawTextLayout(origin, layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }

    target.EndDraw(None, None).is_ok()
}

unsafe fn paint_gdi(rs: &RenderState, hdc: HDC, rect: &RECT) {
    FillRect(hdc, rect, rs.bg_brush);

    let old = SelectObject(hdc, rs.font.into());
    SetBkMode(hdc, TRANSPARENT);

    for cell in &rs.cells_layout {
        SetTextColor(hdc, cell.color);
        if cell.small {
            SelectObject(hdc, rs.font_v.into());
            let _ = TextOutW(hdc, cell.x, cell.y, &cell.w16);
            SelectObject(hdc, rs.font.into());
        } else {
            let _ = TextOutW(hdc, cell.x, cell.y, &cell.w16);
        }
    }

    SelectObject(hdc, old);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam.0 == TICK_TIMER {
                tick();
            } else if wparam.0 == TRAY_TIMER {
                retrack();
            }
            LRESULT(0)
        }
        WM_APP_CONFIG => {
            tick();
            LRESULT(0)
        }
        WM_APP_QUIT => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_PAINT => {
            RENDER.with(|cell| {
                if let Some(rs) = cell.borrow_mut().as_mut() {
                    paint(rs);
                }
            });
            LRESULT(0)
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                crate::SHUTTING_DOWN.store(true, std::sync::atomic::Ordering::SeqCst);
                crate::updater::shutdown_teardown();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TICK_TIMER);
            let _ = KillTimer(Some(hwnd), TRAY_TIMER);
            TBMON_HWND.store(0, Ordering::SeqCst);
            RENDER.with(|cell| {
                cell.borrow_mut().take();
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn start() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("corepilot-taskbar-mon".into())
        .spawn(move || unsafe {
            let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .map(|h| windows::Win32::Foundation::HINSTANCE(h.0))
                .unwrap_or_default();
            let class_name = w!("CorePilotTaskbarMon");

            let mut wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance,
                lpszClassName: class_name,
                ..Default::default()
            };
            wc.hCursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let _atom = RegisterClassW(&wc);

            let hwnd = match CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST,
                class_name,
                w!("CorePilot Taskbar Monitor"),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinstance),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    tracing::warn!("taskbar monitor: CreateWindowExW failed: {e}");
                    return;
                }
            };

            TBMON_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

            RENDER.with(|cell| {
                *cell.borrow_mut() = Some(RenderState {
                    hwnd,
                    font: HFONT::default(),
                    font_v: HFONT::default(),
                    bg_brush: HBRUSH::default(),
                    font_key: (0, false, 0),
                    brush_key: COLORREF(0xFFFF_FFFF),
                    cfg: TickCfg::read(),
                    cells_layout: Vec::new(),
                    row_h: 0,
                    visible: false,
                    last_digest: 0,
                    last_bounds: (0, 0, 0, 0),
                    last_good: None,
                    tray_hwnd: HWND::default(),
                    last_tray_left: None,
                    fs_hidden: false,
                    fs_streak: 0,
                    tick_armed: false,
                    tray_armed: false,
                    buf_dc: HDC::default(),
                    buf_bmp: HBITMAP::default(),
                    orig_bmp: HGDIOBJ::default(),
                    buf_size: (0, 0),
                    use_d2d: false,
                    d2d_factory: None,
                    dwrite_factory: None,
                    dc_target: None,
                    text_format: None,
                    label_format: None,
                    fmt_key: (0, false, 0),
                    d2d_brush: None,
                    d2d_typography: None,
                    static_metrics_key: (0, false, 0, false),
                    template_widths: [0; 6],
                    cat_labels: std::array::from_fn(|_| CachedCatLabel::default()),
                });
            });

            // Run once immediately: if disabled, timers stay unarmed (0 wakeups/sec!).
            tick();

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .ok();
}
