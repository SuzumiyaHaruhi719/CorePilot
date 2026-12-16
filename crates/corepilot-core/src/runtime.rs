//! Headless 24/7 `CoreRuntime` daemon.
//!
//! Owns CorePilot's multi-threaded Tokio runtime, shared [`AppState`],
//! backwards-compatible [`StoreBundle`], single-instance guard, native Win32
//! system tray + global hotkeys, and all 13 background daemon services.
//!
//! Designed for **zero UI cost when closed to tray**: the GPUI window can be
//! completely destroyed while `CoreRuntime` keeps running the fan engine,
//! affinity enforcer, GPU OC, in-game & desktop OSD, taskbar monitor, perf
//! recorder, tray icon, and global hotkeys (`Ctrl+Shift+F10`, `Ctrl+\``).

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use tokio::sync::{mpsc, Notify};

use crate::affinity::{AffinityResetReport, ManagedAffinity};
use crate::automation;
use crate::error::CoreResult;
use crate::events::{self, CoreEvent, StoreSection};
use crate::fan::FanState;
use crate::fan_autotune::io::{AutoTuneParams, AutoTuneResult};
use crate::fan_autotune::passive::{PassiveAdjustment, PassiveConfig};
use crate::gpu::GpuOcSettings;
use crate::gpu_guard::GpuOcStartupCheck;
use crate::overlay_inject::OverlayStatus;
use crate::perf_recorder::{PerfSampleOut, SessionPayload};
use crate::state::AppState;
use crate::store::{
    apply_tuned_curves, curves_diverge, game_display_name, layout_flags_from_metrics,
    osd_palette_for, osd_row_colors_rgba, to_backend_fan_configs, FanAutotuneState,
    FanProfilesState, GpuProfilesState, GroupsState, ListKind, OsdConfig, OsdTargetsState,
    PassiveLogEntry, PerfHistoryState, PerfSessionMeta, RecordTargetsState, SettingsState,
    StoreBundle, TweaksState, UiPersistState, MAX_PERF_SESSIONS,
};
use crate::updater::UpdateInfo;
use crate::win_util::Overview;

/// Commands posted from the headless daemon (tray icon, global hotkeys,
/// single-instance wakeup, perf recorder auto-report, startup update check,
/// `COREPILOT_STARTUP` env directive) to wake the GPUI foreground executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    /// Summon or focus the GPUI main window (optionally opening straight into
    /// the Orbital HUD overlay view). `source` names the sender for the log: summoning takes the
    /// focus, and a window that came up unasked could not be traced to its trigger.
    SummonMain { orbital: bool, source: &'static str },
    /// Navigate to a module tab (e.g. `"disk"`, `"monitor"`, `"settings"`).
    NavigateTab(String),
    /// Summon main window, navigate to Monitor → History, and open session `id`.
    ShowPerfReport(String),
    /// Surface the new-version update prompt inside the visible main window.
    ShowUpdatePrompt,
    /// User chose "退出 CorePilot" from the system tray menu.
    Quit,
}

/// Startup failure reason when another CorePilot instance is already running.
#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    #[error("another CorePilot instance is already running (signaled existing instance)")]
    AlreadyRunning,
    #[error("failed to initialize core runtime: {0}")]
    Init(String),
}

/// Session-only GPU OC startup block reason (mirrors `gpuOcGuard.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuOcBlock {
    pub reason: String,
    pub detail: String,
}

/// Session-only live state not persisted to `corepilot.store.json`.
#[derive(Debug, Default, Clone)]
pub struct SessionState {
    pub gpu_oc_block: Option<GpuOcBlock>,
    pub gpu_startup_error: Option<String>,
    pub fan_last_error: Option<String>,
    pub overlay_status: Option<OverlayStatus>,
    pub latest_update: Option<UpdateInfo>,
    pub pending_perf_report: Option<String>,
}

/// Embedded application `.ico` for the native Win32 system tray icon.
const TRAY_ICON_ICO: &[u8] = include_bytes!("../../../icons/icon.ico");

const UPDATE_CHECK_INTERVAL_MS: u64 = 4 * 60 * 60 * 1000;
const UPDATE_LAUNCH_DELAY: Duration = Duration::from_secs(5);

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// =============================================================================
// Single-Instance Guard (Win32 named Mutex + named Event)
// =============================================================================

#[cfg(target_os = "windows")]
struct SingleInstanceGuard {
    mutex: isize,
    event: isize,
}

#[cfg(target_os = "windows")]
impl SingleInstanceGuard {
    fn acquire(ui_tx: async_channel::Sender<UiCommand>) -> Result<Self, StartupError> {
        use windows::core::w;
        use windows::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
        };
        use windows::Win32::System::Threading::{
            CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject,
            EVENT_MODIFY_STATE, INFINITE,
        };

        unsafe {
            let mutex = CreateMutexW(None, true, w!(r"Local\CorePilot_SingleInstance"))
                .map_err(|e| StartupError::Init(format!("CreateMutexW failed: {e}")))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(mutex);
                if let Ok(ev) =
                    OpenEventW(EVENT_MODIFY_STATE, false, w!(r"Local\CorePilot_ShowMain"))
                {
                    let _ = SetEvent(ev);
                    let _ = CloseHandle(ev);
                }
                return Err(StartupError::AlreadyRunning);
            }

            let event = CreateEventW(None, false, false, w!(r"Local\CorePilot_ShowMain"))
                .map_err(|e| {
                    let _ = CloseHandle(mutex);
                    StartupError::Init(format!("CreateEventW failed: {e}"))
                })?;

            let event_raw = event.0 as isize;
            let _ = std::thread::Builder::new()
                .name("corepilot-single-inst".into())
                .spawn(move || {
                    let ev = HANDLE(event_raw as *mut c_void);
                    loop {
                        let wait = WaitForSingleObject(ev, INFINITE);
                        if crate::SHUTTING_DOWN.load(Ordering::SeqCst) {
                            break;
                        }
                        if wait == WAIT_OBJECT_0 {
                            let _ = ui_tx.send_blocking(UiCommand::SummonMain {
                                orbital: false,
                                source: "second launch",
                            });
                        } else {
                            break;
                        }
                    }
                });

            Ok(Self {
                mutex: mutex.0 as isize,
                event: event_raw,
            })
        }
    }

    fn signal_shutdown(&self) {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::SetEvent;
        if self.event != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(self.event as *mut c_void));
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        unsafe {
            if self.event != 0 {
                let _ = CloseHandle(HANDLE(self.event as *mut c_void));
            }
            if self.mutex != 0 {
                let _ = CloseHandle(HANDLE(self.mutex as *mut c_void));
            }
        }
    }
}

// =============================================================================
// Native Win32 System Tray + Global Hotkeys (`corepilot-tray` thread)
// =============================================================================

