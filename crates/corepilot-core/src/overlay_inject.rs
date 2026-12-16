//! In-game overlay **injector + metrics sampler + SAFE fail-closed decision**.
//!
//! * [`OsdShared`] (the writer mapping) is created once at startup and kept
//!   alive for the whole app lifetime ([`start_sampler`]).
//! * One background thread (~3 Hz while attached, 1 Hz idle) publishes metrics
//!   for the attached game under the seqlock and (~1 Hz) owns the **injection
//!   decision** ([`decide`]): injects iff `enabled` is true, the foreground app
//!   is a detected game, its exe is explicitly on the user's allowlist, it is
//!   native 64-bit, its graphics API is hookable, and NO user-mode or kernel
//!   anti-cheat is active. Re-checks anti-cheat immediately before `LoadLibraryW`.
//! * Injection is NEVER undone via external `FreeLibrary` — unmapping a live
//!   hudhook DLL crashes the game on its next frame. Retargeting / setting
//!   `enabled = 0` makes the resident DLL go completely inert until the game exits.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use corepilot_osd_ipc::{anchor, hud, row, show, OsdShared, OsdSharedBlock};
use once_cell::sync::Lazy;
use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::desktop_osd::SharedInput;
use crate::fps::FpsStats;
use crate::gpu::GpuOcInfo;
use crate::overlay::{classify_target, is_anticheat_protected, GraphicsApi, OverlayTarget};
use crate::sensors::SensorSample;
use crate::store::{
    effective_osd_config, hex_to_rgba_u32, osd_palette_for, OsdConfig, OsdPosition, OsdStyle,
};
use crate::sysmon::Metrics;

/// File name of the injectable overlay DLL.
const OVERLAY_DLL: &str = "corepilot_overlay.dll";

/// Active sampler tick period (~3 Hz while a game is attached).
const SAMPLE_PERIOD: Duration = Duration::from_millis(333);
/// Idle tick period when nothing is attached (1 Hz).
const IDLE_PERIOD: Duration = Duration::from_millis(1000);

/// Default metric rows shown by the injected overlay until configured.
const DEFAULT_LAYOUT_FLAGS: u32 = show::FPS
    | show::FRAMETIME
    | show::CPU
    | show::GPU
    | show::VRAM
    | show::RAM
    | show::DISK
    | show::NET;

struct SendWriter(Option<OsdShared>);

// SAFETY: `OsdShared` holds a process-wide shared-memory mapping valid for the
// app lifetime; all writes are serialized through `WRITER`'s mutex.
unsafe impl Send for SendWriter {}

/// Shared-memory writer kept in its own mutex separate from target state so
/// `publish_metrics()` never blocks `is_attached_to()` / `overlay_status()`.
static WRITER: Lazy<Mutex<SendWriter>> = Lazy::new(|| Mutex::new(SendWriter(None)));

/// Lock-free mirror of the currently attached target PID (0 = none).
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
static TARGET_EXE: Lazy<Mutex<Option<String>>> = Lazy::new(|| Mutex::new(None));

/// Parks the supervisor thread with 0 wakeups/sec while injection is disabled
/// and no game is attached.
static WAKE_MU: Mutex<()> = Mutex::new(());
static WAKE_CV: Condvar = Condvar::new();

fn wake_supervisor() {
    let _g = WAKE_MU.lock();
    WAKE_CV.notify_all();
}

fn set_target(pid: u32, exe: Option<String>) {
    let prev = TARGET_PID.swap(pid, Ordering::Release);
    *TARGET_EXE.lock() = if pid != 0 { exe } else { None };
    let was_active = prev != 0;
    let is_now_active = pid != 0;
    if is_now_active && !was_active {
        crate::sampler::wake();
    }
    if was_active != is_now_active {
        crate::sidecar::refresh_interval();
    }
    if is_now_active {
        wake_supervisor();
    }
}

