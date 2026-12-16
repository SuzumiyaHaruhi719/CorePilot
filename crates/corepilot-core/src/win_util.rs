//! Native Windows utility helpers, blocking-pool wrappers, and ported system
//! operations (formerly `src-tauri/src/commands.rs`).
//!
//! Every potentially-slow OS / hardware / disk / registry / SCM operation is
//! exposed with both a synchronous `*_blocking` implementation (for background
//! worker threads) and an `async` wrapper that dispatches onto Tokio's blocking
//! thread pool with slow-body telemetry ([`warn_slow`]).

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use sysinfo::System;

use crate::affinity;
use crate::error::{CoreError, CoreResult};
use crate::optimize::{self, CleanResult, MemDetail};
use crate::process;
use crate::state::AppState;
use crate::topology::CpuTopology;

/// Absolute path of a Windows helper tool (`reg`, `sc`, `powercfg`, …). A bare
/// name goes through `CreateProcess`'s search order, which looks in the
/// application's own directory first — and this process runs elevated, so a
/// `reg.exe` planted next to a portable install would run as admin.
pub(crate) fn system_tool(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let name = name.strip_suffix(".exe").unwrap_or(name);
    match name {
        "explorer" => root.join("explorer.exe"),
        "powershell" => root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        _ => root.join("System32").join(format!("{name}.exe")),
    }
}

/// Duration above which a blocking command body logs a warning.
const SLOW_COMMAND_WARN_MS: u128 = 100;

/// Run a command body, logging its name + duration when it exceeds its budget.
/// Zero-cost beyond one `Instant` when fast.
pub(crate) fn warn_slow<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    let started = std::time::Instant::now();
    let out = f();
    let ms = started.elapsed().as_millis();
    let budget = match name {
        "list_processes" => 1_500,
        "process_icon" => 5_000,
        _ => SLOW_COMMAND_WARN_MS,
    };
    if ms > budget {
        tracing::warn!("slow command body: {name} took {ms} ms (off the UI thread)");
    }
    out
}

/// Run a blocking body returning `Result<T, String>` on Tokio's blocking pool.
pub(crate) async fn run_blocking_err<T, F>(name: &'static str, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || warn_slow(name, f))
        .await
        .map_err(|e| format!("blocking task failed: {e}"))?
}

/// Run a blocking body returning `CoreResult<T>` on Tokio's blocking pool.
pub(crate) async fn run_blocking<T, F>(name: &'static str, f: F) -> CoreResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> CoreResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || warn_slow(name, f))
        .await
        .map_err(|e| CoreError::Msg(format!("blocking task failed: {e}")))?
}

/// Run an infallible blocking body on Tokio's blocking pool, degrading to
/// `T::default()` on panic.
pub(crate) async fn run_blocking_default<T, F>(name: &'static str, f: F) -> T
where
    T: Send + Default + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(move || warn_slow(name, f))
        .await
        .unwrap_or_default()
}

// =============================================================================
// Known folders (`%APPDATA%\com.corepilot.app` and `%USERPROFILE%\Downloads`)
// =============================================================================

#[cfg(target_os = "windows")]
fn known_folder(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    unsafe {
        let pwstr = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        s.filter(|p| !p.is_empty()).map(PathBuf::from)
    }
}

/// Resolve CorePilot's roaming app-data directory: `%APPDATA%\com.corepilot.app`.
/// Matches Tauri's `app.path().app_data_dir()` byte-for-byte so existing
/// `corepilot.store.json`, `perf-sessions/`, and `logs/` load seamlessly.
pub fn app_data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return PathBuf::from(appdata).join("com.corepilot.app");
            }
        }
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::UI::Shell::FOLDERID_RoamingAppData;
            if let Some(base) = known_folder(&FOLDERID_RoamingAppData) {
                return base.join("com.corepilot.app");
            }
        }
        PathBuf::from(".").join("com.corepilot.app")
    })
    .clone()
}

/// Resolve the user's Downloads directory via Win32 `SHGetKnownFolderPath`
/// (`FOLDERID_Downloads`), falling back to `%USERPROFILE%\Downloads`.
pub fn downloads_dir() -> CoreResult<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::Shell::FOLDERID_Downloads;
        if let Some(dir) = known_folder(&FOLDERID_Downloads) {
            return Ok(dir);
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return Ok(PathBuf::from(profile).join("Downloads"));
        }
    }
    Err(CoreError::Msg("无法定位下载文件夹".into()))
}

// =============================================================================
// Win32 window helpers
// =============================================================================