#[cfg(target_os = "windows")]
mod native_tray {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
        MOD_SHIFT, MOD_WIN, VK_OEM_3,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD,
        NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
        LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
        SetForegroundWindow, TrackPopupMenu, TranslateMessage, HICON, IDI_APPLICATION,
        LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
        TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
        WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
    };

    const WM_TRAYICON: u32 = WM_APP + 10;
    const WM_APP_TOAST: u32 = WM_APP + 11;
    const WM_APP_REBIND_HUD_HOTKEY: u32 = WM_APP + 12;
    const WM_APP_QUIT: u32 = WM_APP + 13;
    const WM_APP_REBIND_OSD_HOTKEY: u32 = WM_APP + 14;

    const TRAY_UID: u32 = 1;
    const ID_SHOW_MAIN: usize = 1001;
    const ID_SHOW_ORBITAL: usize = 1002;
    const ID_QUIT: usize = 1003;

    const HOTKEY_OSD_TOGGLE: i32 = 1;
    const HOTKEY_ORBITAL_HUD: i32 = 2;

    static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
    static TOAST_QUEUE: once_cell::sync::Lazy<Mutex<VecDeque<(String, String)>>> =
        once_cell::sync::Lazy::new(|| Mutex::new(VecDeque::new()));
    static HUD_HOTKEY_STR: once_cell::sync::Lazy<Mutex<String>> =
        once_cell::sync::Lazy::new(|| Mutex::new("Ctrl+`".to_string()));
    static OSD_HOTKEY_STR: once_cell::sync::Lazy<Mutex<String>> =
        once_cell::sync::Lazy::new(|| Mutex::new("Alt+Shift+O".to_string()));

    type OsToggleCb = Arc<dyn Fn() + Send + Sync>;

    struct TrayCtx {
        hwnd: HWND,
        hicon: HICON,
        owns_icon: bool,
        taskbar_created_msg: u32,
        ui_tx: async_channel::Sender<UiCommand>,
        on_osd_toggle: OsToggleCb,
    }

    thread_local! {
        static CTX: RefCell<Option<TrayCtx>> = const { RefCell::new(None) };
    }

    /// Parse a user hotkey string (e.g. `"Ctrl+\`"`, `"Alt+\`"`, `"Ctrl+Shift+O"`)
    /// into Win32 `(HOT_KEY_MODIFIERS, vk)`. Defaults to `Ctrl+\`` (`VK_OEM_3`).
    pub fn parse_hotkey(spec: &str) -> (HOT_KEY_MODIFIERS, u32) {
        let mut mods = MOD_NOREPEAT;
        let mut vk: Option<u32> = None;
        for part in spec.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "shift" => mods |= MOD_SHIFT,
                "alt" => mods |= MOD_ALT,
                "win" | "super" | "meta" => mods |= MOD_WIN,
                "`" | "backquote" | "tilde" | "oem3" => vk = Some(VK_OEM_3.0 as u32),
                "f1" => vk = Some(0x70),
                "f2" => vk = Some(0x71),
                "f3" => vk = Some(0x72),
                "f4" => vk = Some(0x73),
                "f5" => vk = Some(0x74),
                "f6" => vk = Some(0x75),
                "f7" => vk = Some(0x76),
                "f8" => vk = Some(0x77),
                "f9" => vk = Some(0x78),
                "f10" => vk = Some(0x79),
                "f11" => vk = Some(0x7A),
                "f12" => vk = Some(0x7B),
                "tab" => vk = Some(0x09),
                "space" => vk = Some(0x20),
                single if single.len() == 1 => {
                    let b = single.as_bytes()[0].to_ascii_uppercase();
                    if b.is_ascii_alphanumeric() {
                        vk = Some(b as u32);
                    }
                }
                _ => {}
            }
        }
        if mods == MOD_NOREPEAT {
            mods |= MOD_CONTROL;
        }
        (mods, vk.unwrap_or(VK_OEM_3.0 as u32))
    }

    /// What the Orbital HUD hotkey does. The key is registered system-wide and summoning takes the
    /// focus, so a game bound to the same keys lost its window on every press. With a game in front
    /// the press does nothing.
    pub fn hud_hotkey_command(game_in_front: bool) -> Option<UiCommand> {
        (!game_in_front).then_some(UiCommand::SummonMain {
            orbital: true,
            source: "hotkey",
        })
    }

    /// Create an `HICON` directly from embedded `.ico` bytes (zero temp files).
    unsafe fn load_embedded_ico(bytes: &[u8]) -> Option<HICON> {
        if bytes.len() < 6 {
            return None;
        }
        let icon_type = u16::from_le_bytes([bytes[2], bytes[3]]);
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        if icon_type != 1 || count == 0 || bytes.len() < 6 + count * 16 {
            return None;
        }
        // Pick the best entry near 32x32 (sharp on both 100% and 150-200% DPI trays).
        let mut best: Option<(usize, usize, i32)> = None;
        for i in 0..count {
            let base = 6 + i * 16;
            let w = if bytes[base] == 0 { 256 } else { bytes[base] as i32 };
            let size = u32::from_le_bytes([
                bytes[base + 8],
                bytes[base + 9],
                bytes[base + 10],
                bytes[base + 11],
            ]) as usize;
            let offset = u32::from_le_bytes([
                bytes[base + 12],
                bytes[base + 13],
                bytes[base + 14],
                bytes[base + 15],
            ]) as usize;
            if offset + size > bytes.len() || size == 0 {
                continue;
            }
            let score = (w - 32).abs();
            if best.is_none_or(|(_, _, bs)| score < bs) {
                best = Some((offset, size, score));
            }
        }
        let (offset, size, _) = best?;
        CreateIconFromResourceEx(
            &bytes[offset..offset + size],
            true,
            0x0003_0000,
            32,
            32,
            LR_DEFAULTCOLOR,
        )
        .ok()
    }

    fn write_wide_fixed<const N: usize>(dst: &mut [u16; N], s: &str) {
        dst.fill(0);
        for (slot, ch) in dst.iter_mut().take(N.saturating_sub(1)).zip(s.encode_utf16()) {
            *slot = ch;
        }
    }

    unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: hicon,
            ..Default::default()
        };
        write_wide_fixed(&mut nid.szTip, "CorePilot");
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }

    unsafe fn remove_tray_icon(hwnd: HWND) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }

    unsafe fn show_balloon(hwnd: HWND, title: &str, body: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        write_wide_fixed(&mut nid.szInfoTitle, title);
        write_wide_fixed(&mut nid.szInfo, body);
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }

    unsafe fn register_hud_hotkey(hwnd: HWND) {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ORBITAL_HUD);
        let spec = HUD_HOTKEY_STR.lock().clone();
        let (mods, vk) = parse_hotkey(&spec);
        if let Err(e) = RegisterHotKey(Some(hwnd), HOTKEY_ORBITAL_HUD, mods, vk) {
            tracing::warn!("tray: RegisterHotKey({spec}) failed: {e}");
        }
    }

    unsafe fn register_osd_hotkey(hwnd: HWND) {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_OSD_TOGGLE);
        let spec = OSD_HOTKEY_STR.lock().clone();
        let (mods, vk) = parse_hotkey(&spec);
        if let Err(e) = RegisterHotKey(Some(hwnd), HOTKEY_OSD_TOGGLE, mods, vk) {
            tracing::warn!("tray: RegisterHotKey(OSD {spec}) failed: {e}");
        }
    }

    unsafe fn show_context_menu(hwnd: HWND) {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, ID_SHOW_MAIN, w!("打开主界面"));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_SHOW_ORBITAL,
            w!("环形战术中枢 (Orbital)"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("退出 CorePilot"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let mut handled = false;
        CTX.with(|cell| {
            let borrow = cell.borrow();
            let Some(ctx) = borrow.as_ref() else { return };

            if msg == ctx.taskbar_created_msg && ctx.taskbar_created_msg != 0 {
                add_tray_icon(ctx.hwnd, ctx.hicon);
                handled = true;
                return;
            }

            match msg {
                WM_TRAYICON => {
                    let ev = (lparam.0 & 0xFFFF) as u32;
                    if ev == WM_LBUTTONUP {
                        let _ = ctx.ui_tx.send_blocking(UiCommand::SummonMain {
                            orbital: false,
                            source: "tray click",
                        });
                    } else if ev == WM_RBUTTONUP {
                        show_context_menu(hwnd);
                    }
                    handled = true;
                }
                WM_COMMAND => {
                    let id = wparam.0 & 0xFFFF;
                    match id {
                        ID_SHOW_MAIN => {
                            let _ = ctx.ui_tx.send_blocking(UiCommand::SummonMain {
                                orbital: false,
                                source: "tray menu",
                            });
                        }
                        ID_SHOW_ORBITAL => {
                            let _ = ctx.ui_tx.send_blocking(UiCommand::SummonMain {
                                orbital: true,
                                source: "tray menu",
                            });
                        }
                        ID_QUIT => {
                            let _ = ctx.ui_tx.send_blocking(UiCommand::Quit);
                        }
                        _ => {}
                    }
                    handled = true;
                }
                windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY => {
                    let id = wparam.0 as i32;
                    if id == HOTKEY_OSD_TOGGLE {
                        (ctx.on_osd_toggle)();
                    } else if id == HOTKEY_ORBITAL_HUD {
                        match hud_hotkey_command(crate::fps::game_in_front()) {
                            Some(cmd) => {
                                let _ = ctx.ui_tx.send_blocking(cmd);
                            }
                            // ponytail: one line a press; throttle if a game's own binding floods the log.
                            None => tracing::warn!("HUD hotkey ignored: a game is in front"),
                        }
                    }
                    handled = true;
                }
                WM_APP_TOAST => {
                    while let Some((title, body)) = TOAST_QUEUE.lock().pop_front() {
                        show_balloon(hwnd, &title, &body);
                    }
                    handled = true;
                }
                WM_APP_REBIND_HUD_HOTKEY => {
                    register_hud_hotkey(hwnd);
                    handled = true;
                }
                WM_APP_REBIND_OSD_HOTKEY => {
                    register_osd_hotkey(hwnd);
                    handled = true;
                }
                WM_APP_QUIT => {
                    let _ = DestroyWindow(hwnd);
                    handled = true;
                }
                WM_DESTROY => {
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_OSD_TOGGLE);
                    let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ORBITAL_HUD);
                    remove_tray_icon(hwnd);
                    if ctx.owns_icon && !ctx.hicon.is_invalid() {
                        let _ = DestroyIcon(ctx.hicon);
                    }
                    PostQuitMessage(0);
                    handled = true;
                }
                _ => {}
            }
        });
        if msg == WM_DESTROY {
            CTX.with(|cell| {
                cell.borrow_mut().take();
            });
        }
        if handled {
            LRESULT(0)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    pub fn start(
        ui_tx: async_channel::Sender<UiCommand>,
        initial_hud_hotkey: String,
        initial_osd_hotkey: String,
        on_osd_toggle: OsToggleCb,
    ) {
        *HUD_HOTKEY_STR.lock() = initial_hud_hotkey;
        *OSD_HOTKEY_STR.lock() = initial_osd_hotkey;
        let _ = std::thread::Builder::new()
            .name("corepilot-tray".into())
            .spawn(move || unsafe {
                let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                    .map(|h| windows::Win32::Foundation::HINSTANCE(h.0))
                    .unwrap_or_default();
                let class_name = w!("CorePilotTrayHost");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: hinstance,
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);

                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    w!("CorePilot Tray Host"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinstance),
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        tracing::warn!("tray: CreateWindowExW failed: {e}");
                        return;
                    }
                };
                TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

                let (hicon, owns_icon) = match load_embedded_ico(TRAY_ICON_ICO) {
                    Some(ic) => (ic, true),
                    None => (
                        LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
                        false,
                    ),
                };

                let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));

                CTX.with(|cell| {
                    *cell.borrow_mut() = Some(TrayCtx {
                        hwnd,
                        hicon,
                        owns_icon,
                        taskbar_created_msg,
                        ui_tx,
                        on_osd_toggle,
                    });
                });

                add_tray_icon(hwnd, hicon);

                // Register configurable global OSD toggle hotkey & Orbital HUD hotkey.
                register_osd_hotkey(hwnd);
                register_hud_hotkey(hwnd);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
    }

    pub fn show_toast(title: &str, body: &str) {
        let raw = TRAY_HWND.load(Ordering::Relaxed);
        if raw == 0 {
            return;
        }
        {
            let mut q = TOAST_QUEUE.lock();
            if q.len() >= 8 {
                q.pop_front();
            }
            q.push_back((title.to_string(), body.to_string()));
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_APP_TOAST,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }

    pub fn rebind_hud_hotkey(spec: String) {
        *HUD_HOTKEY_STR.lock() = spec;
        let raw = TRAY_HWND.load(Ordering::Relaxed);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut c_void)),
                    WM_APP_REBIND_HUD_HOTKEY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn rebind_osd_hotkey(spec: String) {
        *OSD_HOTKEY_STR.lock() = spec;
        let raw = TRAY_HWND.load(Ordering::Relaxed);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut c_void)),
                    WM_APP_REBIND_OSD_HOTKEY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn shutdown() {
        let raw = TRAY_HWND.swap(0, Ordering::SeqCst);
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
}