/// True when an injected overlay is actively attached & consuming sampler metrics.
pub fn is_active() -> bool {
    TARGET_PID.load(Ordering::Relaxed) != 0
}

struct OverlayConfig {
    enabled: bool,
    allow: HashSet<String>,
}

static CONFIG: Lazy<Mutex<OverlayConfig>> = Lazy::new(|| {
    Mutex::new(OverlayConfig {
        enabled: false,
        allow: HashSet::new(),
    })
});

const MAX_ALLOW: usize = 256;
const MAX_EXE_LEN: usize = 260;

/// After a failed injection, back off for 30 s per PID (no retry storm).
const INJECT_RETRY_AFTER: Duration = Duration::from_secs(30);
/// Decide every Nth active tick (~1 Hz at the 333 ms tick).
const DECIDE_EVERY: u32 = 3;

static LAYOUT_FLAGS: AtomicU32 = AtomicU32::new(DEFAULT_LAYOUT_FLAGS);
static ROW_COLORS: Mutex<[u32; row::COUNT]> = Mutex::new([0; row::COUNT]);
static SAMPLER_STARTED: AtomicBool = AtomicBool::new(false);
static INJECTED_EVER: AtomicBool = AtomicBool::new(false);

const BYTES_PER_MB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OverlayMode {
    Inject,
    Window,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayStatus {
    pub target: OverlayTarget,
    pub mode: OverlayMode,
    pub reason: String,
    pub reason_zh: String,
    pub reason_en: String,
    pub attached: bool,
}

impl Default for OverlayStatus {
    fn default() -> Self {
        let target = OverlayTarget {
            pid: 0,
            api: GraphicsApi::Unknown,
            anticheat: false,
            blocked_by: None,
            game: false,
            exe: None,
            allowed: false,
            native: false,
            injectable: false,
        };
        Self {
            target,
            mode: OverlayMode::None,
            reason: "未检测到前台游戏".into(),
            reason_zh: "未检测到前台游戏".into(),
            reason_en: "No foreground game detected".into(),
            attached: false,
        }
    }
}

fn bytes_to_mb(bytes: u64) -> u32 {
    let mb = bytes / BYTES_PER_MB;
    mb.min((u32::MAX - 1) as u64) as u32
}

fn opt_f32(v: Option<f32>) -> f32 {
    v.unwrap_or(f32::NAN)
}

fn opt_f64_as_f32(v: Option<f64>) -> f32 {
    v.map(|x| x as f32).unwrap_or(f32::NAN)
}

fn opt_rate(v: Option<u64>) -> f32 {
    v.map_or(f32::NAN, |v| v as f32)
}

/// Everything the HUD shows, read once per tick (outside the seqlock).
pub(crate) struct HudSamples {
    metrics: Arc<Metrics>,
    sensors: Arc<SensorSample>,
    gpu: Option<GpuOcInfo>,
    fps: FpsStats,
}

impl HudSamples {
    /// The GPU is read only when a `gpu.*` metric is shown, FPS only for `fps_pid` and
    /// only when an FPS metric is shown.
    pub(crate) fn read(cfg: &OsdConfig, fps_pid: Option<u32>) -> Self {
        let shows = |prefix: &str| cfg.metrics.iter().any(|k| k.starts_with(prefix));
        let gpu = shows("gpu.").then(|| {
            let g = crate::gpu::gpu_oc_info_snapshot();
            crate::telemetry::note_nvml_available(g.available);
            g
        });
        let fps = fps_pid
            .filter(|_| shows("fps"))
            .map(crate::fps::stats_for_pid)
            .unwrap_or_default();
        Self {
            metrics: crate::sampler::metrics_snapshot(),
            sensors: crate::sampler::sensors_snapshot(),
            gpu,
            fps,
        }
    }
}

/// Fills the HUD fields of `b` (style, placement, thresholds, accent, metrics) from a
/// resolved config and one sample set. Used by the injected overlay's writer and by the
/// desktop OSD, so both draw the same strip.
pub(crate) fn fill_block(
    b: &mut OsdSharedBlock,
    cfg: &OsdConfig,
    theme_style: &str,
    dpi_scale: f32,
    s: &HudSamples,
) {
    b.style = match cfg.style {
        OsdStyle::Horizontal => 0,
        OsdStyle::Vertical => 1,
    };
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
    (b.anchor, b.pos_x, b.pos_y) = match cfg.position {
        OsdPosition::Tl => (anchor::TOP_LEFT, 0.0, 0.0),
        OsdPosition::Tr => (anchor::TOP_RIGHT, 0.0, 0.0),
        OsdPosition::Tc => (anchor::TOP_CENTER, 0.0, 0.0),
        OsdPosition::Bl => (anchor::BOTTOM_LEFT, 0.0, 0.0),
        OsdPosition::Br => (anchor::BOTTOM_RIGHT, 0.0, 0.0),
        OsdPosition::Bc => (anchor::BOTTOM_CENTER, 0.0, 0.0),
        OsdPosition::Free => (anchor::FREE, cfg.free_x as f32, cfg.free_y as f32),
    };
    b.scale = cfg.scale.clamp(0.75, 2.0) as f32 * dpi_scale;
    b.color_rgba = hex_to_rgba_u32(osd_palette_for(theme_style).fps);

    let (metrics, sensors, fps) = (&s.metrics, &s.sensors, &s.fps);
    let gpu_avail = s.gpu.as_ref().filter(|g| g.available);
    let gpu_load = gpu_avail
        .map(|g| g.utilization_gpu as f32)
        .or(sensors.gpu_pct);
    let gpu_temp = gpu_avail
        .filter(|g| g.temp_valid)
        .map(|g| g.temperature as f32)
        .or(sensors.gpu_temp);
    let gpu_power = gpu_avail
        .filter(|g| g.power_valid)
        .map(|g| g.power_usage_w as f32)
        .or(sensors.gpu_power);
    let nonzero = |v: u32| (v != 0).then_some(v as f32);
    let gpu_clock = gpu_avail.and_then(|g| nonzero(g.graphics_clock));
    let gpu_mem_clock = gpu_avail.and_then(|g| nonzero(g.mem_clock));
    let gpu_fan = gpu_avail.map(|g| g.fan_speed_pct as f32);

    let (vram_used_mb, vram_total_mb) = if let Some(g) = gpu_avail.filter(|g| g.mem_total_bytes > 0)
    {
        (
            bytes_to_mb(g.mem_used_bytes),
            bytes_to_mb(g.mem_total_bytes),
        )
    } else if let (Some(used), Some(total)) = (sensors.vram_used, sensors.vram_total) {
        (bytes_to_mb(used), bytes_to_mb(total))
    } else {
        (u32::MAX, u32::MAX)
    };

    let (ram_used_mb, ram_total_mb) = if metrics.mem_total > 0 {
        (
            bytes_to_mb(metrics.mem_used),
            bytes_to_mb(metrics.mem_total),
        )
    } else {
        (u32::MAX, u32::MAX)
    };

    b.fps = opt_f64_as_f32(fps.fps);
    b.frametime_ms = opt_f64_as_f32(fps.frametime_ms);
    b.low1_fps = opt_f64_as_f32(fps.low1);
    b.low01_fps = opt_f64_as_f32(fps.low01);

    b.cpu_load = metrics.cpu_overall;
    b.cpu_temp = opt_f32(sensors.cpu_temp);
    b.cpu_clock_mhz = opt_f64_as_f32(sensors.cpu_clock);
    b.cpu_power_w = opt_f32(sensors.cpu_power);

    b.gpu_load = opt_f32(gpu_load);
    b.gpu_temp = opt_f32(gpu_temp);
    b.gpu_clock_mhz = opt_f32(gpu_clock);
    b.gpu_power_w = opt_f32(gpu_power);
    b.gpu_mem_clock_mhz = opt_f32(gpu_mem_clock);
    b.gpu_fan_pct = opt_f32(gpu_fan);

    b.vram_used_mb = vram_used_mb;
    b.vram_total_mb = vram_total_mb;
    b.ram_used_mb = ram_used_mb;
    b.ram_total_mb = ram_total_mb;
    b.vram_used_bytes = gpu_avail
        .filter(|g| g.mem_total_bytes > 0)
        .map(|g| g.mem_used_bytes)
        .or(sensors.vram_used)
        .unwrap_or(u64::MAX);
    b.ram_used_bytes = if metrics.mem_total > 0 {
        metrics.mem_used
    } else {
        u64::MAX
    };

    b.disk_pct = opt_f32(sensors.disk_pct);
    b.disk_read_bps = opt_rate(sensors.disk_read);
    b.disk_write_bps = opt_rate(sensors.disk_write);
    b.net_down_bps = opt_rate(sensors.net_down);
    b.net_up_bps = opt_rate(sensors.net_up);
}

/// HUD config of the attached game: the OSD settings with the game's per-game patch
/// applied, re-resolved only when the settings or the target exe change.
struct GameHud {
    input: Arc<SharedInput>,
    exe: Option<String>,
    cfg: OsdConfig,
    /// DPI scale of the game's monitor; kept while the game is not in front.
    dpi_scale: f32,
}

impl GameHud {
    fn new() -> Self {
        let input = crate::desktop_osd::settings();
        Self {
            cfg: effective_osd_config(&input.config, None),
            input,
            exe: None,
            dpi_scale: 1.0,
        }
    }

    fn refresh(&mut self, pid: u32) {
        let input = crate::desktop_osd::settings();
        let exe = TARGET_EXE.lock();
        if *exe != self.exe || !Arc::ptr_eq(&input, &self.input) {
            let target = exe
                .as_deref()
                .and_then(|e| input.targets.iter().find(|t| t.name.eq_ignore_ascii_case(e)));
            self.cfg = effective_osd_config(&input.config, target.and_then(|t| t.config.as_ref()));
            self.exe.clone_from(&exe);
            self.input = input;
        }
        drop(exe);
        if let Some(s) = foreground_dpi_scale(pid) {
            self.dpi_scale = s;
        }
    }
}

/// DPI scale of the monitor showing `pid`'s window, while that window is in front.
fn foreground_dpi_scale(pid: u32) -> Option<f32> {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner != pid {
            return None;
        }
        let (mut dpi_x, mut dpi_y) = (0, 0);
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).ok()?;
        Some(dpi_x as f32 / 96.0)
    }
}