/// Class name of a window, lossy, for occlusion filtering and log lines.
#[cfg(target_os = "windows")]
pub(crate) unsafe fn class_name(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 64];
    let n = GetClassNameW(hwnd, &mut buf).max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Set whole-window opacity (30–100%) on a native Win32 HWND.
///
/// At 100% the `WS_EX_LAYERED` bit is cleared so DWM renders at full native
/// compositing speed; values below 100 are clamped to 30..=100 so the window
/// can never become invisible.
pub fn set_window_opacity(hwnd_raw: isize, pct: u8) -> CoreResult<()> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE,
            LWA_ALPHA, WS_EX_LAYERED,
        };
        if hwnd_raw != 0 {
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let pct = pct.clamp(30, 100);
            let layered = WS_EX_LAYERED.0 as isize;
            unsafe {
                let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                if pct >= 100 {
                    if ex & layered != 0 {
                        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !layered);
                    }
                } else {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | layered);
                    let alpha = (pct as u32 * 255 / 100) as u8;
                    SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA)
                        .map_err(|e| CoreError::Msg(e.to_string()))?;
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (hwnd_raw, pct);
    }
    Ok(())
}

/// Bring a Win32 window visibly to the foreground even when Windows' foreground
/// lock would reject a bare `SetForegroundWindow`. Uses the proven brief
/// topmost-pin-and-release dance from `tray.rs`.
pub fn raise_window_to_front(hwnd_raw: isize) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST,
            SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE, SW_SHOW,
        };
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
            let _ = SetForegroundWindow(hwnd);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = hwnd_raw;
    }
}

// =============================================================================
// System overview / CPU topology / affinity / process control
// =============================================================================

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub cpu_name: String,
    pub physical_cores: u32,
    pub logical_cpus: u32,
    pub ram_total: u64,
    pub os: String,
    pub vcache_ccd: Option<u32>,
    pub detection: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AffinityInfo {
    #[serde(with = "crate::serde_u64::str")]
    pub proc_mask: u64,
    #[serde(with = "crate::serde_u64::str")]
    pub sys_mask: u64,
}

static OVERVIEW_CACHE: OnceLock<Overview> = OnceLock::new();

pub fn get_topology(state: &AppState) -> CpuTopology {
    state.topo.clone()
}

/// Static hardware/OS overview, computed once and cached forever.
pub fn get_overview_blocking(state: &AppState) -> Overview {
    OVERVIEW_CACHE
        .get_or_init(|| {
            let sys = state.sys.lock();
            let cpu_name = sys
                .cpus()
                .first()
                .map(|c| c.brand().trim().to_string())
                .unwrap_or_else(|| "Unknown CPU".into());
            Overview {
                cpu_name,
                physical_cores: state.topo.physical_cores,
                logical_cpus: state.topo.logical_count,
                ram_total: sys.total_memory(),
                os: System::long_os_version().unwrap_or_default(),
                vcache_ccd: state.topo.vcache_ccd,
                detection: state.topo.detection.clone(),
            }
        })
        .clone()
}

pub async fn get_overview(state: Arc<AppState>) -> Overview {
    if let Some(cached) = OVERVIEW_CACHE.get() {
        return cached.clone();
    }
    run_blocking_default("get_overview", move || get_overview_blocking(&state)).await
}

pub fn set_affinity(pid: u32, mask: u64) -> CoreResult<()> {
    process::guard_scheduling_pid(pid)?;
    affinity::set_affinity(pid, mask)
}

pub fn get_process_affinity(pid: u32) -> CoreResult<AffinityInfo> {
    let (proc_mask, sys_mask) = affinity::get_affinity(pid)?;
    Ok(AffinityInfo {
        proc_mask,
        sys_mask,
    })
}

pub fn set_priority(pid: u32, class: u32) -> CoreResult<()> {
    process::guard_scheduling_pid(pid)?;
    affinity::set_priority(pid, class)
}

pub fn end_task(pid: u32) -> CoreResult<()> {
    process::guard_critical_pid(pid)?;
    process::kill(pid)
}

pub fn restart_task_blocking(pid: u32) -> CoreResult<()> {
    process::guard_critical_pid(pid)?;
    if crate::winsvc::list_services()?.iter().any(|s| s.pid == pid) {
        return Err(CoreError::Msg(
            "该进程承载系统服务，无法直接重启；请在「服务」页重启对应服务".into(),
        ));
    }
    let path = crate::fps::process_image_path(pid)
        .ok_or_else(|| CoreError::Msg("无法解析进程路径，无法重启".into()))?;
    // Capture the command line BEFORE the kill — it's gone with the process.
    let args = process::command_line_args(pid);
    process::kill(pid)?;
    for _ in 0..30 {
        if !crate::fps::pid_alive(pid) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let dir = std::path::Path::new(&path).parent().map(|p| p.to_path_buf());
    let mut cmd = std::process::Command::new(&path);
    cmd.args(args);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| CoreError::Msg(format!("重启失败：{e}")))
}