/// What a finished session's report may do right now: `(toast, summon the window)`. Neither while
/// a game runs: one game exiting must not interrupt the one being played. The report stays pending
/// and opens with the window.
fn report_announce(game_notify: bool, auto_show: bool, game_running: bool) -> (bool, bool) {
    (game_notify && !game_running, auto_show && !game_running)
}

// =============================================================================
// CoreRuntime
// =============================================================================

pub struct CoreRuntime {
    tokio: tokio::runtime::Runtime,
    state: Arc<AppState>,
    stores: RwLock<StoreBundle>,
    session: RwLock<SessionState>,
    ui_tx: async_channel::Sender<UiCommand>,
    ui_rx: async_channel::Receiver<UiCommand>,
    optimization_enabled: AtomicBool,
    managed_affinity: Arc<Mutex<HashMap<u32, ManagedAffinity>>>,
    affinity_wake: Arc<Notify>,
    overlay_wake: Arc<Notify>,
    automation_wake: Arc<Notify>,
    automation_generation: Arc<AtomicU64>,
    last_tbmon_digest: Mutex<String>,
    last_rec_digest: Mutex<String>,
    #[cfg(target_os = "windows")]
    single_instance: Option<SingleInstanceGuard>,
}

impl CoreRuntime {
    /// Boot CorePilot's headless 24/7 daemon runtime:
    /// 1. Waits for `--await-predecessor <pid>` (portable self-update handoff)
    /// 2. Acquires the single-instance Mutex (signaling existing instance if running)
    /// 3. Enables `SeDebugPrivilege`, cleans stale `.old` update files, repairs autostart path
    /// 4. Loads & migrates all 11 stores from `%APPDATA%\com.corepilot.app\corepilot.store.json`
    /// 5. Starts telemetry, sampler, fan engine, taskbar monitor, native desktop OSD,
    ///    in-game overlay SHM writer, perf recorder, visibility watcher, native tray + hotkeys,
    ///    and all 13 background daemon tasks!
    pub fn start() -> Result<Arc<Self>, StartupError> {
        crate::debug_log::init_logging();
        tracing::info!("CorePilot {} starting (native GPUI core)", env!("CARGO_PKG_VERSION"));

        // Portable update handoff BEFORE single-instance check.
        if let Some(pid) = crate::updater::predecessor_arg(std::env::args()) {
            tracing::info!("waiting for predecessor pid {pid} to exit before starting");
            crate::updater::await_predecessor(pid, Duration::from_secs(10));
        }

        let (ui_tx, ui_rx) = async_channel::unbounded();

        #[cfg(target_os = "windows")]
        let single_instance = SingleInstanceGuard::acquire(ui_tx.clone())?;

        if let Err(e) = crate::optimize::enable_privilege("SeDebugPrivilege") {
            tracing::warn!("failed to enable SeDebugPrivilege: {e}");
        }

        crate::updater::cleanup_stale();
        crate::win_util::repair_autostart_path();

        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(12)
            .thread_name("corepilot-tokio")
            .enable_all()
            .build()
            .map_err(|e| StartupError::Init(format!("tokio runtime build failed: {e}")))?;

        let state = Arc::new(AppState::new());
        let bundle = StoreBundle::load_from_persist();
        let initial_opt = bundle.ui.optimize_on_startup;

        let rt = Arc::new(Self {
            tokio,
            state,
            stores: RwLock::new(bundle),
            session: RwLock::new(SessionState::default()),
            ui_tx,
            ui_rx,
            optimization_enabled: AtomicBool::new(initial_opt),
            managed_affinity: Arc::new(Mutex::new(HashMap::new())),
            affinity_wake: Arc::new(Notify::new()),
            overlay_wake: Arc::new(Notify::new()),
            automation_wake: Arc::new(Notify::new()),
            automation_generation: Arc::new(AtomicU64::new(0)),
            last_tbmon_digest: Mutex::new(String::new()),
            last_rec_digest: Mutex::new(String::new()),
            #[cfg(target_os = "windows")]
            single_instance: Some(single_instance),
        });

        // Start core resident OS/hardware subsystems.
        crate::telemetry::start();
        crate::sampler::start(Arc::clone(&rt.state));
        crate::fan::start_engine();
        crate::overlay_inject::start_sampler();
        crate::taskbar_mon::start();
        crate::desktop_osd::start();
        crate::ui_visibility::start();
        crate::hitch_probe::start();
        crate::compositor_health::start();

        // Sync initial store-driven configs to all subsystems.
        rt.sync_bg_record();
        rt.sync_overlay_palette();
        rt.sync_overlay_config();
        rt.sync_taskbar_monitor();
        rt.sync_desktop_osd();
        rt.sync_perf_recorder_config();
        rt.sync_automation();

        // Start native Win32 tray icon + configurable global hotkeys (OSD toggle, Orbital HUD).
        #[cfg(target_os = "windows")]
        {
            let rt_hotkey = Arc::clone(&rt);
            let (hud_hotkey, osd_hotkey) = {
                let s = rt.stores.read();
                (s.settings.hud_hotkey.clone(), s.osd.osd_hotkey.clone())
            };
            native_tray::start(
                rt.ui_tx.clone(),
                hud_hotkey,
                osd_hotkey,
                Arc::new(move || {
                    rt_hotkey.toggle_osd_enabled();
                }),
            );
        }

        // Launch all background daemon tasks (1..13).
        rt.spawn_background_daemons();

        Ok(rt)
    }