fn publish_metrics(
    writer: &OsdShared,
    pid: u32,
    flags: u32,
    row_colors: [u32; row::COUNT],
    hud: &mut GameHud,
) {
    hud.refresh(pid);
    let samples = HudSamples::read(&hud.cfg, Some(pid));
    writer.write(|b| {
        b.enabled = 1;
        b.target_pid = pid;
        b.layout_flags = flags;
        b.row_colors_rgba = row_colors;
        fill_block(b, &hud.cfg, &hud.input.theme_style, hud.dpi_scale, &samples);
    });
}

/// Start the long-lived overlay sampler + backend injection supervisor thread.
pub fn start_sampler() {
    if SAMPLER_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("corepilot-osd-sampler".into())
        .spawn(move || {
            match OsdShared::create() {
                Ok(writer) => {
                    WRITER.lock().0 = Some(writer);
                    tracing::info!("OSD shared-memory writer created");
                }
                Err(e) => {
                    tracing::error!("failed to create OSD shared mapping: {e:?}");
                    return;
                }
            }

            let mut tick: u32 = 0;
            let mut failed: Option<(u32, Instant)> = None;
            let mut was_publishing = false;
            let mut hud = GameHud::new();
            loop {
                if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    write_disabled();
                    break;
                }

                let enabled = CONFIG.lock().enabled;
                let target = TARGET_PID.load(Ordering::Acquire);

                // Disabled and nothing attached → park on Condvar (0 wakeups/sec!).
                if !enabled && target == 0 {
                    if was_publishing {
                        write_disabled();
                        was_publishing = false;
                    }
                    let mut guard = WAKE_MU.lock();
                    if !CONFIG.lock().enabled
                        && TARGET_PID.load(Ordering::Acquire) == 0
                        && !crate::SHUTTING_DOWN.load(Ordering::Relaxed)
                    {
                        WAKE_CV.wait(&mut guard);
                    }
                    continue;
                }

                tick = tick.wrapping_add(1);
                if enabled && (target == 0 || tick.is_multiple_of(DECIDE_EVERY)) {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        decide(&mut failed);
                    }));
                }

                let target = TARGET_PID.load(Ordering::Acquire);
                let flags = LAYOUT_FLAGS.load(Ordering::Relaxed);

                if target != 0 {
                    if !crate::fps::pid_alive(target) {
                        clear_target_if(target);
                        write_disabled();
                        was_publishing = false;
                        crate::desktop_osd::wake();
                    } else {
                        let row_colors = *ROW_COLORS.lock();
                        if let Some(writer) = WRITER.lock().0.as_ref() {
                            publish_metrics(writer, target, flags, row_colors, &mut hud);
                            was_publishing = true;
                        }
                    }
                    let mut guard = WAKE_MU.lock();
                    let _ = WAKE_CV.wait_for(&mut guard, SAMPLE_PERIOD);
                } else {
                    if was_publishing {
                        write_disabled();
                        was_publishing = false;
                    }
                    let mut guard = WAKE_MU.lock();
                    let _ = WAKE_CV.wait_for(&mut guard, IDLE_PERIOD);
                }
            }
        })
        .ok();
}