pub async fn restart_task(pid: u32) -> CoreResult<()> {
    run_blocking("restart_task", move || restart_task_blocking(pid)).await
}

// =============================================================================
// Memory / disk / DNS / power plan
// =============================================================================

pub fn get_memory_detail() -> CoreResult<MemDetail> {
    optimize::memory_detail()
}

pub async fn free_working_sets() -> CoreResult<()> {
    run_blocking("free_working_sets", optimize::free_working_sets).await
}

pub async fn purge_standby() -> CoreResult<()> {
    run_blocking("purge_standby", optimize::purge_standby).await
}

pub async fn clean_temp() -> CoreResult<CleanResult> {
    run_blocking("clean_temp", || Ok(optimize::clean_temp())).await
}

pub async fn flush_dns() -> CoreResult<()> {
    run_blocking("flush_dns", optimize::flush_dns).await
}

pub async fn get_power_plan() -> CoreResult<String> {
    run_blocking("get_power_plan", optimize::get_power_plan).await
}

pub async fn set_power_plan(plan: String) -> CoreResult<()> {
    run_blocking("set_power_plan", move || optimize::set_power_plan(&plan)).await
}

// =============================================================================
// Services & startup entries
// =============================================================================

pub async fn list_services() -> CoreResult<Vec<crate::winsvc::ServiceItem>> {
    run_blocking("list_services", crate::winsvc::list_services).await
}

pub async fn control_service(name: String, action: String) -> CoreResult<()> {
    run_blocking("control_service", move || {
        crate::winsvc::control_service(name, action)
    })
    .await
}

pub async fn list_startup() -> CoreResult<Vec<crate::winsvc::StartupItem>> {
    run_blocking("list_startup", crate::winsvc::list_startup).await
}

pub async fn set_startup_enabled(name: String, location: String, enabled: bool) -> CoreResult<()> {
    run_blocking("set_startup_enabled", move || {
        crate::winsvc::set_startup_enabled(name, location, enabled)
    })
    .await
}

// =============================================================================
// SMU tuning (AMD Curve Optimizer / PBO)
// =============================================================================

pub fn smu_status() -> crate::smu::SmuStatus {
    crate::smu::request_status();
    crate::smu::status()
}

pub fn smu_apply_co(ccd: i32, core: i32, margin: i32) -> bool {
    crate::smu::apply_co(ccd, core, margin).ok
}

pub fn smu_apply_co_all(margin: i32) -> bool {
    crate::smu::apply_co_all(margin).ok
}

pub fn smu_apply_limit(kind: &str, value: f64) -> bool {
    crate::smu::apply_limit(kind, value).ok
}

pub fn smu_set_scalar(scalar: i32) -> bool {
    crate::smu::set_scalar(scalar).ok
}

pub fn smu_force_stock() -> bool {
    crate::smu::force_stock_co().ok
}

/// Honest SMU reply variants returning full `{ ok, detail }` after waiting for
/// sensord's `#<id>` reply (up to 3 s).
pub fn smu_apply_co_result(ccd: i32, core: i32, margin: i32) -> crate::smu::SmuApplyResult {
    crate::smu::apply_co(ccd, core, margin)
}

pub fn smu_apply_co_all_result(margin: i32) -> crate::smu::SmuApplyResult {
    crate::smu::apply_co_all(margin)
}

pub fn smu_apply_limit_result(kind: &str, value: f64) -> crate::smu::SmuApplyResult {
    crate::smu::apply_limit(kind, value)
}

pub fn smu_set_scalar_result(scalar: i32) -> crate::smu::SmuApplyResult {
    crate::smu::set_scalar(scalar)
}

pub fn smu_force_stock_result() -> crate::smu::SmuApplyResult {
    crate::smu::force_stock_co()
}

// =============================================================================
// Shell / Explorer / External URL / File picker
// =============================================================================

pub fn reveal_in_explorer_blocking(path: &str) -> CoreResult<()> {
    reveal_in_explorer_mode_blocking(path, false)
}