    /// Isolated preview runtime for side-by-side visual testing (`--preview`).
    ///
    /// Skips single-instance mutex, tray icon, global hotkeys, taskbar monitor,
    /// desktop OSD, ETW capture, and startup hardware mutations so it can run
    /// safely alongside a live resident CorePilot instance without disturbing it.
    pub fn start_preview() -> Result<Arc<Self>, StartupError> {
        crate::debug_log::init_logging();
        tracing::info!("CorePilot {} starting in isolated --preview mode", env!("CARGO_PKG_VERSION"));

        let (ui_tx, ui_rx) = async_channel::unbounded();
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(8)
            .thread_name("corepilot-preview")
            .enable_all()
            .build()
            .map_err(|e| StartupError::Init(format!("tokio runtime build failed: {e}")))?;

        let state = Arc::new(AppState::new());
        let bundle = StoreBundle::load_from_persist();
        let initial_opt = bundle.ui.optimize_on_startup;

        let rt = Arc::new(Self {
            tokio,
            state,
            stores: RwLock::new(bundle),
            session: RwLock::new(SessionState::default()),
            ui_tx,
            ui_rx,
            optimization_enabled: AtomicBool::new(initial_opt),
            managed_affinity: Arc::new(Mutex::new(HashMap::new())),
            affinity_wake: Arc::new(Notify::new()),
            overlay_wake: Arc::new(Notify::new()),
            automation_wake: Arc::new(Notify::new()),
            automation_generation: Arc::new(AtomicU64::new(0)),
            last_tbmon_digest: Mutex::new(String::new()),
            last_rec_digest: Mutex::new(String::new()),
            #[cfg(target_os = "windows")]
            single_instance: None,
        });

        crate::telemetry::start();
        crate::sampler::start(Arc::clone(&rt.state));
        crate::ui_visibility::start();
        rt.sync_bg_record();
        rt.sync_automation();

        Ok(rt)
    }