/// Publish `enabled = 0` (overlay hides) without touching metric fields.
pub(crate) fn write_disabled() {
    if let Some(writer) = WRITER.lock().0.as_ref() {
        writer.write(|b| b.enabled = 0);
    }
    wake_supervisor();
}

fn push_layout_flags() {
    let flags = LAYOUT_FLAGS.load(Ordering::Relaxed);
    if let Some(writer) = WRITER.lock().0.as_ref() {
        writer.write(|b| b.layout_flags = flags);
    }
}

fn clear_target_if(pid: u32) {
    if TARGET_PID
        .compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
    {
        *TARGET_EXE.lock() = None;
        crate::sidecar::refresh_interval();
    }
}

/// Whether `exe` (lowercased file name) is on the user's injection allowlist.
pub(crate) fn is_allowed(exe: &str) -> bool {
    CONFIG.lock().allow.contains(exe)
}

/// True when the injected in-frame overlay is actively attached & publishing for `pid`.
/// Lock-free atomic read — never contends with `publish_metrics()`.
pub fn is_attached_to(pid: u32) -> bool {
    pid != 0 && TARGET_PID.load(Ordering::Acquire) == pid
}

/// The ~1 Hz backend injection decision. Never unloads anything via `FreeLibrary`.
fn decide(failed: &mut Option<(u32, Instant)>) {
    if !CONFIG.lock().enabled {
        return;
    }
    let pid = crate::fps::foreground_pid_public();
    if pid == 0 || TARGET_PID.load(Ordering::Acquire) == pid {
        return;
    }
    if failed.is_some_and(|(p, at)| p == pid && at.elapsed() < INJECT_RETRY_AFTER) {
        return;
    }
    let target = classify_target(pid);
    if !target.injectable {
        return;
    }
    match inject_dll(pid) {
        Ok(()) => {
            tracing::info!(pid, exe = ?target.exe, "overlay injected");
            set_target(pid, target.exe);
            *failed = None;
            // Wake desktop OSD so it hides immediately (no double plate).
            crate::desktop_osd::wake();
        }
        Err(e) => {
            tracing::warn!(pid, exe = ?target.exe, "overlay injection failed: {e}");
            *failed = Some((pid, Instant::now()));
        }
    }
}