pub fn reveal_in_explorer_mode_blocking(path: &str, open_folder: bool) -> CoreResult<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let p = path.trim();
        if p.is_empty() {
            return Err("该进程没有可用的文件路径（受保护/系统进程）".into());
        }
        if p.contains('"') || p.chars().any(|c| c.is_control()) {
            return Err("文件路径包含非法字符".into());
        }
        if !std::path::Path::new(p).exists() {
            return Err("文件路径不存在".into());
        }
        let arg = if open_folder && std::path::Path::new(p).is_dir() {
            format!("\"{p}\"")
        } else {
            format!("/select,\"{p}\"")
        };
        std::process::Command::new(system_tool("explorer"))
            .raw_arg(arg)
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| CoreError::Msg(format!("打开资源管理器失败: {e}")))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (path, open_folder);
        Err(CoreError::Msg("unsupported platform".into()))
    }
}

pub async fn reveal_in_explorer(path: String) -> CoreResult<()> {
    run_blocking("reveal_in_explorer", move || reveal_in_explorer_blocking(&path)).await
}

pub async fn open_folder_in_explorer(path: String) -> CoreResult<()> {
    run_blocking("reveal_in_explorer", move || {
        reveal_in_explorer_mode_blocking(&path, true)
    })
    .await
}

/// Open an external `http://` or `https://` URL in the user's default browser
/// via Win32 `ShellExecuteW`. Rejects non-HTTP(S) schemes for safety.
pub fn open_external_url_blocking(url: &str) -> CoreResult<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(CoreError::Msg("仅支持打开 http/https 链接".into()));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(CoreError::Msg("链接包含非法控制字符".into()));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let wide: Vec<u16> = std::ffi::OsStr::new(trimmed)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ret = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (ret.0 as isize) <= 32 {
            return Err(CoreError::Msg(format!(
                "无法打开链接 (ShellExecuteW={})",
                ret.0 as isize
            )));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(CoreError::Msg("unsupported platform".into()))
    }
}

pub async fn open_external_url(url: String) -> CoreResult<()> {
    run_blocking("open_external_url", move || open_external_url_blocking(&url)).await
}

/// Open a native file-open dialog for `.exe` files and return lowercased base names.
pub async fn pick_exe_files() -> Vec<String> {
    rfd::AsyncFileDialog::new()
        .set_title("选择游戏可执行文件")
        .add_filter("可执行文件", &["exe"])
        .pick_files()
        .await
        .map(|files| files.iter().map(|f| f.file_name().to_lowercase()).collect())
        .unwrap_or_default()
}

// =============================================================================
// Autostart scheduled task (elevated, zero-UAC logon start)
// =============================================================================

const AUTOSTART_TASK: &str = "CorePilotAutostart";

pub fn get_autostart_blocking() -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(system_tool("schtasks"))
            .args(["/query", "/tn", AUTOSTART_TASK])
            .creation_flags(0x0800_0000)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub async fn get_autostart() -> bool {
    run_blocking_default("get_autostart", get_autostart_blocking).await
}

#[cfg(target_os = "windows")]
fn create_autostart_task() -> CoreResult<()> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe().map_err(|e| CoreError::Msg(e.to_string()))?;
    let exe = exe.to_string_lossy().to_string();
    if exe.contains('"') {
        return Err(CoreError::Msg("可执行文件路径包含非法字符".into()));
    }
    // From XML, not `/sc onlogon /rl highest`: those flags leave the Task Scheduler's default run
    // limit of 72 h on the task, which stops a 24/7 app three days after logon, and only XML can
    // lift it (`PT0S`). Everything else is what the flags made: started at any user's logon, at
    // the highest run level, as the user who registers it.
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) => format!("\n      <UserId>{}</UserId>", esc(&format!("{d}\\{u}"))),
        _ => String::new(),
    };
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals>
    <Principal id="Author">{user}
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  </Settings>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>"{}"</Command>
    </Exec>
  </Actions>