    fn spawn_background_daemons(self: &Arc<Self>) {
        // --- Daemon #1: GPU OC startup guard + auto-apply ---
        {
            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                let (apply, active_profile) = {
                    let s = rt.stores.read();
                    let active = s
                        .gpu_profiles
                        .active_id
                        .as_deref()
                        .and_then(|id| s.gpu_profiles.profiles.iter().find(|p| p.id == id))
                        .cloned();
                    (s.gpu_profiles.apply_on_startup, active)
                };
                if !apply {
                    return;
                }
                let Some(profile) = active_profile else {
                    return;
                };
                let check: GpuOcStartupCheck = crate::gpu_guard::gpu_oc_startup_check().await;
                if check.blocked {
                    rt.session.write().gpu_oc_block = Some(GpuOcBlock {
                        reason: check.reason,
                        detail: check.detail,
                    });
                    events::publish(CoreEvent::GpuStartupStatusChanged);
                    return;
                }
                if let Err(msg) = crate::gpu::gpu_oc_apply(profile.settings).await {
                    rt.session.write().gpu_startup_error = Some(format!("「{}」: {msg}", profile.name));
                    events::publish(CoreEvent::GpuStartupStatusChanged);
                }
            });
        }

        // --- Daemon #2: Fan startup auto-apply + 5s retry ---
        {
            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                let should_apply = rt.stores.read().fan_profiles.apply_on_startup;
                if !should_apply {
                    return;
                }
                rt.push_fan_configs_now();
                tokio::time::sleep(Duration::from_secs(5)).await;
                if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    return;
                }
                if rt.stores.read().fan_profiles.apply_on_startup {
                    rt.push_fan_configs_now();
                }
            });
        }

        // --- Daemon #3: Fan passive learning auto-arm + lossless adjustment handler ---
        {
            let (passive_tx, mut passive_rx) = mpsc::unbounded_channel::<PassiveAdjustment>();
            crate::fan_autotune::passive::set_passive_callback(Some(Arc::new(move |adj| {
                let _ = passive_tx.send(adj);
            })));
            self.configure_fan_passive();

            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                while let Some(adj) = passive_rx.recv().await {
                    if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                        break;
                    }
                    let should_push = {
                        let mut bundle = rt.stores.write();
                        if !bundle.fan_autotune.passive_enabled
                            || bundle.fan_autotune.passive_paused
                            || bundle.fan_autotune.result.is_none()
                        {
                            false
                        } else {
                            let (cpu_src, gpu_src) = bundle
                                .fan_autotune
                                .result
                                .as_ref()
                                .map(|r| (r.cpu_source_id.clone(), r.gpu_source_id.clone()))
                                .unwrap_or((None, None));
                            apply_tuned_curves(
                                &mut bundle.fan_profiles,
                                &adj.curves,
                                cpu_src.as_deref(),
                                gpu_src.as_deref(),
                            );
                            if let Some(res) = bundle.fan_autotune.result.as_mut() {
                                res.curves = adj.curves.clone();
                            }
                            bundle.fan_autotune.passive_log.insert(
                                0,
                                PassiveLogEntry {
                                    at_ms: now_epoch_ms() as f64,
                                    axis: adj.axis.clone(),
                                    delta_c: adj.delta_c,
                                    median_residual_c: adj.median_residual_c,
                                },
                            );
                            bundle.fan_autotune.passive_log.truncate(20);
                            let _ = bundle.save_fan_profiles();
                            let _ = bundle.save_fan_autotune();
                            true
                        }
                    };
                    if should_push {
                        rt.push_fan_configs_now();
                        events::publish(CoreEvent::StoreChanged(StoreSection::FanProfiles));
                        events::publish(CoreEvent::StoreChanged(StoreSection::FanAutotune));
                    }
                }
            });
        }

        // --- Daemon #5: Affinity Enforcer (5s lightweight TH32CS_SNAPPROCESS loop,
        // zero PDH/sysinfo/TH32CS_SNAPTHREAD, priority-signature tracking, auto-restore on disable) ---
        {
            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                let logical = rt.state.topo.logical_count.clamp(1, 64);
                let full_mask: u64 = if logical >= 64 {
                    u64::MAX
                } else {
                    (1u64 << logical) - 1
                };
                // Track last applied `(mask, priority)` signature per PID so editing a
                // group's priority re-applies immediately without redundant Win32 writes.
                let mut applied_sigs: HashMap<u32, (u64, Option<u32>)> = HashMap::new();

                loop {
                    if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                        break;
                    }
                    let enabled = rt.optimization_enabled.load(Ordering::Relaxed);
                    let groups = rt.stores.read().groups.groups.clone();
                    let has_patterns = groups.iter().any(|g| !g.patterns.is_empty());

                    if !enabled || !has_patterns {
                        let to_restore: Vec<(u32, ManagedAffinity)> = {
                            let mut managed = rt.managed_affinity.lock();
                            managed.drain().collect()
                        };
                        let group_patterns: HashSet<String> = groups
                            .iter()
                            .flat_map(|g| g.patterns.iter().map(|p| p.to_lowercase()))
                            .collect();
                        let any_prio = groups.iter().any(|g| g.priority.is_some());
                        let had_work = !to_restore.is_empty() || !applied_sigs.is_empty();
                        applied_sigs.clear();

                        if had_work {
                            let report = tokio::task::spawn_blocking(move || {
                                let mut r = crate::affinity::restore_managed_affinities(&to_restore);
                                let extra =
                                    crate::affinity::restore_group_members(&group_patterns, any_prio);
                                r.restored += extra.restored;
                                r.failed += extra.failed;
                                r
                            })
                            .await
                            .unwrap_or_default();
                            events::publish(CoreEvent::AffinityRestored {
                                restored: report.restored,
                                failed: report.failed,
                            });
                            if rt.optimization_enabled.load(Ordering::Relaxed)
                                && !crate::SHUTTING_DOWN.load(Ordering::Relaxed)
                            {
                                continue;
                            }
                        }
                        rt.affinity_wake.notified().await;
                        continue;
                    }

                    let prev_sigs = applied_sigs.clone();
                    let outcome = tokio::task::spawn_blocking(move || {
                        let procs = crate::affinity::enumerate_pids_lightweight();
                        let live: HashSet<u32> = procs.iter().map(|(pid, _)| *pid).collect();
                        let mut newly_applied: Vec<(u32, ManagedAffinity, (u64, Option<u32>))> =
                            Vec::new();

                        for (pid, name_lc) in procs {
                            let Some(group) = groups
                                .iter()
                                .find(|g| g.patterns.iter().any(|pat| pat.eq_ignore_ascii_case(&name_lc)))
                            else {
                                continue;
                            };
                            let mask = if group.mask == 0 { full_mask } else { group.mask };
                            let sig = (mask, group.priority);
                            let same_sig = prev_sigs.get(&pid) == Some(&sig);
                            if same_sig {
                                // Cheap single-handle drift check only for matched rule PIDs.
                                if let Ok((cur_mask, _)) = crate::affinity::get_affinity(pid) {
                                    if cur_mask == mask {
                                        continue;
                                    }
                                } else {
                                    continue;
                                }
                            }
                            if crate::win_util::set_affinity(pid, mask).is_ok() {
                                let changed_prio = group.priority.is_some_and(|prio| {
                                    prio != 0x20 && crate::win_util::set_priority(pid, prio).is_ok()
                                });
                                newly_applied.push((
                                    pid,
                                    ManagedAffinity {
                                        name_lc,
                                        reset_priority: changed_prio,
                                    },
                                    sig,
                                ));
                            }
                        }
                        (live, newly_applied)
                    })
                    .await
                    .ok();

                    if let Some((live, newly_applied)) = outcome {
                        applied_sigs.retain(|pid, _| live.contains(pid));
                        let mut managed = rt.managed_affinity.lock();
                        managed.retain(|pid, _| live.contains(pid));
                        for (pid, rec, sig) in newly_applied {
                            applied_sigs.insert(pid, sig);
                            managed
                                .entry(pid)
                                .and_modify(|e| {
                                    e.name_lc = rec.name_lc.clone();
                                    e.reset_priority |= rec.reset_priority;
                                })
                                .or_insert(rec);
                        }
                    }

                    if !rt.optimization_enabled.load(Ordering::Relaxed) {
                        continue;
                    }

                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        _ = rt.affinity_wake.notified() => {}
                    }
                }
            });
        }

        // --- Daemon #6: Perf Recorder lossless save + prune + orphan sweep + toast + autoShowReport ---
        {
            let (sess_tx, mut sess_rx) = mpsc::unbounded_channel::<SessionPayload>();
            crate::perf_recorder::start_recorder(
                Arc::clone(&self.state),
                Arc::new(move |payload| {
                    let _ = sess_tx.send(payload);
                }),
            );

            // NOTE: Never run destructive orphan-sweep on startup (P0 #2) — `origin/main`
            // stores self-contained `{id,meta,summary,samples}` files directly in `perf-sessions/`.

            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                while let Some(payload) = sess_rx.recv().await {
                    if payload.samples.is_empty() {
                        continue;
                    }
                    let id = uuid::Uuid::new_v4().to_string();

                    let samples_json = serde_json::to_string(&payload.samples);
                    let save_ok = match samples_json {
                        Ok(json) => crate::persist::perf_session_save(id.clone(), json)
                            .await
                            .is_ok(),
                        Err(_) => false,
                    };

                    let display_name = game_display_name(&payload.meta.exe);
                    let meta = PerfSessionMeta {
                        id: id.clone(),
                        exe: payload.meta.exe,
                        name: display_name.clone(),
                        path: payload.meta.path,
                        started_at: payload.meta.started_at,
                        ended_at: payload.meta.ended_at,
                        duration_sec: payload.meta.duration_sec,
                        cpu_name: payload.meta.cpu_name,
                        gpu_name: payload.meta.gpu_name,
                        refresh_hz: None,
                        summary: payload.summary,
                        samples: if save_ok { None } else { Some(payload.samples) },
                    };

                    let (dropped_ids, game_notify, auto_show_report, is_en) = {
                        let mut bundle = rt.stores.write();
                        bundle.perf_history.sessions.insert(0, meta.clone());
                        let dropped: Vec<String> =
                            if bundle.perf_history.sessions.len() > MAX_PERF_SESSIONS {
                                bundle
                                    .perf_history
                                    .sessions
                                    .drain(MAX_PERF_SESSIONS..)
                                    .map(|s| s.id)
                                    .collect()
                            } else {
                                Vec::new()
                            };
                        let _ = bundle.save_perf_history();
                        (
                            dropped,
                            bundle.settings.game_notify,
                            bundle.settings.auto_show_report,
                            bundle.settings.language.eq_ignore_ascii_case("en"),
                        )
                    };

                    for old_id in dropped_ids {
                        let _ = crate::persist::perf_session_delete(old_id).await;
                    }

                    events::publish(CoreEvent::PerfSessionSaved(Box::new(meta)));
                    events::publish(CoreEvent::StoreChanged(StoreSection::PerfHistory));

                    let (toast, summon) =
                        report_announce(game_notify, auto_show_report, crate::fps::game_running());
                    if toast {
                        let body = if is_en {
                            format!("{display_name} performance report generated")
                        } else {
                            format!("{display_name} 性能报告已生成")
                        };
                        rt.show_toast("CorePilot", &body);
                    }
                    if auto_show_report {
                        rt.session.write().pending_perf_report = Some(id.clone());
                        if summon {
                            let _ = rt.ui_tx.send(UiCommand::ShowPerfReport(id)).await;
                        }
                    }
                }
            });
        }

        // --- Daemon #7: In-Game Overlay status broadcaster (0 CPU when disabled or occluded) ---
        // Note: `overlay_inject::start_sampler()` owns the fail-closed 1 Hz injection decision
        // and allowlist/WoW64/kernel-AC safety gates; this task only mirrors read-only status
        // to visible UI views.
        {
            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                loop {
                    if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                        break;
                    }
                    let inject_on = rt.stores.read().osd.inject;
                    if !inject_on {
                        if rt.session.read().overlay_status.is_some() {
                            rt.session.write().overlay_status = None;
                            events::publish(CoreEvent::OverlayStatusChanged(None));
                        }
                        rt.overlay_wake.notified().await;
                        continue;
                    }

                    if !crate::ui_visibility::ui_occluded() {
                        let published = crate::overlay_inject::overlay_status(None).await;
                        let changed = {
                            let mut sess = rt.session.write();
                            if sess.overlay_status.as_ref() == Some(&published) {
                                false
                            } else {
                                sess.overlay_status = Some(published.clone());
                                true
                            }
                        };
                        if changed {
                            events::publish(CoreEvent::OverlayStatusChanged(Some(published)));
                        }
                    }

                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                        _ = rt.overlay_wake.notified() => {}
                    }
                }
            });
        }

        // --- Daemon #12: Startup auto-update check (5s delay, 4h cooldown) ---
        {
            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                tokio::time::sleep(UPDATE_LAUNCH_DELAY).await;
                if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    return;
                }
                let (auto_check, last_check, skipped) = {
                    let s = &rt.stores.read().settings;
                    (
                        s.auto_check_updates,
                        s.last_update_check,
                        s.skipped_version.clone(),
                    )
                };
                let now = now_epoch_ms();
                if !auto_check || now.saturating_sub(last_check) < UPDATE_CHECK_INTERVAL_MS {
                    return;
                }
                let Ok(info) = crate::updater::update_check().await else {
                    return;
                };
                {
                    let mut b = rt.stores.write();
                    b.settings.last_update_check = now_epoch_ms();
                    let _ = b.save_settings();
                }
                rt.session.write().latest_update = Some(info.clone());

                if !info.available {
                    return;
                }
                let Some(ref latest) = info.latest_version else {
                    return;
                };
                if skipped.as_deref() == Some(latest.as_str()) || info.game_foreground {
                    return;
                }
                let visible = !crate::ui_visibility::main_hidden();
                if visible {
                    let _ = rt.ui_tx.send(UiCommand::ShowUpdatePrompt).await;
                } else {
                    rt.show_toast(
                        "CorePilot",
                        &format!("新版本 {latest} 可用 — 打开 CorePilot 查看。"),
                    );
                }
            });
        }

        // --- Daemon #13: COREPILOT_STARTUP env directive ---
        if let Some(directive) = crate::disk_scan::startup_directive() {
            if directive.to_lowercase().starts_with("disk") {
                let _ = self.ui_tx.send_blocking(UiCommand::NavigateTab("disk".into()));
            }
        }

        // --- Daemon #14: 24/7 Background Cron Scheduler & Memory-Leak Watcher ---
        // Zero CPU spin when all jobs are disabled (parks on `automation_wake`).
        {
            let rt = Arc::clone(self);
            self.tokio.spawn(async move {
                let mut last_leak = std::time::Instant::now()
                    .checked_sub(Duration::from_secs(120))
                    .unwrap_or_else(std::time::Instant::now);
                let mut last_cond = std::time::Instant::now();

                loop {
                    if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                        break;
                    }
                    let (any_enabled, any_cond, leak_enabled) = automation::active_summary();
                    if !any_enabled {
                        rt.automation_wake.notified().await;
                        continue;
                    }

                    let need_leak = leak_enabled && last_leak.elapsed() >= Duration::from_secs(60);
                    let need_cond = any_cond && last_cond.elapsed() >= automation::COND_CHECK;
                    if need_leak {
                        last_leak = std::time::Instant::now();
                    }
                    if need_cond {
                        last_cond = std::time::Instant::now();
                    }

                    let (records, deferred_by_game) = tokio::task::spawn_blocking(move || {
                        automation::tick_once(need_leak, need_cond)
                    })
                    .await
                    .unwrap_or_default();

                    if !records.is_empty() {
                        rt.automation_generation.fetch_add(1, Ordering::Release);
                        let notify_on = rt.stores.read().settings.game_notify;
                        for rec in &records {
                            if notify_on && rec.task == "leak_alert" && rec.ok {
                                rt.show_toast("CorePilot", &rec.detail);
                            }
                            events::publish(CoreEvent::AutomationRun(rec.clone()));
                        }
                    }

                    // Dynamic sleep: back off 20s when due jobs are deferred by an active game
                    // (zero 1s busy-looping while gaming), 5s when ISLC conditional check is active,
                    // otherwise exact next due seconds capped at 60s.
                    let sleep_secs = if deferred_by_game {
                        20
                    } else if any_cond {
                        5
                    } else {
                        let next_due = automation::seconds_until_next_due().unwrap_or(60);
                        let leak_rem = if leak_enabled {
                            60u64.saturating_sub(last_leak.elapsed().as_secs()).max(1)
                        } else {
                            u64::MAX
                        };
                        next_due.min(leak_rem).clamp(1, 60)
                    };

                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(sleep_secs)) => {}
                        _ = rt.automation_wake.notified() => {}
                    }
                }
            });
        }
    }

    // =========================================================================
    // Public channels, lifecycle & visibility hooks for `corepilot-ui`
    // =========================================================================

    pub fn ui_commands(&self) -> async_channel::Receiver<UiCommand> {
        self.ui_rx.clone()
    }

    pub fn send_ui_command(&self, cmd: UiCommand) {
        let _ = self.ui_tx.send_blocking(cmd);
    }

    pub fn subscribe_events(&self) -> tokio::sync::broadcast::Receiver<CoreEvent> {
        events::subscribe()
    }

    pub fn tokio_handle(&self) -> tokio::runtime::Handle {
        self.tokio.handle().clone()
    }

    pub fn app_state(&self) -> Arc<AppState> {
        Arc::clone(&self.state)
    }

    pub fn overview(&self) -> Overview {
        crate::win_util::get_overview_blocking(&self.state)
    }

    pub fn session_state(&self) -> SessionState {
        self.session.read().clone()
    }

    pub fn clear_gpu_oc_block(&self) {
        self.session.write().gpu_oc_block = None;
        events::publish(CoreEvent::GpuStartupStatusChanged);
    }

    pub fn clear_gpu_startup_error(&self) {
        self.session.write().gpu_startup_error = None;
        events::publish(CoreEvent::GpuStartupStatusChanged);
    }

    pub fn clear_fan_error(&self) {
        self.session.write().fan_last_error = None;
    }

    pub fn take_pending_perf_report(&self) -> Option<String> {
        self.session.write().pending_perf_report.take()
    }

    /// Call right after the GPUI window is created/opened.
    pub fn note_window_opened(&self, hwnd: isize) {
        crate::ui_visibility::set_main_hwnd(hwnd);
        crate::ui_visibility::set_main_hidden(false);
        crate::sampler::wake();
        let opacity = self.stores.read().settings.window_opacity;
        if opacity < 100 && hwnd != 0 {
            let _ = crate::win_util::set_window_opacity(hwnd, opacity);
        }
    }

    /// Call on GPUI window focus edge.
    pub fn note_window_focused(&self, focused: bool) {
        crate::ui_visibility::note_focus(focused);
        if focused {
            crate::sampler::wake();
        }
    }

    /// Call when closing the GPUI window to the system tray (destroying the
    /// GPUI window frees 100% of UI GPU/CPU; this drops `sensord` to idle
    /// cadence immediately and releases transient UI/scan/process caches off-thread).
    pub fn note_window_closed_to_tray(&self) {
        crate::ui_visibility::set_main_hwnd(0);
        crate::ui_visibility::set_main_hidden(true);
        let state = Arc::clone(&self.state);
        self.tokio.spawn_blocking(move || {
            crate::disk_scan::disk_scan_clear_finished();
            crate::process::clear_tray_caches();
            crate::process_icon::clear_cache();
            crate::sampler::clear_proc_snapshot();
            // Release cached ~700 sysinfo::Process entries while keeping CPU delta baseline.
            let mut fresh = sysinfo::System::new();
            fresh.refresh_cpu_all();
            fresh.refresh_memory();
            *state.sys.lock() = fresh;
        });
    }

    pub fn show_toast(&self, title: &str, body: &str) {
        #[cfg(target_os = "windows")]
        native_tray::show_toast(title, body);
        #[cfg(not(target_os = "windows"))]
        let _ = (title, body);
    }

    // =========================================================================
    // Store accessors & transactional mutators (with automatic daemon sync)
    // =========================================================================

    pub fn store_snapshot(&self) -> StoreBundle {
        self.stores.read().clone()
    }

    pub fn settings(&self) -> SettingsState {
        self.stores.read().settings.clone()
    }

    pub fn update_settings(&self, f: impl FnOnce(&mut SettingsState)) {
        let (old_hotkey, new_hotkey) = {
            let mut b = self.stores.write();
            let old = b.settings.hud_hotkey.clone();
            f(&mut b.settings);
            let new = b.settings.hud_hotkey.clone();
            let _ = b.save_settings();
            (old, new)
        };
        self.sync_bg_record();
        self.sync_overlay_palette();
        self.sync_taskbar_monitor();
        self.sync_desktop_osd();
        self.sync_perf_recorder_config();
        self.sync_automation();
        #[cfg(target_os = "windows")]
        if old_hotkey != new_hotkey {
            native_tray::rebind_hud_hotkey(new_hotkey);
        }
        events::publish(CoreEvent::StoreChanged(StoreSection::Settings));
    }

    pub fn groups(&self) -> GroupsState {
        self.stores.read().groups.clone()
    }

    pub fn update_groups(&self, f: impl FnOnce(&mut GroupsState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.groups);
            let _ = b.save_groups();
        }
        self.affinity_wake.notify_one();
        events::publish(CoreEvent::StoreChanged(StoreSection::Groups));
    }

    pub fn optimization_enabled(&self) -> bool {
        self.optimization_enabled.load(Ordering::Relaxed)
    }

    pub fn set_optimization_enabled(&self, enabled: bool) {
        self.optimization_enabled.store(enabled, Ordering::Relaxed);
        self.affinity_wake.notify_one();
        events::publish(CoreEvent::StoreChanged(StoreSection::Ui));
    }

    /// Record a PID whose affinity/priority was mutated while core scheduling is
    /// active so disabling the scheduler cleanly restores it to full cores.
    pub fn record_managed_affinity(&self, pid: u32, name_lc: String, reset_priority: bool) {
        if !self.optimization_enabled.load(Ordering::Relaxed) {
            return;
        }
        let mut managed = self.managed_affinity.lock();
        managed
            .entry(pid)
            .and_modify(|e| {
                e.name_lc = name_lc.clone();
                e.reset_priority |= reset_priority;
            })
            .or_insert(ManagedAffinity {
                name_lc,
                reset_priority,
            });
    }

    /// Pause core scheduling (if active) and restore every accessible
    /// non-critical process with a restricted CPU affinity back to all cores
    /// (`sys_mask`) off the UI thread. Returns `(was_scheduler_enabled, report)`.
    pub async fn reset_all_affinities(&self) -> (bool, AffinityResetReport) {
        let was_enabled = self.optimization_enabled.swap(false, Ordering::Relaxed);
        let priority_reset_pids: HashMap<u32, String> = {
            let mut managed = self.managed_affinity.lock();
            managed
                .drain()
                .filter_map(|(pid, rec)| rec.reset_priority.then_some((pid, rec.name_lc)))
                .collect()
        };
        if was_enabled {
            self.affinity_wake.notify_one();
            events::publish(CoreEvent::StoreChanged(StoreSection::Ui));
        }
        let report = self
            .tokio
            .spawn_blocking(move || {
                crate::affinity::reset_all_restricted_affinities(&priority_reset_pids)
            })
            .await
            .unwrap_or_default();
        (was_enabled, report)
    }

    pub fn osd_config(&self) -> OsdConfig {
        self.stores.read().osd.clone()
    }

    pub fn update_osd(&self, f: impl FnOnce(&mut OsdConfig)) {
        let (old_hotkey, new_hotkey) = {
            let mut b = self.stores.write();
            let old = b.osd.osd_hotkey.clone();
            f(&mut b.osd);
            let new = b.osd.osd_hotkey.clone();
            let _ = b.save_osd();
            (old, new)
        };
        self.sync_overlay_config();
        self.sync_taskbar_monitor();
        self.sync_desktop_osd();
        self.overlay_wake.notify_one();
        #[cfg(target_os = "windows")]
        if old_hotkey != new_hotkey {
            native_tray::rebind_osd_hotkey(new_hotkey);
        }
        events::publish(CoreEvent::StoreChanged(StoreSection::Osd));
    }

    pub fn toggle_osd_enabled(&self) {
        self.update_osd(|o| o.enabled = !o.enabled);
    }

    pub fn osd_targets(&self) -> OsdTargetsState {
        self.stores.read().osd_targets.clone()
    }

    pub fn update_osd_targets(&self, f: impl FnOnce(&mut OsdTargetsState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.osd_targets);
            let _ = b.save_osd_targets();
        }
        self.sync_desktop_osd();
        self.sync_perf_recorder_config();
        events::publish(CoreEvent::StoreChanged(StoreSection::OsdTargets));
    }

    pub fn record_targets(&self) -> RecordTargetsState {
        self.stores.read().record_targets.clone()
    }

    pub fn update_record_targets(&self, f: impl FnOnce(&mut RecordTargetsState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.record_targets);
            let _ = b.save_record_targets();
        }
        self.sync_perf_recorder_config();
        events::publish(CoreEvent::StoreChanged(StoreSection::RecordTargets));
    }

    pub fn perf_history(&self) -> PerfHistoryState {
        self.stores.read().perf_history.clone()
    }

    pub fn remove_perf_session(&self, id: &str) {
        {
            let mut b = self.stores.write();
            b.perf_history.sessions.retain(|s| s.id != id);
            let _ = b.save_perf_history();
        }
        let id_owned = id.to_string();
        self.tokio.spawn(async move {
            let _ = crate::persist::perf_session_delete(id_owned).await;
        });
        events::publish(CoreEvent::StoreChanged(StoreSection::PerfHistory));
    }

    pub fn clear_perf_history(&self) {
        {
            let mut b = self.stores.write();
            b.perf_history.sessions.clear();
            let _ = b.save_perf_history();
        }
        self.tokio.spawn(async move {
            let _ = crate::persist::perf_session_delete_all().await;
        });
        events::publish(CoreEvent::StoreChanged(StoreSection::PerfHistory));
    }

    /// Lazily load a perf session's ~1200-point sample array off the UI thread.
    pub async fn load_perf_session_samples(&self, id: String) -> Vec<PerfSampleOut> {
        // Check legacy inline fallback first (in case v1→v2 file split hadn't succeeded).
        if let Some(inline) = self
            .stores
            .read()
            .perf_history
            .sessions
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.samples.clone())
        {
            return inline;
        }
        let Some(raw) = crate::persist::perf_session_load(id).await else {
            return Vec::new();
        };
        crate::store::parse_perf_session_samples(&raw)
    }

    pub fn fan_profiles(&self) -> FanProfilesState {
        self.stores.read().fan_profiles.clone()
    }

    /// Update fan profiles, persist, pause passive learning if user hand-edited
    /// curves away from the tuned curves, and optionally push immediately to the
    /// fan engine.
    pub fn update_fan_profiles(&self, push_to_engine: bool, f: impl FnOnce(&mut FanProfilesState)) {
        let diverged = {
            let mut b = self.stores.write();
            f(&mut b.fan_profiles);
            let _ = b.save_fan_profiles();
            if b.fan_autotune.passive_enabled && !b.fan_autotune.passive_paused {
                b.fan_autotune
                    .result
                    .as_ref()
                    .is_some_and(|r| curves_diverge(&b.fan_profiles.configs, &r.curves))
            } else {
                false
            }
        };
        if diverged {
            self.stores.write().fan_autotune.passive_paused = true;
            self.configure_fan_passive();
            events::publish(CoreEvent::StoreChanged(StoreSection::FanAutotune));
        }
        if push_to_engine {
            self.push_fan_configs_now();
        }
        events::publish(CoreEvent::StoreChanged(StoreSection::FanProfiles));
    }

    /// The page's "apply now" / "send again": every board duty is sent afresh, also the
    /// ones the engine believes are already in force.
    pub fn resend_fan_configs(&self) {
        crate::fan::forget_applied();
        self.push_fan_configs_now();
    }

    pub fn push_fan_configs_now(&self) {
        let cfgs = to_backend_fan_configs(&self.stores.read().fan_profiles.configs);
        match crate::fan::fan_set_config(cfgs) {
            Ok(()) => self.session.write().fan_last_error = None,
            Err(e) => self.session.write().fan_last_error = Some(e.to_string()),
        }
    }

    pub fn fan_autotune(&self) -> FanAutotuneState {
        self.stores.read().fan_autotune.clone()
    }

    pub fn update_fan_autotune(&self, f: impl FnOnce(&mut FanAutotuneState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.fan_autotune);
            let _ = b.save_fan_autotune();
        }
        self.configure_fan_passive();
        events::publish(CoreEvent::StoreChanged(StoreSection::FanAutotune));
    }

    pub fn configure_fan_passive(&self) {
        let cfg = {
            let at = &self.stores.read().fan_autotune;
            if !at.passive_enabled || at.passive_paused {
                None
            } else {
                at.result.as_ref().map(|r| PassiveConfig {
                    enabled: true,
                    params: at.params.clone(),
                    model: r.model,
                    model_gpu: r.model_gpu,
                    calibrations: r.calibrations.clone(),
                    p_design: r.p_design,
                    p_design_gpu: r.p_design_gpu,
                })
            }
        };
        crate::fan_autotune::passive::fan_passive_configure(cfg);
    }

    pub fn gpu_profiles(&self) -> GpuProfilesState {
        self.stores.read().gpu_profiles.clone()
    }

    pub fn update_gpu_profiles(&self, f: impl FnOnce(&mut GpuProfilesState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.gpu_profiles);
            let _ = b.save_gpu_profiles();
        }
        events::publish(CoreEvent::StoreChanged(StoreSection::GpuProfiles));
    }

    pub fn tweaks(&self) -> TweaksState {
        self.stores.read().tweaks.clone()
    }

    pub fn update_tweaks(&self, f: impl FnOnce(&mut TweaksState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.tweaks);
            let _ = b.save_tweaks();
        }
        events::publish(CoreEvent::StoreChanged(StoreSection::Tweaks));
    }

    pub fn ui_prefs(&self) -> UiPersistState {
        self.stores.read().ui.clone()
    }

    pub fn update_ui_prefs(&self, f: impl FnOnce(&mut UiPersistState)) {
        {
            let mut b = self.stores.write();
            f(&mut b.ui);
            let _ = b.save_ui();
        }
        events::publish(CoreEvent::StoreChanged(StoreSection::Ui));
    }

    // =========================================================================
    // Convenience async wrappers running on `CoreRuntime`'s Tokio executor
    // =========================================================================

    pub fn spawn_bg<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.tokio.spawn(fut)
    }

    pub async fn sleep(&self, dur: Duration) {
        let _ = self.tokio.spawn(tokio::time::sleep(dur)).await;
    }

    pub async fn fan_info(&self) -> FanState {
        crate::fan::fan_info().await
    }

    pub async fn fan_autotune_start(&self, params: AutoTuneParams) -> CoreResult<AutoTuneResult> {
        crate::fan_autotune::fan_autotune_start(params).await
    }

    pub async fn gpu_apply(&self, settings: GpuOcSettings) -> Result<(), String> {
        crate::gpu::gpu_oc_apply(settings).await
    }

    pub async fn gpu_reset(&self) -> Result<(), String> {
        crate::gpu::gpu_oc_reset().await
    }

    // =========================================================================
    // Background Automation (Cron) / Memory-Leak Watcher / Memory Lists / Reaper
    // =========================================================================

    pub fn automation_generation(&self) -> u64 {
        self.automation_generation.load(Ordering::Acquire)
    }

    pub async fn automation_status(&self) -> automation::AutoStatus {
        self.tokio
            .spawn_blocking(automation::automation_status_blocking)
            .await
            .unwrap_or_default()
    }

    pub async fn leak_report(&self) -> automation::LeakReport {
        self.tokio
            .spawn_blocking(automation::leak_report_now)
            .await
            .unwrap_or_default()
    }

    pub async fn run_automation_job_now(&self, job_id: String) -> Option<automation::RunRecord> {
        let rec = self
            .tokio
            .spawn_blocking(move || automation::run_job_by_id_now(&job_id))
            .await
            .ok()
            .flatten();
        if let Some(ref r) = rec {
            self.automation_generation.fetch_add(1, Ordering::Release);
            events::publish(CoreEvent::AutomationRun(r.clone()));
        }
        rec
    }

    pub async fn memory_breakdown(&self) -> Option<automation::MemoryBreakdown> {
        self.tokio
            .spawn_blocking(automation::memory_breakdown)
            .await
            .ok()
            .flatten()
    }

    pub async fn flush_modified_list(&self) -> CoreResult<()> {
        self.tokio
            .spawn_blocking(crate::optimize::flush_modified)
            .await
            .map_err(|e| crate::error::CoreError::Msg(format!("blocking task failed: {e}")))?
    }

    pub async fn reap_leftovers(&self) -> CoreResult<crate::optimize::ReapResult> {
        self.tokio
            .spawn_blocking(crate::optimize::reap_leftovers)
            .await
            .map_err(|e| crate::error::CoreError::Msg(format!("blocking task failed: {e}")))?
    }

    pub async fn compositor_capture(
        &self,
        secs: u64,
    ) -> crate::compositor_health::CompositorReport {
        crate::win_util::run_blocking_default("compositor_capture", move || {
            crate::compositor_health::capture(std::time::Duration::from_secs(secs.clamp(5, 120)))
        })
        .await
    }

    // =========================================================================
    // Internal subsystem config synchronizers (deduped)
    // =========================================================================

    fn sync_bg_record(&self) {
        let on = self.stores.read().settings.bg_record;
        crate::sampler::set_bg_record(on);
    }

    fn sync_overlay_palette(&self) {
        let style = self.stores.read().settings.theme_style.clone();
        let _ = crate::overlay_inject::overlay_set_palette(osd_row_colors_rgba(&style));
    }

    fn sync_overlay_config(&self) {
        let (inject, allow, flags) = {
            let osd = &self.stores.read().osd;
            (
                osd.inject,
                osd.inject_allow.clone(),
                layout_flags_from_metrics(&osd.metrics),
            )
        };
        crate::overlay_inject::overlay_config(inject, allow, Some(flags));
    }

    fn sync_desktop_osd(&self) {
        let (cfg, targets, theme_style) = {
            let b = self.stores.read();
            (
                b.osd.clone(),
                b.osd_targets.targets.clone(),
                b.settings.theme_style.clone(),
            )
        };
        crate::desktop_osd::update_config(cfg, targets, theme_style);
        crate::sidecar::refresh_interval();
    }

    fn sync_taskbar_monitor(&self) {
        let (osd, theme_style) = {
            let b = self.stores.read();
            (b.osd.clone(), b.settings.theme_style.clone())
        };
        let pal = osd_palette_for(&theme_style);
        let theme_fps = osd.tb_theme_fps.as_deref().unwrap_or(pal.fps);
        let theme_cpu = osd.tb_theme_cpu.as_deref().unwrap_or(pal.cpu);
        let theme_gpu = osd.tb_theme_gpu.as_deref().unwrap_or(pal.gpu);
        let theme_mem = osd.tb_theme_mem.as_deref().unwrap_or(pal.mem);
        let theme_disk = osd.tb_theme_disk.as_deref().unwrap_or(pal.disk);
        let theme_net = osd.tb_theme_net.as_deref().unwrap_or(pal.net);
        let digest = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}|{}|{}|{}|{}|{}|{}",
            osd.tb_enabled,
            osd.tb_single_line,
            osd.tb_bar_position,
            osd.tb_offset,
            osd.tb_custom_layout,
            osd.tb_size,
            osd.tb_bold,
            osd.tb_item_space,
            osd.tb_inner_space,
            osd.tb_padding,
            osd.tb_colors_enabled,
            osd.tb_bg,
            osd.tb_label,
            osd.tb_safe,
            osd.tb_warn,
            osd.tb_crit,
            theme_style,
            osd.tb_warn_load,
            osd.tb_crit_load,
            osd.tb_warn_temp,
            osd.tb_crit_temp,
            osd.tb_metrics,
            theme_fps,
            theme_cpu,
            theme_gpu,
            theme_mem,
            theme_disk,
            theme_net,
        );
        {
            let mut last = self.last_tbmon_digest.lock();
            if *last == digest {
                return;
            }
            *last = digest;
        }
        crate::taskbar_mon::tbmon_config(
            osd.tb_enabled,
            osd.tb_single_line,
            osd.tb_bar_position,
            osd.tb_offset,
            osd.tb_custom_layout,
            osd.tb_size,
            osd.tb_bold,
            osd.tb_item_space,
            osd.tb_inner_space,
            osd.tb_padding,
            osd.tb_colors_enabled,
            osd.tb_bg,
            osd.tb_label,
            osd.tb_safe,
            osd.tb_warn,
            osd.tb_crit,
            theme_fps.to_string(),
            theme_cpu.to_string(),
            theme_gpu.to_string(),
            theme_mem.to_string(),
            theme_disk.to_string(),
            theme_net.to_string(),
            osd.tb_warn_load,
            osd.tb_crit_load,
            osd.tb_warn_temp,
            osd.tb_crit_temp,
            osd.tb_metrics,
        );
        crate::sidecar::refresh_interval();
    }

    fn sync_perf_recorder_config(&self) {
        let (enabled, white, black, osd_white) = {
            let b = self.stores.read();
            let white: Vec<String> = b
                .record_targets
                .targets
                .iter()
                .filter(|t| t.list == ListKind::White)
                .map(|t| t.name.clone())
                .collect();
            let black: Vec<String> = b
                .record_targets
                .targets
                .iter()
                .filter(|t| t.list == ListKind::Black)
                .map(|t| t.name.clone())
                .collect();
            let osd_white: Vec<String> = b
                .osd_targets
                .targets
                .iter()
                .filter(|t| t.list == ListKind::White)
                .map(|t| t.name.clone())
                .collect();
            (b.settings.perf_recording, white, black, osd_white)
        };
        let digest = format!("{enabled}|{white:?}|{black:?}|{osd_white:?}");
        {
            let mut last = self.last_rec_digest.lock();
            if *last == digest {
                return;
            }
            *last = digest;
        }
        crate::perf_recorder::perf_recorder_config(enabled, white, black, osd_white);
    }

    fn sync_automation(&self) {
        let jobs = self.stores.read().settings.automation.clone();
        automation::automation_config(jobs);
        self.automation_generation.fetch_add(1, Ordering::Release);
        self.automation_wake.notify_one();
    }

    /// Graceful full-process teardown:
    /// raises `SHUTTING_DOWN`, removes native tray icon + global hotkeys,
    /// closes native desktop OSD, hands all fans back to BIOS (`autoall`),
    /// tears down `sensord` + ETW + overlay SHM, and flushes `persist.rs`.
    pub fn shutdown(&self) {
        crate::SHUTTING_DOWN.store(true, Ordering::SeqCst);
        self.affinity_wake.notify_waiters();
        self.overlay_wake.notify_waiters();
        self.automation_wake.notify_waiters();
        crate::sampler::wake();
        crate::telemetry::wake();
        crate::gpu::wake();
        crate::perf_recorder::wake_recorder();

        #[cfg(target_os = "windows")]
        let is_preview = self.single_instance.is_none();
        #[cfg(not(target_os = "windows"))]
        let is_preview = false;

        #[cfg(target_os = "windows")]
        {
            if let Some(ref guard) = self.single_instance {
                guard.signal_shutdown();
            }
            if !is_preview {
                native_tray::shutdown();
            }
        }
        if !is_preview {
            crate::taskbar_mon::shutdown();
            crate::desktop_osd::shutdown();
            crate::fan_autotune::passive::set_passive_callback(None);
            crate::updater::shutdown_teardown();
        }
        crate::persist::shutdown();
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::native_tray::parse_hotkey;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_OEM_3,
    };

    #[test]
    fn hotkey_parser_handles_default_and_custom_combos() {
        assert_eq!(
            parse_hotkey("Ctrl+`"),
            (MOD_CONTROL | MOD_NOREPEAT, VK_OEM_3.0 as u32)
        );
        assert_eq!(
            parse_hotkey("Ctrl+Shift+O"),
            (MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, b'O' as u32)
        );
        assert_eq!(
            parse_hotkey("Alt+F9"),
            (MOD_ALT | MOD_NOREPEAT, 0x78)
        );
    }

    #[test]
    fn hud_hotkey_does_nothing_while_a_game_is_in_front() {
        use super::{native_tray::hud_hotkey_command, UiCommand};
        assert_eq!(hud_hotkey_command(true), None);
        assert_eq!(
            hud_hotkey_command(false),
            Some(UiCommand::SummonMain {
                orbital: true,
                source: "hotkey"
            })
        );
    }

    #[test]
    fn a_finished_report_stays_quiet_while_a_game_runs() {
        use super::report_announce;
        // DCS exits while War Thunder is played: no toast over it, no window in front of it.
        assert_eq!(report_announce(true, true, true), (false, false));
        // Nothing running: both, each by its own setting.
        assert_eq!(report_announce(true, true, false), (true, true));
        assert_eq!(report_announce(false, true, false), (false, true));
        assert_eq!(report_announce(true, false, false), (true, false));
    }
}