fn resolve_overlay_dll() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(OVERLAY_DLL);
            if candidate.is_file() {
                return Ok(candidate);
            }
            let res_candidate = dir.join("resources").join(OVERLAY_DLL);
            if res_candidate.is_file() {
                return Ok(res_candidate);
            }
        }
    }
    Err(format!(
        "{OVERLAY_DLL} 未找到（请先运行 `cargo build -p corepilot-overlay --release`）"
    ))
}

fn reason_for(target: &OverlayTarget, mode: OverlayMode) -> (String, String) {
    match mode {
        OverlayMode::Inject => {
            let a = api_label(target.api);
            (format!("✅ 可注入（{a}）"), format!("✅ Injectable ({a})"))
        }
        OverlayMode::Window if target.blocked_by.is_some() => {
            let v = target.blocked_by.as_deref().unwrap_or_default();
            (
                format!("⚠️ {v} 内核反作弊正在运行，已禁用注入，改用窗口叠加（避免封号）"),
                format!(
                    "⚠️ {v} kernel anti-cheat is running; injection disabled, using window overlay"
                ),
            )
        }
        OverlayMode::Window if target.anticheat => (
            "⚠️ 检测到反作弊，已自动改用窗口叠加（避免封号）".into(),
            "⚠️ Anti-cheat detected; using window overlay to avoid a ban".into(),
        ),
        OverlayMode::Window if !target.allowed => (
            "未加入游戏内叠加白名单，使用窗口叠加".into(),
            "Not on the in-game overlay allowlist; using window overlay".into(),
        ),
        OverlayMode::Window if !target.native => (
            "⚠️ 32 位游戏暂不支持注入，已改用窗口叠加".into(),
            "⚠️ 32-bit games can't be injected; using window overlay".into(),
        ),
        OverlayMode::Window => match target.api {
            GraphicsApi::Vulkan => (
                "⚠️ Vulkan 暂不支持注入，已改用窗口叠加".into(),
                "⚠️ Vulkan injection is not supported; using window overlay".into(),
            ),
            GraphicsApi::Unknown => (
                "⚠️ 未检测到受支持的图形 API，已改用窗口叠加".into(),
                "⚠️ No supported graphics API detected; using window overlay".into(),
            ),
            _ => (
                "⚠️ 不支持的图形 API，已改用窗口叠加".into(),
                "⚠️ Unsupported graphics API; using window overlay".into(),
            ),
        },
        OverlayMode::None => (
            "未检测到前台游戏".into(),
            "No foreground game detected".into(),
        ),
    }
}