</Task>
"#,
        esc(&exe)
    );
    // `schtasks /xml` reads a file; UTF-16 LE with its BOM, as the declaration says.
    let path = std::env::temp_dir().join(format!("corepilot-autostart-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(&path, bytes)
        .map_err(|e| CoreError::Msg(format!("创建开机自启动任务失败: {e}")))?;
    let out = std::process::Command::new(system_tool("schtasks"))
        .args(["/create", "/f", "/tn", AUTOSTART_TASK, "/xml"])
        .arg(&path)
        .creation_flags(NO_WINDOW)
        .output();
    let _ = std::fs::remove_file(&path);
    let out = out.map_err(|e| CoreError::Msg(format!("创建开机自启动任务失败: {e}")))?;
    if !out.status.success() {
        return Err(CoreError::Msg(format!(
            "创建开机自启动任务失败: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

pub fn set_autostart_blocking(enable: bool) -> CoreResult<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        if enable {
            create_autostart_task()?;
        } else {
            let out = std::process::Command::new(system_tool("schtasks"))
                .args(["/delete", "/f", "/tn", AUTOSTART_TASK])
                .creation_flags(NO_WINDOW)
                .output()
                .map_err(|e| CoreError::Msg(format!("删除开机自启动任务失败: {e}")))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                let missing = err.contains("does not exist")
                    || err.contains("cannot find")
                    || err.contains("找不到")
                    || err.contains("不存在");
                if !missing {
                    return Err(CoreError::Msg(format!(
                        "删除开机自启动任务失败: {}",
                        err.trim()
                    )));
                }
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enable;
        Ok(())
    }
}

pub async fn set_autostart(enable: bool) -> CoreResult<()> {
    run_blocking("set_autostart", move || set_autostart_blocking(enable)).await
}

/// Re-aim the autostart scheduled task at the running executable if it exists
/// and currently points elsewhere (e.g. after a per-user ↔ per-machine update).
/// Fire-and-forget on its own thread so startup never blocks.
pub fn repair_autostart_path() {
    #[cfg(target_os = "windows")]
    let _ = std::thread::Builder::new()
        .name("corepilot-autostart-repair".into())
        .spawn(|| {
            use std::os::windows::process::CommandExt;
            const NO_WINDOW: u32 = 0x0800_0000;

            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let exe = exe.to_string_lossy().to_string();

            let Ok(out) = std::process::Command::new(system_tool("schtasks"))
                .args(["/query", "/tn", AUTOSTART_TASK, "/fo", "LIST", "/v"])
                .creation_flags(NO_WINDOW)
                .output()
            else {
                return;
            };
            if !out.status.success() {
                return;
            }

            let dump = String::from_utf8_lossy(&out.stdout).to_lowercase();
            // ponytail: "72:00:00" is how the list prints the default 72 h run limit in every UI
            // language; a task made by the old `/sc onlogon` command carries it.
            let limited = dump.contains("72:00:00");
            if dump.contains(&exe.to_lowercase()) && !limited {
                return;
            }

            tracing::warn!(
                limited,
                "autostart task points elsewhere or stops after 72 h; re-creating it for {exe}"
            );
            if let Err(e) = create_autostart_task() {
                tracing::warn!("autostart re-aim failed: {e}");
            }
        });
}

/// Gives the process the priorities an app started by hand has. Call at the top of `main`, before
/// the sensor helper is spawned (a child process inherits all three).
///
/// `schtasks` cannot set a task's priority, so the Task Scheduler starts the autostart task at its
/// default, 7: CPU class below normal, I/O priority low, page priority 2, where a hand-started app
/// has normal, normal and 5 (read off the autostarted bundle, 2026-11-21). At those the UI thread
/// waits behind every other program's ordinary work, so its frames reach the compositor late and
/// are skipped, and its pages are the first Windows takes back while a game runs. A process that
/// was not started low is left alone: someone may have raised it on purpose.
pub fn restore_normal_priority() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::{
            GetCurrentProcess, GetPriorityClass, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
            IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
        };

        #[link(name = "ntdll")]
        extern "system" {
            fn NtSetInformationProcess(
                process: HANDLE,
                class: u32,
                info: *const core::ffi::c_void,
                len: u32,
            ) -> i32;
        }
        // PROCESSINFOCLASS values and their "normal" settings; neither has a Win32 setter that
        // works on a process that did not lower itself.
        const PROCESS_IO_PRIORITY: u32 = 33;
        const PROCESS_PAGE_PRIORITY: u32 = 39;
        const IO_NORMAL: u32 = 2;
        const PAGE_NORMAL: u32 = 5;

        let me = GetCurrentProcess();
        let class = GetPriorityClass(me);
        if class != BELOW_NORMAL_PRIORITY_CLASS.0 && class != IDLE_PRIORITY_CLASS.0 {
            return;
        }
        let cpu = SetPriorityClass(me, NORMAL_PRIORITY_CLASS).is_ok();
        let set = |what: u32, value: u32| {
            NtSetInformationProcess(me, what, (&value as *const u32).cast(), 4) >= 0
        };
        let io = set(PROCESS_IO_PRIORITY, IO_NORMAL);
        let page = set(PROCESS_PAGE_PRIORITY, PAGE_NORMAL);
        tracing::warn!(
            "started at low priority (class {class:#x}, the Task Scheduler's default); \
             restored normal: cpu {cpu}, io {io}, memory {page}"
        );
    }
}