fn api_label(api: GraphicsApi) -> &'static str {
    match api {
        GraphicsApi::Dx12 => "DX12",
        GraphicsApi::Dx11 => "DX11",
        GraphicsApi::Dx10 => "DX10",
        GraphicsApi::Dx9 => "DX9",
        GraphicsApi::Vulkan => "Vulkan",
        GraphicsApi::OpenGl => "OpenGL",
        GraphicsApi::Unknown => "未知",
    }
}

fn mode_for(target: &OverlayTarget) -> OverlayMode {
    if target.pid == 0 || !target.game {
        OverlayMode::None
    } else if target.injectable {
        OverlayMode::Inject
    } else {
        OverlayMode::Window
    }
}

/// Hard-gated injection: re-checks user-mode AC, kernel AC, native 64-bit, and pid != self.
fn inject_dll(pid: u32) -> Result<(), String> {
    if is_anticheat_protected(pid) {
        return Err("检测到反作弊保护，已拒绝注入（避免封号）".to_string());
    }
    if let Some(vendor) = crate::overlay::kernel_anticheat_running() {
        return Err(format!(
            "检测到 {vendor} 内核反作弊正在运行，已拒绝注入（避免封号）"
        ));
    }
    if pid == std::process::id() || !crate::overlay::is_native(pid) {
        return Err("目标不是 64 位游戏进程，已拒绝注入".to_string());
    }

    let dll = resolve_overlay_dll()?;
    crate::inject::inject(pid, &dll)?;
    INJECTED_EVER.store(true, Ordering::SeqCst);
    Ok(())
}

/// Whether `corepilot_overlay.dll` may still be mapped into some running game.
/// Injection is never undone via `FreeLibrary`, so the updater renames the file aside.
pub(crate) fn dll_maybe_mapped() -> bool {
    INJECTED_EVER.load(Ordering::SeqCst)
}

/// Lowercased bare exe file names only; anything else is dropped.
fn sanitize_allow(allow: &[String]) -> HashSet<String> {
    allow
        .iter()
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| e.len() <= MAX_EXE_LEN && e.ends_with(".exe") && !e.contains(['\\', '/']))
        .take(MAX_ALLOW)
        .collect()
}

/// Push the fail-closed overlay configuration into the backend supervisor.
pub fn overlay_config(enabled: bool, allow: Vec<String>, layout_flags: Option<u32>) {
    let allow = sanitize_allow(&allow);
    if let Some(f) = layout_flags {
        LAYOUT_FLAGS.store(f, Ordering::Relaxed);
        push_layout_flags();
    }
    let cur_pid = TARGET_PID.load(Ordering::Acquire);
    let drop_target = cur_pid != 0
        && (!enabled
            || !TARGET_EXE
                .lock()
                .as_ref()
                .is_some_and(|e| allow.contains(e)));
    *CONFIG.lock() = OverlayConfig { enabled, allow };
    if drop_target {
        set_target(0, None);
        write_disabled();
        crate::desktop_osd::wake();
    }
    wake_supervisor();
}

/// Push the per-theme OSD row-color palette (packed 0xRRGGBBAA).
pub fn overlay_set_palette(row_colors: Vec<u32>) -> Result<(), String> {
    if row_colors.len() != row::COUNT {
        return Err(format!(
            "overlay_set_palette: expected {} colors, got {}",
            row::COUNT,
            row_colors.len()
        ));
    }
    let mut arr = [0u32; row::COUNT];
    arr.copy_from_slice(&row_colors);
    *ROW_COLORS.lock() = arr;
    if let Some(writer) = WRITER.lock().0.as_ref() {
        writer.write(|b| b.row_colors_rgba = arr);
    }
    Ok(())
}

/// Read-only overlay status for `pid` (or the current foreground app).
pub fn overlay_status_blocking(pid: Option<u32>) -> OverlayStatus {
    let resolved_pid = pid.unwrap_or_else(crate::fps::foreground_pid_public);
    let target = classify_target(resolved_pid);
    let mode = mode_for(&target);
    let attached = is_attached_to(resolved_pid);
    let (reason_zh, reason_en) = if attached {
        let a = api_label(target.api);
        (format!("✅ 已注入（{a}）"), format!("✅ Injected ({a})"))
    } else {
        reason_for(&target, mode)
    };
    OverlayStatus {
        reason: reason_zh.clone(),
        reason_zh,
        reason_en,
        target,
        mode,
        attached,
    }
}

pub async fn overlay_status(pid: Option<u32>) -> OverlayStatus {
    crate::win_util::run_blocking_default("overlay_status", move || overlay_status_blocking(pid))
        .await
}

/// Explicit UI attach entry point (still enforces fail-closed allowlist & AC gates).
pub async fn overlay_attach(pid: u32, layout_flags: Option<u32>) -> Result<OverlayStatus, String> {
    crate::win_util::run_blocking_err("overlay_attach", move || {
        overlay_attach_blocking(pid, layout_flags)
    })
    .await
}

pub fn overlay_attach_blocking(
    pid: u32,
    layout_flags: Option<u32>,
) -> Result<OverlayStatus, String> {
    let target = classify_target(pid);
    let mode = mode_for(&target);

    if let Some(flags) = layout_flags {
        LAYOUT_FLAGS.store(flags, Ordering::Relaxed);
        push_layout_flags();
    }

    match mode {
        OverlayMode::Inject => {
            let already = is_attached_to(pid);
            if !already {
                inject_dll(pid)?;
                set_target(pid, target.exe.clone());
            }
            crate::desktop_osd::wake();
            let a = api_label(target.api);
            Ok(OverlayStatus {
                reason: format!("✅ 已注入（{a}）"),
                reason_zh: format!("✅ 已注入（{a}）"),
                reason_en: format!("✅ Injected ({a})"),
                target,
                mode,
                attached: true,
            })
        }
        OverlayMode::Window | OverlayMode::None => {
            crate::desktop_osd::wake();
            let (reason_zh, reason_en) = reason_for(&target, mode);
            Ok(OverlayStatus {
                reason: reason_zh.clone(),
                reason_zh,
                reason_en,
                target,
                mode,
                attached: false,
            })
        }
    }
}

/// Safe detach: stops publishing for `pid` (sets `enabled = 0`); NEVER calls `FreeLibrary`.
pub async fn overlay_detach(pid: u32) -> Result<(), String> {
    clear_target_if(pid);
    write_disabled();
    crate::desktop_osd::wake();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_keeps_only_bare_exe_names() {
        let got = sanitize_allow(&[
            " Cyberpunk2077.EXE ".into(),
            r"C:\Games\x.exe".into(),
            "../evil.exe".into(),
            "notes.txt".into(),
            "eldenring.exe".into(),
        ]);
        let mut got: Vec<_> = got.into_iter().collect();
        got.sort();
        assert_eq!(got, ["cyberpunk2077.exe", "eldenring.exe"]);
    }

    #[test]
    fn fill_block_maps_osd_config() {
        let cfg = OsdConfig {
            position: OsdPosition::Free,
            free_x: 0.25,
            free_y: 0.5,
            scale: 3.0,
            metrics: vec!["fps".into(), "net.down".into()],
            ..OsdConfig::default()
        };
        let samples = HudSamples {
            metrics: Arc::new(Metrics::default()),
            sensors: Arc::new(SensorSample {
                disk_read: Some(2048),
                ..SensorSample::default()
            }),
            gpu: None,
            fps: FpsStats::default(),
        };
        let mut b = OsdSharedBlock::default();
        fill_block(&mut b, &cfg, "endfield", 1.5, &samples);
        assert_eq!((b.anchor, b.pos_x, b.pos_y), (anchor::FREE, 0.25, 0.5));
        assert_eq!(b.metric_mask, 1 | 1 << 22);
        assert_eq!(b.scale, 3.0);
        assert_eq!(b.color_rgba, 0xFEEF_00FF);
        assert_eq!(b.disk_read_bps, 2048.0);
        assert!(b.disk_write_bps.is_nan());
        assert_eq!(b.ram_used_bytes, u64::MAX);

        let cfg = OsdConfig {
            position: OsdPosition::Br,
            ..cfg
        };
        fill_block(&mut b, &cfg, "endfield", 1.0, &samples);
        assert_eq!((b.anchor, b.pos_x, b.pos_y), (anchor::BOTTOM_RIGHT, 0.0, 0.0));
    }

    #[test]
    fn nothing_is_allowed_by_default() {
        assert!(!is_allowed("cyberpunk2077.exe"));
    }

    #[test]
    fn kernel_anticheat_probe_runs() {
        let _ = crate::overlay::kernel_anticheat_running();
    }
}
