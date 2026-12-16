//! Read-only compositor-health diagnostic probe (DWM bloat + NVIDIA Overlay GPU-memory leak).
//!
//! Samples `dwm.exe` and `NVIDIA Overlay.exe` / `NVIDIA Share.exe` using native NT queries,
//! PDH `\GPU Process Memory(*)` counters (unclamped — readings above adapter VRAM are the
//! leak signal), DWM composition timing, and monitor refresh rates.
//!
//! Strictly read-only: never terminates, suspends, reprioritizes, or injects into any process.
//! Slow probes (PDH + per-process handle snapshots) are skipped while a game is in the
//! foreground (`fps::foreground_info_now().is_game`) and never run more often than every 5 min
//! in the background. On-demand [`capture`] runs all probes explicitly on a blocking worker.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Once};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA,
};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION};

// =============================================================================
// Public API
// =============================================================================

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcGpu {
    pub pid: u32,
    pub name: String,
    pub dedicated_mb: Option<f64>,
    pub shared_mb: Option<f64>,
    pub threads: u32,
    pub handles: u32,
    pub private_mb: f64,
    pub working_set_mb: f64,
    pub cpu_pct: Option<f64>,
    /// Top 12 object types by count (desc); for `dwm.exe` the 3 named DWM/DXGK types are always included.
    pub handle_types: Option<Vec<(String, u32)>>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotThread {
    pub tid: u32,
    pub priority: i32,
    pub cpu_pct_of_core: f64,
    pub ctx_per_s: f64,
    pub ms_per_switch: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeTotal {
    pub name: String,
    pub objects: u32,
    pub handles: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdicts {
    pub overlay_leak: bool,
    pub dwm_vram_bloat: bool,
    pub dwm_handle_bloat: bool,
    pub dwm_cpu_bound: bool,
    pub likely_cause: &'static str,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositorReport {
    pub taken_unix_ms: u64,
    pub window_s: f64,
    pub uptime_s: u64,
    pub dwm: Option<ProcGpu>,
    pub dwm_age_s: Option<u64>,
    pub dwm_hot: Option<HotThread>,
    pub dwm_ded_growth_mb_per_min: Option<f64>,
    pub composed_fps: Option<f64>,
    pub refresh_hz: Option<f64>,
    pub dwm_timing_call_ms: Option<f64>,
    pub overlay: Vec<ProcGpu>,
    pub overlay_ded_growth_mb_per_min: Option<f64>,
    pub system_type_totals: Vec<TypeTotal>,
    pub gpu_process_count: Option<u32>,
    pub gpu_3d_pct: Option<f64>,
    pub monitors_hz: Vec<u32>,
    pub vram_age_s: Option<u64>,
    pub verdicts: Verdicts,
    pub cost_ms: f64,
    pub pdh_cost_ms: Option<f64>,
}

// =============================================================================
// Constants & thresholds
// =============================================================================

const BYTES_PER_MB: f64 = 1024.0 * 1024.0;
const TICKS_PER_MS: f64 = 10_000.0;
const TICKS_PER_SEC: f64 = 10_000_000.0;
const TICKS_PER_SEC_U64: u64 = 10_000_000;

const PDH_SUCCESS: u32 = 0;
/// Win32 `pdh.h` `PDH_FMT_NOCAP100` (`0x00008000`), not exported by `windows 0.62`.
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;

const SYS_PROC_INIT_BYTES: usize = 1024 * 1024;
const OTHER_NT_INIT_BYTES: usize = 256 * 1024;
const NT_GROW_PAD_BYTES: usize = 64 * 1024;
const NT_MAX_TRIES: usize = 6;
const NT_MAX_BUF_BYTES: usize = 128 * 1024 * 1024;

const SYSTEM_PROCESS_INFORMATION: i32 = 5;
const PROCESS_HANDLE_INFORMATION: i32 = 51;
const OBJECT_TYPES_INFORMATION: i32 = 3;

const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004u32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC0000023u32 as i32;

const STARTUP_DELAY: Duration = Duration::from_secs(90);
const FAST_INTERVAL: Duration = Duration::from_secs(60);
const BG_WINDOW: Duration = Duration::from_secs(2);
const SLOW_EVERY_TICKS: u64 = 5;
const MIN_SLOW_GAP: Duration = Duration::from_secs(5 * 60);
const MONITORS_TTL: Duration = Duration::from_secs(10 * 60);
const WARN_SUMMARY_INTERVAL: Duration = Duration::from_secs(30 * 60);
const OK_SUMMARY_INTERVAL: Duration = Duration::from_secs(60 * 60);
const DWM_TIMING_STALL_MS: f64 = 50.0;

const HISTORY_CAP: usize = 72; // 6 h at 5 min
const FAST_WINDOW_CAP: usize = 12;
const TOP_HANDLE_TYPES: usize = 12;

const TRACKED_TYPES: [&str; 3] = [
    "Composition",
    "DxgkSharedResource",
    "DxgkCompositionObject",
];

// Verdict thresholds.
const OVERLAY_DED_ABS_MB: f64 = 8192.0; // first guess from one machine (2026-11-21); tune with data
const OVERLAY_SLOPE_MB_PER_MIN: f64 = 20.0; // first guess from one machine (2026-11-21); tune with data
const DWM_DED_ABS_MB: f64 = 6144.0; // first guess from one machine (2026-11-21); tune with data
const DWM_SLOPE_MB_PER_MIN: f64 = 30.0; // first guess from one machine (2026-11-21); tune with data
const SLOPE_MIN_SPAN_MS: u64 = 30 * 60 * 1000; // first guess from one machine (2026-11-21); tune with data
const SLOPE_MIN_SAMPLES: usize = 6; // first guess from one machine (2026-11-21); tune with data
const SLOPE_MIN_POS_DELTA_FRAC: f64 = 0.80; // first guess from one machine (2026-11-21); tune with data
const DWM_HANDLE_ABS: u32 = 1000; // first guess from one machine (2026-11-21); tune with data
const DWM_HANDLE_MIN_FLOOR: u32 = 300; // first guess from one machine (2026-11-21); tune with data
const DWM_HANDLE_MULT: u32 = 3; // first guess from one machine (2026-11-21); tune with data
const DWM_CPU_BOUND_WINDOWS: usize = 3; // first guess from one machine (2026-11-21); tune with data
const DWM_CPU_BOUND_MS_PER_SWITCH: f64 = 4.0; // first guess from one machine (2026-11-21); tune with data
const DWM_CPU_BOUND_CPU_PCT: f64 = 40.0; // first guess from one machine (2026-11-21); tune with data

// =============================================================================
// Native ntdll FFI & x64 layouts (phnt)
// =============================================================================

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: i32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
    fn NtQueryInformationProcess(
        h: HANDLE,
        class: i32,
        info: *mut c_void,
        len: u32,
        ret: *mut u32,
    ) -> i32;
    fn NtQueryObject(h: HANDLE, class: i32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SysProc {
    next_entry_offset: u32,
    number_of_threads: u32,
    _working_set_private_size: i64,
    _hard_fault_count: u32,
    _number_of_threads_high_watermark: u32,
    _cycle_time: u64,
    create_time: i64,
    _user_time: i64,
    _kernel_time: i64,
    image_name: UnicodeString,
    _base_priority: i32,
    unique_process_id: usize,
    _inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
    _unique_process_key: usize,
    _peak_virtual_size: usize,
    _virtual_size: usize,
    _page_fault_count: u32,
    _peak_working_set_size: usize,
    working_set_size: usize,
    _quota_peak_paged_pool_usage: usize,
    _quota_paged_pool_usage: usize,
    _quota_peak_non_paged_pool_usage: usize,
    _quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    _peak_pagefile_usage: usize,
    _private_page_count: usize,
    _io_counters: [i64; 6],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SysThread {
    kernel_time: i64,
    user_time: i64,
    _create_time: i64,
    _wait_time: u32,
    _start_address: usize,
    _client_id_process: usize,
    client_id_thread: usize,
    priority: i32,
    _base_priority: i32,
    context_switches: u32,
    _thread_state: u32,
    _wait_reason: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ObjectTypeInfo {
    type_name: UnicodeString,
    total_number_of_objects: u32,
    total_number_of_handles: u32,
    _stats: [u32; 11],
    _generic_mapping: [u32; 4],
    _valid_access_mask: u32,
    _security_required: u8,
    _maintain_handle_count: u8,
    type_index: u8,
    _reserved_byte: u8,
    _pool_type: u32,
    _default_paged_pool_charge: u32,
    _default_non_paged_pool_charge: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessHandleSnapshotHeader {
    number_of_handles: usize,
    _reserved: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessHandleEntry {
    _handle_value: usize,
    _handle_count: usize,
    _pointer_count: usize,
    _granted_access: u32,
    object_type_index: u32,
    _handle_attributes: u32,
    _reserved: u32,
}

const _: () = assert!(std::mem::size_of::<SysProc>() == 0x100);
const _: () = assert!(std::mem::offset_of!(SysProc, image_name) == 0x38);
const _: () = assert!(std::mem::offset_of!(SysProc, unique_process_id) == 0x50);
const _: () = assert!(std::mem::offset_of!(SysProc, handle_count) == 0x60);
const _: () = assert!(std::mem::offset_of!(SysProc, session_id) == 0x64);
const _: () = assert!(std::mem::offset_of!(SysProc, working_set_size) == 0x90);
const _: () = assert!(std::mem::offset_of!(SysProc, pagefile_usage) == 0xB8);

const _: () = assert!(std::mem::size_of::<SysThread>() == 0x50);
const _: () = assert!(std::mem::offset_of!(SysThread, client_id_thread) == 0x30);
const _: () = assert!(std::mem::offset_of!(SysThread, priority) == 0x38);
const _: () = assert!(std::mem::offset_of!(SysThread, context_switches) == 0x40);

const _: () = assert!(std::mem::size_of::<ObjectTypeInfo>() == 0x68);
const _: () = assert!(std::mem::offset_of!(ObjectTypeInfo, total_number_of_objects) == 0x10);
const _: () = assert!(std::mem::offset_of!(ObjectTypeInfo, total_number_of_handles) == 0x14);
const _: () = assert!(std::mem::offset_of!(ObjectTypeInfo, type_index) == 0x5A);

const _: () = assert!(std::mem::size_of::<ProcessHandleSnapshotHeader>() == 16);
const _: () = assert!(std::mem::size_of::<ProcessHandleEntry>() == 40);

/// Closes an `OpenProcess` handle on every exit path.
struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned process handle opened by `OpenProcess`.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Grow-and-retry helper for `NtQuery*` APIs backed by an 8-byte aligned `Vec<u64>`.
fn query_nt_growing<F>(buf: &mut Vec<u64>, init_bytes: usize, mut call: F) -> Result<usize, i32>
where
    F: FnMut(*mut c_void, u32, *mut u32) -> i32,
{
    if buf.is_empty() {
        buf.resize(init_bytes.div_ceil(8), 0);
    }
    let mut last_status = 0i32;
    for _ in 0..NT_MAX_TRIES {
        let len_bytes = (buf.len() * 8).min(u32::MAX as usize) as u32;
        let mut ret = 0u32;
        let status = call(buf.as_mut_ptr().cast::<c_void>(), len_bytes, &mut ret);
        if status >= 0 {
            let used = if ret > 0 {
                (ret as usize).min(buf.len() * 8)
            } else {
                buf.len() * 8
            };
            return Ok(used);
        }
        last_status = status;
        if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
            let next_bytes = (ret as usize)
                .max((len_bytes as usize).saturating_mul(2))
                .saturating_add(NT_GROW_PAD_BYTES)
                .min(NT_MAX_BUF_BYTES);
            let next_words = next_bytes.div_ceil(8);
            if next_words <= buf.len() {
                break;
            }
            buf.resize(next_words, 0);
        } else {
            return Err(status);
        }
    }
    Err(last_status)
}

fn view_bytes(buf: &[u64], used_bytes: usize) -> &[u8] {
    let clamped = used_bytes.min(buf.len() * 8);
    // SAFETY: `buf` is an initialized `&[u64]`, so its first `clamped <= buf.len() * 8` bytes
    // are initialized, contiguous, and valid to read as `&[u8]`.
    unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), clamped) }
}

fn align_up(v: usize, align: usize) -> Option<usize> {
    let rem = v % align;
    if rem == 0 {
        Some(v)
    } else {
        v.checked_add(align - rem)
    }
}

/// Decode a UTF-16LE byte slice of even length into a `String`.
fn decode_utf16_bytes(slice: &[u8]) -> String {
    let units: Vec<u16> = slice
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Return the bounded UTF-16LE byte slice inside `buf` referenced by `us`, if valid.
fn unicode_slice_in_buf(buf: &[u8], us: UnicodeString) -> Option<&[u8]> {
    let byte_len = (us.length as usize) & !1;
    if us.buffer.is_null() || byte_len == 0 {
        return None;
    }
    let base = buf.as_ptr() as usize;
    let end = base.saturating_add(buf.len());
    let ptr = us.buffer as usize;
    if ptr < base {
        return None;
    }
    let ptr_end = ptr.checked_add(byte_len)?;
    if ptr_end > end {
        return None;
    }
    let rel = ptr - base;
    Some(&buf[rel..rel + byte_len])
}

/// Bounds-check that `us.buffer` points inside `buf` for `us.length` bytes and decode it.
fn read_unicode_in_buf(buf: &[u8], us: UnicodeString) -> String {
    unicode_slice_in_buf(buf, us)
        .map(decode_utf16_bytes)
        .unwrap_or_default()
}

fn eq_utf16le_ascii_ignore_case(bytes: &[u8], ascii: &str) -> bool {
    if bytes.len() != ascii.len() * 2 {
        return false;
    }
    bytes.chunks_exact(2).zip(ascii.bytes()).all(|(c, a)| {
        let u = u16::from_le_bytes([c[0], c[1]]);
        u <= 0x7F && (u as u8).eq_ignore_ascii_case(&a)
    })
}

fn is_target_utf16le(bytes: &[u8]) -> bool {
    eq_utf16le_ascii_ignore_case(bytes, "dwm.exe")
        || eq_utf16le_ascii_ignore_case(bytes, "NVIDIA Overlay.exe")
        || eq_utf16le_ascii_ignore_case(bytes, "NVIDIA Share.exe")
}

// =============================================================================
// Data source A: SystemProcessInformation
// =============================================================================

#[derive(Debug, Clone)]
struct RawThread {
    tid: u32,
    priority: i32,
    cpu_100ns: i64,
    context_switches: u32,
}

#[derive(Debug, Clone)]
struct RawProc {
    pid: u32,
    name: String,
    threads_count: u32,
    handle_count: u32,
    session_id: u32,
    create_time: i64,
    pagefile_usage: usize,
    working_set_size: usize,
    threads: Vec<RawThread>,
}

fn is_dwm_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("dwm.exe")
}

fn is_overlay_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("NVIDIA Overlay.exe") || name.eq_ignore_ascii_case("NVIDIA Share.exe")
}

/// Parse `SystemProcessInformation` bytes, extracting only processes of interest (`dwm.exe`,
/// `NVIDIA Overlay.exe`, `NVIDIA Share.exe`). Every pointer/offset is bounds-checked.
fn parse_process_table(bytes: &[u8]) -> Vec<RawProc> {
    let mut out = Vec::new();
    let mut off = 0usize;
    let proc_size = std::mem::size_of::<SysProc>();
    let thread_size = std::mem::size_of::<SysThread>();

    while let Some(entry_end) = off.checked_add(proc_size) {
        if entry_end > bytes.len() {
            break;
        }
        // SAFETY: `off..off + proc_size` is within `bytes`; `read_unaligned` needs no alignment.
        let p = unsafe { bytes.as_ptr().add(off).cast::<SysProc>().read_unaligned() };

        if let Some(name_slice) = unicode_slice_in_buf(bytes, p.image_name).filter(|s| is_target_utf16le(s)) {
            let name = decode_utf16_bytes(name_slice);
            let max_threads = (bytes.len() - entry_end) / thread_size;
            let count = (p.number_of_threads as usize).min(max_threads);
            let mut threads = Vec::with_capacity(count);
            for i in 0..count {
                let Some(t_off) = entry_end.checked_add(i * thread_size) else {
                    break;
                };
                if t_off + thread_size > bytes.len() {
                    break;
                }
                // SAFETY: `t_off..t_off + thread_size` is within `bytes`.
                let t = unsafe { bytes.as_ptr().add(t_off).cast::<SysThread>().read_unaligned() };
                threads.push(RawThread {
                    tid: t.client_id_thread as u32,
                    priority: t.priority,
                    cpu_100ns: t.kernel_time.saturating_add(t.user_time),
                    context_switches: t.context_switches,
                });
            }
            out.push(RawProc {
                pid: p.unique_process_id as u32,
                name,
                threads_count: p.number_of_threads,
                handle_count: p.handle_count,
                session_id: p.session_id,
                create_time: p.create_time,
                pagefile_usage: p.pagefile_usage,
                working_set_size: p.working_set_size,
                threads,
            });
        }

        if p.next_entry_offset == 0 {
            break;
        }
        let Some(next) = off.checked_add(p.next_entry_offset as usize) else {
            break;
        };
        if next <= off || next >= bytes.len() {
            break;
        }
        off = next;
    }

    out
}

fn query_process_table(buf: &mut Vec<u64>) -> Vec<RawProc> {
    let used = match query_nt_growing(buf, SYS_PROC_INIT_BYTES, |ptr, len, ret| {
        // SAFETY: `ptr` points to `len` writable bytes backed by `buf`, and `ret` is valid.
        unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, ptr, len, ret) }
    }) {
        Ok(u) => u,
        Err(st) => {
            tracing::debug!("compositor health: NtQuerySystemInformation(5) failed: 0x{st:08x}");
            return Vec::new();
        }
    };
    parse_process_table(view_bytes(buf, used))
}

struct TargetProcs {
    dwm: Option<RawProc>,
    overlay: Vec<RawProc>,
}

fn select_targets(procs: Vec<RawProc>, active_session: u32) -> TargetProcs {
    let mut dwms = Vec::new();
    let mut overlay = Vec::new();
    for p in procs {
        if is_dwm_name(&p.name) {
            dwms.push(p);
        } else if is_overlay_name(&p.name) {
            overlay.push(p);
        }
    }
    dwms.sort_by_key(|p| (p.session_id != active_session, p.pid));
    overlay.sort_by_key(|p| p.pid);
    TargetProcs {
        dwm: dwms.into_iter().next(),
        overlay,
    }
}

fn active_console_session_id() -> u32 {
    // SAFETY: `WTSGetActiveConsoleSessionId` takes no arguments and is thread-safe.
    unsafe { WTSGetActiveConsoleSessionId() }
}

// =============================================================================
// Data source B: PDH \GPU Process Memory(*) (Dedicated + Shared, UNCLAMPED)
// =============================================================================

/// Parse the integer PID from a PDH `\GPU Process Memory` instance name such as
/// `pid_2704_luid_0x00000000_0x0000D1B5_phys_0`.
fn pid_of_instance(instance: &str) -> Option<u32> {
    let rest = instance.strip_prefix("pid_")?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<u32>().ok()
}

struct GpuMemSample {
    dedicated_bytes: HashMap<u32, f64>,
    shared_bytes: HashMap<u32, f64>,
    gpu_process_count: u32,
    cost_ms: f64,
}

struct GpuMemPdh {
    query: PDH_HQUERY,
    dedicated: PDH_HCOUNTER,
    shared: PDH_HCOUNTER,
    scratch: Vec<u64>,
}

impl Drop for GpuMemPdh {
    fn drop(&mut self) {
        // SAFETY: `self.query` is an owned PDH query handle opened by `PdhOpenQueryW`.
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

impl GpuMemPdh {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: Opening a fresh local PDH query with out-pointer `&mut query`.
        let rc = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if rc != PDH_SUCCESS {
            tracing::debug!("compositor health: PdhOpenQueryW failed: 0x{rc:08x}");
            return None;
        }

        let ded_path: Vec<u16> = r"\GPU Process Memory(*)\Dedicated Usage"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut dedicated = PDH_HCOUNTER::default();
        // SAFETY: `query` is open and `ded_path` is NUL-terminated UTF-16.
        let rc = unsafe { PdhAddEnglishCounterW(query, PCWSTR(ded_path.as_ptr()), 0, &mut dedicated) };
        if rc != PDH_SUCCESS {
            tracing::debug!("compositor health: PdhAddEnglishCounterW(Dedicated) failed: 0x{rc:08x}");
            // SAFETY: Close `query` so it never leaks on early return.
            unsafe {
                let _ = PdhCloseQuery(query);
            }
            return None;
        }

        let sh_path: Vec<u16> = r"\GPU Process Memory(*)\Shared Usage"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut shared = PDH_HCOUNTER::default();
        // SAFETY: `query` is open and `sh_path` is NUL-terminated UTF-16.
        let rc = unsafe { PdhAddEnglishCounterW(query, PCWSTR(sh_path.as_ptr()), 0, &mut shared) };
        if rc != PDH_SUCCESS {
            tracing::debug!("compositor health: PdhAddEnglishCounterW(Shared) failed: 0x{rc:08x}");
            // SAFETY: Close `query` so it never leaks on early return.
            unsafe {
                let _ = PdhCloseQuery(query);
            }
            return None;
        }

        Some(Self {
            query,
            dedicated,
            shared,
            scratch: Vec::new(),
        })
    }

    fn read_counter_by_pid(&mut self, ctr: PDH_HCOUNTER) -> Option<HashMap<u32, f64>> {
        let flags = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100);
        for _ in 0..3 {
            let mut size = 0u32;
            let mut count = 0u32;
            // SAFETY: First-pass size query with `None` buffer.
            let rc =
                unsafe { PdhGetFormattedCounterArrayW(ctr, flags, &mut size, &mut count, None) };
            if rc == PDH_SUCCESS && size == 0 {
                return Some(HashMap::new());
            }
            if rc != PDH_MORE_DATA || size == 0 {
                return None;
            }
            let words = (size as usize).div_ceil(8);
            if self.scratch.len() < words {
                self.scratch.resize(words, 0);
            }
            let mut buf_size = (self.scratch.len() * 8).min(u32::MAX as usize) as u32;
            let items_ptr = self.scratch.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            // SAFETY: `self.scratch` is 8-byte aligned and at least `buf_size >= size` bytes long.
            let rc = unsafe {
                PdhGetFormattedCounterArrayW(ctr, flags, &mut buf_size, &mut count, Some(items_ptr))
            };
            if rc == PDH_MORE_DATA {
                continue;
            }
            if rc != PDH_SUCCESS {
                return None;
            }
            let max_items = (self.scratch.len() * 8) / std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let item_count = (count as usize).min(max_items);
            // SAFETY: `PdhGetFormattedCounterArrayW` populated `item_count` valid items inside `self.scratch`.
            let items = unsafe { std::slice::from_raw_parts(items_ptr, item_count) };
            let mut map = HashMap::new();
            for item in items {
                if item.FmtValue.CStatus != PDH_SUCCESS || item.szName.is_null() {
                    continue;
                }
                // SAFETY: `PDH_FMT_DOUBLE` populates `Anonymous.doubleValue`.
                let value = unsafe { item.FmtValue.Anonymous.doubleValue };
                if !value.is_finite() || value < 0.0 {
                    continue;
                }
                // SAFETY: `item.szName` is a NUL-terminated UTF-16 string written by PDH inside `self.scratch`.
                let Ok(name) = (unsafe { item.szName.to_string() }) else {
                    continue;
                };
                if let Some(pid) = pid_of_instance(&name) {
                    *map.entry(pid).or_insert(0.0) += value;
                }
            }
            return Some(map);
        }
        None
    }

    fn collect(&mut self) -> Option<GpuMemSample> {
        let started = Instant::now();
        // SAFETY: `self.query` is a valid, open PDH query.
        let rc = unsafe { PdhCollectQueryData(self.query) };
        if rc != PDH_SUCCESS {
            tracing::debug!("compositor health: PdhCollectQueryData failed: 0x{rc:08x}");
            return None;
        }
        let dedicated_bytes = self.read_counter_by_pid(self.dedicated)?;
        let shared_bytes = self.read_counter_by_pid(self.shared)?;
        let gpu_process_count = dedicated_bytes.values().filter(|&&b| b > 0.0).count() as u32;
        let cost_ms = started.elapsed().as_secs_f64() * 1000.0;
        Some(GpuMemSample {
            dedicated_bytes,
            shared_bytes,
            gpu_process_count,
            cost_ms,
        })
    }
}

// =============================================================================
// Data source C: Handle counts by object type
// =============================================================================

struct ObjectTypesCache {
    index_to_name: HashMap<u32, String>,
    system_totals: Vec<TypeTotal>,
    buf: Vec<u64>,
}

impl ObjectTypesCache {
    fn new() -> Self {
        Self {
            index_to_name: HashMap::new(),
            system_totals: Vec::new(),
            buf: Vec::new(),
        }
    }

    fn refresh(&mut self) -> bool {
        let used = match query_nt_growing(&mut self.buf, OTHER_NT_INIT_BYTES, |ptr, len, ret| {
            // SAFETY: `NtQueryObject(NULL, ObjectTypesInformation, ...)` writes up to `len` bytes into `ptr`.
            unsafe { NtQueryObject(HANDLE::default(), OBJECT_TYPES_INFORMATION, ptr, len, ret) }
        }) {
            Ok(u) => u,
            Err(st) => {
                tracing::debug!("compositor health: NtQueryObject(3) failed: 0x{st:08x}");
                return false;
            }
        };
        let (map, totals) = parse_object_types(view_bytes(&self.buf, used));
        if map.is_empty() {
            return false;
        }
        self.index_to_name = map;
        self.system_totals = totals;
        true
    }
}

/// Parse `OBJECT_TYPES_INFORMATION` bytes into `(TypeIndex -> name, tracked system totals)`.
fn parse_object_types(bytes: &[u8]) -> (HashMap<u32, String>, Vec<TypeTotal>) {
    let mut map = HashMap::new();
    let mut totals_by_name: HashMap<&'static str, TypeTotal> = HashMap::new();
    if bytes.len() < 8 {
        return (map, Vec::new());
    }
    let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let entry_size = std::mem::size_of::<ObjectTypeInfo>();
    let mut off = 8usize;

    for i in 0..count {
        let Some(struct_end) = off.checked_add(entry_size) else {
            break;
        };
        if struct_end > bytes.len() {
            break;
        }
        // SAFETY: `off..off + entry_size` is within `bytes`.
        let info = unsafe {
            bytes
                .as_ptr()
                .add(off)
                .cast::<ObjectTypeInfo>()
                .read_unaligned()
        };

        let name = if !info.type_name.buffer.is_null() {
            read_unicode_in_buf(bytes, info.type_name)
        } else {
            let byte_len = (info.type_name.length as usize) & !1;
            if struct_end
                .checked_add(byte_len)
                .is_some_and(|e| e <= bytes.len())
            {
                decode_utf16_bytes(&bytes[struct_end..struct_end + byte_len])
            } else {
                String::new()
            }
        };

        let key = if info.type_index != 0 {
            u32::from(info.type_index)
        } else {
            (i + 2) as u32
        };

        if !name.is_empty() {
            for &tracked in &TRACKED_TYPES {
                if name == tracked {
                    totals_by_name.insert(
                        tracked,
                        TypeTotal {
                            name: name.clone(),
                            objects: info.total_number_of_objects,
                            handles: info.total_number_of_handles,
                        },
                    );
                }
            }
            map.insert(key, name);
        }

        let name_span = usize::from(info.type_name.maximum_length)
            .max(usize::from(info.type_name.length));
        let Some(raw_next) = struct_end.checked_add(name_span) else {
            break;
        };
        let Some(next) = align_up(raw_next, 8) else {
            break;
        };
        if next <= off || next > bytes.len() {
            break;
        }
        off = next;
    }

    let totals = TRACKED_TYPES
        .iter()
        .filter_map(|&t| totals_by_name.remove(t))
        .collect();
    (map, totals)
}

fn query_process_handle_types(
    pid: u32,
    is_dwm: bool,
    types: &mut ObjectTypesCache,
    handle_buf: &mut Vec<u64>,
    logged_denied: &mut HashSet<u32>,
) -> Option<Vec<(String, u32)>> {
    // SAFETY: `OpenProcess` is read-only with `PROCESS_QUERY_INFORMATION`.
    let handle = match unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) } {
        Ok(h) => HandleGuard(h),
        Err(e) => {
            if logged_denied.insert(pid) {
                tracing::debug!("compositor health: OpenProcess(pid {pid}) failed: {e}");
            }
            return None;
        }
    };

    let used = match query_nt_growing(handle_buf, OTHER_NT_INIT_BYTES, |ptr, len, ret| {
        // SAFETY: `handle.0` is an open process handle and `ptr` has `len` writable bytes.
        unsafe { NtQueryInformationProcess(handle.0, PROCESS_HANDLE_INFORMATION, ptr, len, ret) }
    }) {
        Ok(u) => u,
        Err(st) => {
            if logged_denied.insert(pid) {
                tracing::debug!(
                    "compositor health: NtQueryInformationProcess(51, pid {pid}) failed: 0x{st:08x}"
                );
            }
            return None;
        }
    };

    let bytes = view_bytes(handle_buf, used);
    let hdr_size = std::mem::size_of::<ProcessHandleSnapshotHeader>();
    let entry_size = std::mem::size_of::<ProcessHandleEntry>();
    if bytes.len() < hdr_size {
        return None;
    }
    // SAFETY: `bytes.len() >= hdr_size`.
    let hdr = unsafe {
        bytes
            .as_ptr()
            .cast::<ProcessHandleSnapshotHeader>()
            .read_unaligned()
    };
    let count = hdr
        .number_of_handles
        .min((bytes.len() - hdr_size) / entry_size);

    let mut by_idx: HashMap<u32, u32> = HashMap::new();
    for i in 0..count {
        let off = hdr_size + i * entry_size;
        // SAFETY: `off + entry_size <= bytes.len()` by `count` cap above.
        let entry = unsafe {
            bytes
                .as_ptr()
                .add(off)
                .cast::<ProcessHandleEntry>()
                .read_unaligned()
        };
        *by_idx.entry(entry.object_type_index).or_insert(0) += 1;
    }

    if types.index_to_name.is_empty()
        || by_idx
            .keys()
            .any(|idx| !types.index_to_name.contains_key(idx))
    {
        types.refresh();
    }

    let mut by_name: HashMap<String, u32> = HashMap::new();
    for (idx, cnt) in by_idx {
        let name = types
            .index_to_name
            .get(&idx)
            .cloned()
            .unwrap_or_else(|| format!("type_{idx}"));
        *by_name.entry(name).or_insert(0) += cnt;
    }

    let mut ranked: Vec<(String, u32)> = by_name.iter().map(|(k, &v)| (k.clone(), v)).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(TOP_HANDLE_TYPES);

    if is_dwm {
        for &tracked in &TRACKED_TYPES {
            if !ranked.iter().any(|(n, _)| n == tracked) {
                let cnt = by_name.get(tracked).copied().unwrap_or(0);
                ranked.push((tracked.to_string(), cnt));
            }
        }
    }

    Some(ranked)
}

fn find_handle_count(handle_types: Option<&[(String, u32)]>, name: &str) -> Option<u32> {
    let list = handle_types?;
    Some(
        list.iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| *c)
            .unwrap_or(0),
    )
}

// =============================================================================
// Data source D: Thread CPU / context-switch diff
// =============================================================================

fn compute_thread_diff(start: &RawProc, end: &RawProc, window_s: f64) -> Option<(f64, Option<HotThread>)> {
    if window_s <= 0.0 || start.pid != end.pid {
        return None;
    }
    let start_map: HashMap<u32, (i64, u32)> = start
        .threads
        .iter()
        .map(|t| (t.tid, (t.cpu_100ns, t.context_switches)))
        .collect();

    let mut total_dcpu_100ns: i64 = 0;
    let mut hottest: Option<(u32, i32, i64, u32)> = None;

    for t in &end.threads {
        let Some(&(s_cpu, s_ctx)) = start_map.get(&t.tid) else {
            continue;
        };
        let dcpu = t.cpu_100ns.saturating_sub(s_cpu).max(0);
        let dctx = t.context_switches.wrapping_sub(s_ctx);
        total_dcpu_100ns = total_dcpu_100ns.saturating_add(dcpu);

        let better = match hottest {
            None => true,
            Some((h_tid, _, h_cpu, h_ctx)) => {
                (dcpu, dctx, std::cmp::Reverse(t.tid)) > (h_cpu, h_ctx, std::cmp::Reverse(h_tid))
            }
        };
        if better {
            hottest = Some((t.tid, t.priority, dcpu, dctx));
        }
    }

    let total_cpu_pct = (total_dcpu_100ns as f64 / TICKS_PER_SEC / window_s) * 100.0;
    let hot = hottest.map(|(tid, priority, dcpu, dctx)| {
        let dcpu_ms = dcpu as f64 / TICKS_PER_MS;
        HotThread {
            tid,
            priority,
            cpu_pct_of_core: (dcpu as f64 / TICKS_PER_SEC / window_s) * 100.0,
            ctx_per_s: f64::from(dctx) / window_s,
            ms_per_switch: (dctx > 0).then(|| dcpu_ms / f64::from(dctx)),
        }
    });
    Some((total_cpu_pct, hot))
}

// =============================================================================
// Data source E: DWM composition timing
// =============================================================================

struct DwmTimingSample {
    c_frame: u64,
    refresh_hz: Option<f64>,
    call_ms: f64,
}

fn query_dwm_timing() -> (Option<DwmTimingSample>, f64) {
    let mut info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    let started = Instant::now();
    // SAFETY: `HWND::default()` (NULL) is required by `DwmGetCompositionTimingInfo` on Win8+,
    // and `info.cbSize` matches the struct size.
    let res = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) };
    let call_ms = started.elapsed().as_secs_f64() * 1000.0;
    if res.is_err() {
        return (None, call_ms);
    }
    // Copy packed fields by value (DWM_TIMING_INFO is `repr(C, packed(1))`).
    let c_frame = info.cFrame;
    let rate = info.rateRefresh;
    let refresh_hz = (rate.uiDenominator > 0)
        .then(|| f64::from(rate.uiNumerator) / f64::from(rate.uiDenominator));
    (
        Some(DwmTimingSample {
            c_frame,
            refresh_hz,
            call_ms,
        }),
        call_ms,
    )
}

// =============================================================================
// Data source F: Monitor refresh rates
// =============================================================================

unsafe extern "system" fn enum_monitor_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: `lparam` is a valid `&mut Vec<u32>` passed by `query_monitors_hz` for the duration
    // of this synchronous `EnumDisplayMonitors` call.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<u32>) };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `mi` starts with `MONITORINFO` (`cbSize` initialized to `size_of::<MONITORINFOEXW>()`).
    let got_info = unsafe {
        GetMonitorInfoW(hmon, (&mut mi as *mut MONITORINFOEXW).cast::<MONITORINFO>()).as_bool()
    };
    if got_info {
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: `mi.szDevice` is a NUL-terminated UTF-16 device name populated by `GetMonitorInfoW`.
        let got_mode = unsafe {
            EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm)
                .as_bool()
        };
        if got_mode && dm.dmDisplayFrequency > 0 {
            out.push(dm.dmDisplayFrequency);
        }
    }
    BOOL(1)
}

fn query_monitors_hz() -> Vec<u32> {
    let mut hz = Vec::new();
    // SAFETY: Passing a stack-local `&mut hz` via `LPARAM`; `EnumDisplayMonitors` invokes the
    // callback synchronously before returning.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_cb),
            LPARAM((&mut hz as *mut Vec<u32>) as isize),
        );
    }
    hz
}

// =============================================================================
// Data sources G & H: Ages & whole-GPU load
// =============================================================================

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn system_uptime_s() -> u64 {
    // SAFETY: `GetTickCount64` takes no arguments and cannot fail.
    unsafe { GetTickCount64() / 1000 }
}

fn now_filetime_100ns() -> u64 {
    // SAFETY: `GetSystemTimeAsFileTime` takes no pointer arguments in `windows 0.62` and returns `FILETIME`.
    let ft: FILETIME = unsafe { GetSystemTimeAsFileTime() };
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn process_age_s(create_time_100ns: i64) -> Option<u64> {
    if create_time_100ns <= 0 {
        return None;
    }
    let now = now_filetime_100ns();
    let born = create_time_100ns as u64;
    (now >= born).then(|| (now - born) / TICKS_PER_SEC_U64)
}

fn whole_gpu_pct() -> Option<f64> {
    crate::sampler::sensors_snapshot()
        .gpu_pct
        .filter(|v| v.is_finite())
        .map(f64::from)
}

// =============================================================================
// History & pure verdict assessment
// =============================================================================

#[derive(Debug, Clone)]
struct Slow {
    unix_ms: u64,
    dwm_pid: Option<u32>,
    dwm_ded_mb: Option<f64>,
    _dwm_shared_mb: Option<f64>,
    dwm_handles_composition: Option<u32>,
    _dwm_handles_shared_res: Option<u32>,
    _dwm_handles_comp_obj: Option<u32>,
    _dwm_threads: Option<u32>,
    _dwm_private_mb: Option<f64>,
    overlay_pids: Vec<u32>,
    overlay_ded_sum_mb: Option<f64>,
}

#[derive(Debug, Clone)]
struct FastWindow {
    dwm_pid: Option<u32>,
    cpu_pct_of_core: f64,
    ms_per_switch: Option<f64>,
}

/// Least-squares slope in MB/min over `(unix_ms, value_mb)` points.
fn least_squares_slope_mb_per_min(pts: &[(u64, f64)]) -> Option<f64> {
    if pts.len() < 2 {
        return None;
    }
    let t0 = pts[0].0;
    let n = pts.len() as f64;
    let mut sum_x = 0.0;
    let mut sum_y = 0.0;
    for &(t, y) in pts {
        sum_x += t.saturating_sub(t0) as f64 / 60_000.0;
        sum_y += y;
    }
    let mean_x = sum_x / n;
    let mean_y = sum_y / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for &(t, y) in pts {
        let dx = (t.saturating_sub(t0) as f64 / 60_000.0) - mean_x;
        num += dx * (y - mean_y);
        den += dx * dx;
    }
    (den > 0.0).then(|| num / den)
}

fn slope_trips(pts: &[(u64, f64)], min_slope_mb_per_min: f64) -> bool {
    if pts.len() < SLOPE_MIN_SAMPLES {
        return false;
    }
    let span_ms = pts.last().unwrap().0.saturating_sub(pts[0].0);
    if span_ms < SLOPE_MIN_SPAN_MS {
        return false;
    }
    let Some(slope) = least_squares_slope_mb_per_min(pts) else {
        return false;
    };
    if slope < min_slope_mb_per_min {
        return false;
    }
    let pos_deltas = pts.windows(2).filter(|w| w[1].1 > w[0].1).count();
    let pos_frac = pos_deltas as f64 / (pts.len() - 1) as f64;
    pos_frac >= SLOPE_MIN_POS_DELTA_FRAC
}

fn trailing_dwm_series(history: &[Slow]) -> &[Slow] {
    let Some(last_pid) = history.last().and_then(|s| s.dwm_pid) else {
        return &[];
    };
    let start = history
        .iter()
        .rposition(|s| s.dwm_pid != Some(last_pid))
        .map_or(0, |i| i + 1);
    &history[start..]
}

fn trailing_overlay_series(history: &[Slow]) -> &[Slow] {
    let Some(last) = history.last() else {
        return &[];
    };
    if last.overlay_ded_sum_mb.is_none() {
        return &[];
    }
    let target = &last.overlay_pids;
    let start = history
        .iter()
        .rposition(|s| s.overlay_ded_sum_mb.is_none() || &s.overlay_pids != target)
        .map_or(0, |i| i + 1);
    &history[start..]
}

fn assess(history: &[Slow], windows: &[FastWindow]) -> Verdicts {
    let ov_slice = trailing_overlay_series(history);
    let ov_pts: Vec<(u64, f64)> = ov_slice
        .iter()
        .filter_map(|s| s.overlay_ded_sum_mb.map(|v| (s.unix_ms, v)))
        .collect();
    let overlay_leak = ov_pts
        .last()
        .is_some_and(|&(_, latest)| latest >= OVERLAY_DED_ABS_MB)
        || slope_trips(&ov_pts, OVERLAY_SLOPE_MB_PER_MIN);

    let dwm_slice = trailing_dwm_series(history);
    let dwm_pts: Vec<(u64, f64)> = dwm_slice
        .iter()
        .filter_map(|s| s.dwm_ded_mb.map(|v| (s.unix_ms, v)))
        .collect();
    let dwm_vram_bloat = dwm_pts
        .last()
        .is_some_and(|&(_, latest)| latest >= DWM_DED_ABS_MB)
        || slope_trips(&dwm_pts, DWM_SLOPE_MB_PER_MIN);

    let comp_counts: Vec<u32> = dwm_slice
        .iter()
        .filter_map(|s| s.dwm_handles_composition)
        .collect();
    let dwm_handle_bloat = if let (Some(&latest), Some(&min_seen)) =
        (comp_counts.last(), comp_counts.iter().min())
    {
        latest >= DWM_HANDLE_ABS
            || latest >= min_seen.max(DWM_HANDLE_MIN_FLOOR).saturating_mul(DWM_HANDLE_MULT)
    } else {
        false
    };

    let dwm_cpu_bound = if windows.len() >= DWM_CPU_BOUND_WINDOWS {
        let tail = &windows[windows.len() - DWM_CPU_BOUND_WINDOWS..];
        let pid0 = tail[0].dwm_pid;
        tail.iter().all(|w| {
            w.dwm_pid == pid0
                && w.ms_per_switch
                    .is_some_and(|ms| ms >= DWM_CPU_BOUND_MS_PER_SWITCH)
                && w.cpu_pct_of_core >= DWM_CPU_BOUND_CPU_PCT
        })
    } else {
        false
    };

    let any_dwm = dwm_vram_bloat || dwm_handle_bloat || dwm_cpu_bound;
    let likely_cause = if overlay_leak && any_dwm {
        "nvidia_overlay_leak"
    } else if any_dwm {
        "dwm_bloat"
    } else if overlay_leak {
        "overlay_leak"
    } else {
        ""
    };

    Verdicts {
        overlay_leak,
        dwm_vram_bloat,
        dwm_handle_bloat,
        dwm_cpu_bound,
        likely_cause,
    }
}

#[derive(Default)]
struct SharedHistory {
    slow: VecDeque<Slow>,
    windows: VecDeque<FastWindow>,
}

impl SharedHistory {
    fn push_slow(&mut self, sample: Slow) {
        if let Some(new_pid) = sample.dwm_pid {
            let prev_pid = self.slow.back().and_then(|s| s.dwm_pid);
            if prev_pid.is_some() && prev_pid != Some(new_pid) {
                for s in &mut self.slow {
                    s.dwm_pid = None;
                    s.dwm_ded_mb = None;
                    s._dwm_shared_mb = None;
                    s.dwm_handles_composition = None;
                    s._dwm_handles_shared_res = None;
                    s._dwm_handles_comp_obj = None;
                    s._dwm_threads = None;
                    s._dwm_private_mb = None;
                }
            }
        }
        if let Some(prev) = self.slow.back() {
            if !prev.overlay_pids.is_empty() && prev.overlay_pids != sample.overlay_pids {
                for s in &mut self.slow {
                    s.overlay_pids.clear();
                    s.overlay_ded_sum_mb = None;
                }
            }
        }
        if self.slow.len() >= HISTORY_CAP {
            self.slow.pop_front();
        }
        self.slow.push_back(sample);
    }

    fn push_window(&mut self, win: FastWindow) {
        if let Some(prev_pid) = self.windows.back().and_then(|w| w.dwm_pid) {
            if win.dwm_pid != Some(prev_pid) {
                self.windows.clear();
            }
        }
        if self.windows.len() >= FAST_WINDOW_CAP {
            self.windows.pop_front();
        }
        self.windows.push_back(win);
    }

    fn clone_slices(&self) -> (Vec<Slow>, Vec<FastWindow>) {
        (
            self.slow.iter().cloned().collect(),
            self.windows.iter().cloned().collect(),
        )
    }
}

// =============================================================================
// Global published state
// =============================================================================

static SNAPSHOT: Lazy<Mutex<Arc<CompositorReport>>> =
    Lazy::new(|| Mutex::new(Arc::new(CompositorReport::default())));
static PROBE_HISTORY: Lazy<Mutex<SharedHistory>> =
    Lazy::new(|| Mutex::new(SharedHistory::default()));
static STARTED: Once = Once::new();

/// Latest report published by the background probe (`< 50 ns` Arc clone).
pub fn snapshot() -> Arc<CompositorReport> {
    SNAPSHOT.lock().clone()
}

// =============================================================================
// Probe worker (background) & on-demand capture
// =============================================================================

struct CachedSlowData {
    taken_at: Instant,
    dedicated_bytes: HashMap<u32, f64>,
    shared_bytes: HashMap<u32, f64>,
    gpu_process_count: u32,
    pdh_cost_ms: f64,
    handle_types_by_pid: HashMap<u32, Vec<(String, u32)>>,
    system_type_totals: Vec<TypeTotal>,
}

struct BgProbe {
    proc_buf: Vec<u64>,
    handle_buf: Vec<u64>,
    pdh: Option<GpuMemPdh>,
    pdh_attempted: bool,
    types: ObjectTypesCache,
    logged_denied: HashSet<u32>,
    monitors_hz: Vec<u32>,
    monitors_at: Option<Instant>,
    last_slow: Option<CachedSlowData>,
    last_slow_attempt: Option<Instant>,
    prev_verdicts: Verdicts,
    last_summary_log: Option<Instant>,
    tick_idx: u64,
}

impl BgProbe {
    fn new() -> Self {
        Self {
            proc_buf: Vec::new(),
            handle_buf: Vec::new(),
            pdh: None,
            pdh_attempted: false,
            types: ObjectTypesCache::new(),
            logged_denied: HashSet::new(),
            monitors_hz: Vec::new(),
            monitors_at: None,
            last_slow: None,
            last_slow_attempt: None,
            prev_verdicts: Verdicts::default(),
            last_summary_log: None,
            tick_idx: 0,
        }
    }

    fn ensure_pdh(&mut self) -> Option<&mut GpuMemPdh> {
        if self.pdh.is_none() && !self.pdh_attempted {
            self.pdh_attempted = true;
            self.pdh = GpuMemPdh::open();
        }
        self.pdh.as_mut()
    }

    fn run_tick(&mut self) {
        let active_session = active_console_session_id();

        // Phase 1: start-of-window A + E (wrapped in hitch_probe span; excludes sleep).
        let t_w1 = Instant::now();
        let span1 = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Compositor);
        let start_targets = select_targets(query_process_table(&mut self.proc_buf), active_session);
        let (timing_start, timing_start_ms) = query_dwm_timing();
        let win_start = Instant::now();
        drop(span1);
        let work1 = t_w1.elapsed();

        if !sleep_interruptible(BG_WINDOW) {
            return;
        }

        // Phase 2: end-of-window A + E + D (+ B + C + F on slow ticks).
        let t_w2 = Instant::now();
        let span2 = crate::hitch_probe::Span::new(crate::hitch_probe::Src::Compositor);

        let window_s = win_start.elapsed().as_secs_f64();
        let end_targets = select_targets(query_process_table(&mut self.proc_buf), active_session);
        let (timing_end, timing_end_ms) = query_dwm_timing();

        let (dwm_cpu_pct, dwm_hot) = match (&start_targets.dwm, &end_targets.dwm) {
            (Some(s), Some(e)) => match compute_thread_diff(s, e, window_s) {
                Some((cpu, hot)) => (Some(cpu), hot),
                None => (None, None),
            },
            _ => (None, None),
        };

        let mut overlay_cpu: HashMap<u32, f64> = HashMap::new();
        for e in &end_targets.overlay {
            if let Some(s) = start_targets.overlay.iter().find(|p| p.pid == e.pid) {
                if let Some((cpu, _)) = compute_thread_diff(s, e, window_s) {
                    overlay_cpu.insert(e.pid, cpu);
                }
            }
        }

        let is_slow_slot = self.tick_idx.is_multiple_of(SLOW_EVERY_TICKS);
        let slow_gap_ok = self
            .last_slow_attempt
            .is_none_or(|t| t.elapsed() >= MIN_SLOW_GAP);
        let run_slow = is_slow_slot
            && slow_gap_ok
            && !crate::fps::foreground_info_now().is_game;

        if self
            .monitors_at
            .is_none_or(|t| t.elapsed() >= MONITORS_TTL)
        {
            self.monitors_hz = query_monitors_hz();
            self.monitors_at = Some(Instant::now());
        }

        let mut fresh_slow = false;
        if run_slow {
            self.last_slow_attempt = Some(Instant::now());
            // Keep `logged_denied` bounded to currently relevant pids.
            let mut live_pids: HashSet<u32> = end_targets.overlay.iter().map(|p| p.pid).collect();
            if let Some(ref d) = end_targets.dwm {
                live_pids.insert(d.pid);
            }
            self.logged_denied.retain(|p| live_pids.contains(p));

            // Refresh system object types once per slow tick (also updates system_type_totals).
            self.types.refresh();

            let mut handle_types_by_pid = HashMap::new();
            if let Some(ref d) = end_targets.dwm {
                if let Some(ht) = query_process_handle_types(
                    d.pid,
                    true,
                    &mut self.types,
                    &mut self.handle_buf,
                    &mut self.logged_denied,
                ) {
                    handle_types_by_pid.insert(d.pid, ht);
                }
            }
            for o in &end_targets.overlay {
                if let Some(ht) = query_process_handle_types(
                    o.pid,
                    false,
                    &mut self.types,
                    &mut self.handle_buf,
                    &mut self.logged_denied,
                ) {
                    handle_types_by_pid.insert(o.pid, ht);
                }
            }

            if let Some(gpu) = self.ensure_pdh().and_then(GpuMemPdh::collect) {
                self.last_slow = Some(CachedSlowData {
                    taken_at: Instant::now(),
                    dedicated_bytes: gpu.dedicated_bytes,
                    shared_bytes: gpu.shared_bytes,
                    gpu_process_count: gpu.gpu_process_count,
                    pdh_cost_ms: gpu.cost_ms,
                    handle_types_by_pid,
                    system_type_totals: self.types.system_totals.clone(),
                });
                fresh_slow = true;
            } else if let Some(prev) = self.last_slow.as_mut() {
                prev.handle_types_by_pid = handle_types_by_pid;
                prev.system_type_totals = self.types.system_totals.clone();
            }
        }

        let taken_unix_ms = now_unix_ms();
        let (composed_fps, refresh_hz, dwm_timing_call_ms) =
            summarize_dwm_timing(&timing_start, timing_start_ms, &timing_end, timing_end_ms, window_s);

        let dwm_age_s = end_targets
            .dwm
            .as_ref()
            .and_then(|d| process_age_s(d.create_time));

        let dwm = end_targets
            .dwm
            .as_ref()
            .map(|d| build_proc_gpu(d, dwm_cpu_pct, self.last_slow.as_ref()));
        let mut overlay: Vec<ProcGpu> = end_targets
            .overlay
            .iter()
            .map(|o| {
                build_proc_gpu(
                    o,
                    overlay_cpu.get(&o.pid).copied(),
                    self.last_slow.as_ref(),
                )
            })
            .collect();
        sort_overlay_display(&mut overlay);

        let vram_age_s = self
            .last_slow
            .as_ref()
            .map(|s| s.taken_at.elapsed().as_secs());
        let gpu_process_count = self.last_slow.as_ref().map(|s| s.gpu_process_count);
        let pdh_cost_ms = fresh_slow
            .then(|| self.last_slow.as_ref().map(|s| s.pdh_cost_ms))
            .flatten();
        let system_type_totals = self
            .last_slow
            .as_ref()
            .map(|s| s.system_type_totals.clone())
            .unwrap_or_else(|| self.types.system_totals.clone());

        // Update shared history & evaluate verdicts.
        let (verdicts, dwm_growth, ov_growth) = {
            let mut h = PROBE_HISTORY.lock();
            if let Some(ref hot) = dwm_hot {
                h.push_window(FastWindow {
                    dwm_pid: dwm.as_ref().map(|d| d.pid),
                    cpu_pct_of_core: hot.cpu_pct_of_core,
                    ms_per_switch: hot.ms_per_switch,
                });
            }
            if fresh_slow {
                h.push_slow(make_slow_sample(taken_unix_ms, dwm.as_ref(), &overlay));
            }
            let (slow_vec, win_vec) = h.clone_slices();
            let v = assess(&slow_vec, &win_vec);
            let dg = history_dwm_slope(&slow_vec);
            let og = history_overlay_slope(&slow_vec);
            (v, dg, og)
        };

        let cost_ms = (work1 + t_w2.elapsed()).as_secs_f64() * 1000.0;
        let report = CompositorReport {
            taken_unix_ms,
            window_s,
            uptime_s: system_uptime_s(),
            dwm,
            dwm_age_s,
            dwm_hot,
            dwm_ded_growth_mb_per_min: dwm_growth,
            composed_fps,
            refresh_hz,
            dwm_timing_call_ms,
            overlay,
            overlay_ded_growth_mb_per_min: ov_growth,
            system_type_totals,
            gpu_process_count,
            gpu_3d_pct: whole_gpu_pct(),
            monitors_hz: self.monitors_hz.clone(),
            vram_age_s,
            verdicts: verdicts.clone(),
            cost_ms,
            pdh_cost_ms,
        };

        *SNAPSHOT.lock() = Arc::new(report.clone());
        self.log_transitions(&report);
        tracing::debug!(
            "compositor health tick #{}: cost {:.2} ms (slow={}, pdh={:?})",
            self.tick_idx,
            report.cost_ms,
            fresh_slow,
            report.pdh_cost_ms
        );

        drop(span2);
        self.tick_idx = self.tick_idx.wrapping_add(1);
    }

    fn log_transitions(&mut self, report: &CompositorReport) {
        let prev = &self.prev_verdicts;
        let cur = &report.verdicts;
        let summary = format_summary(report);

        let checks = [
            ("overlay_leak", prev.overlay_leak, cur.overlay_leak),
            ("dwm_vram_bloat", prev.dwm_vram_bloat, cur.dwm_vram_bloat),
            ("dwm_handle_bloat", prev.dwm_handle_bloat, cur.dwm_handle_bloat),
            ("dwm_cpu_bound", prev.dwm_cpu_bound, cur.dwm_cpu_bound),
        ];

        let mut flipped = false;
        for (name, was, now) in checks {
            if !was && now {
                tracing::warn!("compositor health: {name} | {summary}");
                flipped = true;
            } else if was && !now {
                tracing::info!("compositor health: {name} cleared | {summary}");
                flipped = true;
            }
        }

        let any_active =
            cur.overlay_leak || cur.dwm_vram_bloat || cur.dwm_handle_bloat || cur.dwm_cpu_bound;
        if flipped {
            self.last_summary_log = Some(Instant::now());
        } else {
            let interval = if any_active {
                WARN_SUMMARY_INTERVAL
            } else {
                OK_SUMMARY_INTERVAL
            };
            let due = self
                .last_summary_log
                .is_none_or(|t| t.elapsed() >= interval);
            if due {
                if any_active {
                    tracing::warn!("compositor health: {} | {summary}", cur.likely_cause);
                } else {
                    tracing::info!("compositor health: ok | {summary}");
                }
                self.last_summary_log = Some(Instant::now());
            }
        }

        self.prev_verdicts = cur.clone();
    }
}

fn summarize_dwm_timing(
    start: &Option<DwmTimingSample>,
    start_ms: f64,
    end: &Option<DwmTimingSample>,
    end_ms: f64,
    window_s: f64,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let composed_fps = match (start, end) {
        (Some(s), Some(e)) if window_s > 0.0 && e.c_frame >= s.c_frame => {
            Some((e.c_frame - s.c_frame) as f64 / window_s)
        }
        _ => None,
    };
    let refresh_hz = end
        .as_ref()
        .and_then(|e| e.refresh_hz)
        .or_else(|| start.as_ref().and_then(|s| s.refresh_hz));
    let max_call = start
        .as_ref()
        .map_or(start_ms, |s| s.call_ms)
        .max(end.as_ref().map_or(end_ms, |e| e.call_ms));
    let stall = (max_call > DWM_TIMING_STALL_MS).then_some(max_call);
    (composed_fps, refresh_hz, stall)
}

fn build_proc_gpu(raw: &RawProc, cpu_pct: Option<f64>, slow: Option<&CachedSlowData>) -> ProcGpu {
    let dedicated_mb = slow
        .and_then(|s| s.dedicated_bytes.get(&raw.pid).copied())
        .map(|b| b / BYTES_PER_MB);
    let shared_mb = slow
        .and_then(|s| s.shared_bytes.get(&raw.pid).copied())
        .map(|b| b / BYTES_PER_MB);
    let handle_types = slow.and_then(|s| s.handle_types_by_pid.get(&raw.pid).cloned());
    ProcGpu {
        pid: raw.pid,
        name: raw.name.clone(),
        dedicated_mb,
        shared_mb,
        threads: raw.threads_count,
        handles: raw.handle_count,
        private_mb: raw.pagefile_usage as f64 / BYTES_PER_MB,
        working_set_mb: raw.working_set_size as f64 / BYTES_PER_MB,
        cpu_pct,
        handle_types,
    }
}

fn sort_overlay_display(overlay: &mut [ProcGpu]) {
    overlay.sort_by(|a, b| {
        let ad = a.dedicated_mb.unwrap_or(-1.0);
        let bd = b.dedicated_mb.unwrap_or(-1.0);
        bd.total_cmp(&ad)
            .then_with(|| b.threads.cmp(&a.threads))
            .then_with(|| a.pid.cmp(&b.pid))
    });
}

fn sum_overlay_dedicated_mb(overlay: &[ProcGpu]) -> Option<f64> {
    let mut sum = 0.0;
    let mut any = false;
    for o in overlay {
        if let Some(d) = o.dedicated_mb {
            sum += d;
            any = true;
        }
    }
    any.then_some(sum)
}

fn make_slow_sample(unix_ms: u64, dwm: Option<&ProcGpu>, overlay: &[ProcGpu]) -> Slow {
    let mut ov_pids: Vec<u32> = overlay.iter().map(|o| o.pid).collect();
    ov_pids.sort_unstable();
    let ht = dwm.and_then(|d| d.handle_types.as_deref());
    Slow {
        unix_ms,
        dwm_pid: dwm.map(|d| d.pid),
        dwm_ded_mb: dwm.and_then(|d| d.dedicated_mb),
        _dwm_shared_mb: dwm.and_then(|d| d.shared_mb),
        dwm_handles_composition: find_handle_count(ht, "Composition"),
        _dwm_handles_shared_res: find_handle_count(ht, "DxgkSharedResource"),
        _dwm_handles_comp_obj: find_handle_count(ht, "DxgkCompositionObject"),
        _dwm_threads: dwm.map(|d| d.threads),
        _dwm_private_mb: dwm.map(|d| d.private_mb),
        overlay_pids: ov_pids,
        overlay_ded_sum_mb: sum_overlay_dedicated_mb(overlay),
    }
}

fn history_dwm_slope(history: &[Slow]) -> Option<f64> {
    let pts: Vec<(u64, f64)> = trailing_dwm_series(history)
        .iter()
        .filter_map(|s| s.dwm_ded_mb.map(|v| (s.unix_ms, v)))
        .collect();
    least_squares_slope_mb_per_min(&pts)
}

fn history_overlay_slope(history: &[Slow]) -> Option<f64> {
    let pts: Vec<(u64, f64)> = trailing_overlay_series(history)
        .iter()
        .filter_map(|s| s.overlay_ded_sum_mb.map(|v| (s.unix_ms, v)))
        .collect();
    least_squares_slope_mb_per_min(&pts)
}

/// Sleep in <= 1 s steps, returning `false` as soon as `SHUTTING_DOWN` is set.
fn sleep_interruptible(dur: Duration) -> bool {
    let deadline = Instant::now() + dur;
    loop {
        if crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        std::thread::sleep((deadline - now).min(Duration::from_secs(1)));
    }
}

/// Start the background compositor-health probe thread (idempotent).
pub fn start() {
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("corepilot-compositor-health".into())
            .spawn(|| {
                // A diagnostic: it yields to everything, a game's threads above all.
                // SAFETY: the pseudo-handle of the current thread needs no closing.
                unsafe {
                    use windows::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
                    };
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                }
                if !sleep_interruptible(STARTUP_DELAY) {
                    return;
                }
                let mut probe = BgProbe::new();
                while !crate::SHUTTING_DOWN.load(Ordering::Relaxed) {
                    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        probe.run_tick();
                    }));
                    if res.is_err() {
                        tracing::warn!("corepilot-compositor-health tick panicked; continuing");
                    }
                    if !sleep_interruptible(FAST_INTERVAL) {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("compositor health probe not started: {e}");
        }
    });
}

/// Blocking on-demand capture (A + B + C + D + E + F) over `window`.
///
/// Uses its own buffers and PDH query, holds no lock across `window`, and never mutates the
/// background probe's history. Verdicts incorporate the probe's history plus this capture as
/// the newest sample.
pub fn capture(window: Duration) -> CompositorReport {
    let active_session = active_console_session_id();
    let mut proc_buf = Vec::new();
    let mut handle_buf = Vec::new();
    let mut types = ObjectTypesCache::new();
    let mut logged_denied = HashSet::new();

    // Start-of-window samples (A + B + E).
    let t_w1 = Instant::now();
    let mut pdh = GpuMemPdh::open();
    let start_targets = select_targets(query_process_table(&mut proc_buf), active_session);
    let gpu_start = pdh.as_mut().and_then(GpuMemPdh::collect);
    let (timing_start, timing_start_ms) = query_dwm_timing();
    let win_start = Instant::now();
    let work1 = t_w1.elapsed();

    if !window.is_zero() {
        std::thread::sleep(window);
    }

    // End-of-window samples (A + B + C + D + E + F).
    let t_w2 = Instant::now();
    let window_s = win_start.elapsed().as_secs_f64();
    let end_targets = select_targets(query_process_table(&mut proc_buf), active_session);
    let gpu_end = pdh.as_mut().and_then(GpuMemPdh::collect);
    let (timing_end, timing_end_ms) = query_dwm_timing();

    let (dwm_cpu_pct, dwm_hot) = match (&start_targets.dwm, &end_targets.dwm) {
        (Some(s), Some(e)) => match compute_thread_diff(s, e, window_s) {
            Some((cpu, hot)) => (Some(cpu), hot),
            None => (None, None),
        },
        _ => (None, None),
    };

    let mut overlay_cpu: HashMap<u32, f64> = HashMap::new();
    for e in &end_targets.overlay {
        if let Some(s) = start_targets.overlay.iter().find(|p| p.pid == e.pid) {
            if let Some((cpu, _)) = compute_thread_diff(s, e, window_s) {
                overlay_cpu.insert(e.pid, cpu);
            }
        }
    }

    types.refresh();
    let mut handle_types_by_pid = HashMap::new();
    if let Some(ref d) = end_targets.dwm {
        if let Some(ht) =
            query_process_handle_types(d.pid, true, &mut types, &mut handle_buf, &mut logged_denied)
        {
            handle_types_by_pid.insert(d.pid, ht);
        }
    }
    for o in &end_targets.overlay {
        if let Some(ht) = query_process_handle_types(
            o.pid,
            false,
            &mut types,
            &mut handle_buf,
            &mut logged_denied,
        ) {
            handle_types_by_pid.insert(o.pid, ht);
        }
    }

    let monitors_hz = query_monitors_hz();
    let taken_unix_ms = now_unix_ms();
    let (composed_fps, refresh_hz, dwm_timing_call_ms) =
        summarize_dwm_timing(&timing_start, timing_start_ms, &timing_end, timing_end_ms, window_s);

    let pdh_cost_ms = match (&gpu_start, &gpu_end) {
        (Some(a), Some(b)) => Some(a.cost_ms + b.cost_ms),
        (Some(a), None) => Some(a.cost_ms),
        (None, Some(b)) => Some(b.cost_ms),
        (None, None) => None,
    };

    let cached_end = gpu_end.as_ref().map(|g| CachedSlowData {
        taken_at: Instant::now(),
        dedicated_bytes: g.dedicated_bytes.clone(),
        shared_bytes: g.shared_bytes.clone(),
        gpu_process_count: g.gpu_process_count,
        pdh_cost_ms: g.cost_ms,
        handle_types_by_pid: handle_types_by_pid.clone(),
        system_type_totals: types.system_totals.clone(),
    });

    let dwm_age_s = end_targets
        .dwm
        .as_ref()
        .and_then(|d| process_age_s(d.create_time));

    let dwm = end_targets.dwm.as_ref().map(|d| {
        let mut p = build_proc_gpu(d, dwm_cpu_pct, cached_end.as_ref());
        if p.handle_types.is_none() {
            p.handle_types = handle_types_by_pid.get(&d.pid).cloned();
        }
        p
    });
    let mut overlay: Vec<ProcGpu> = end_targets
        .overlay
        .iter()
        .map(|o| {
            let mut p = build_proc_gpu(o, overlay_cpu.get(&o.pid).copied(), cached_end.as_ref());
            if p.handle_types.is_none() {
                p.handle_types = handle_types_by_pid.get(&o.pid).cloned();
            }
            p
        })
        .collect();
    sort_overlay_display(&mut overlay);

    // Growth rates from B at both ends of `window` (MB/min).
    let dwm_ded_growth_mb_per_min = if window_s > 0.0 {
        match (&start_targets.dwm, &end_targets.dwm, &gpu_start, &gpu_end) {
            (Some(ds), Some(de), Some(gs), Some(ge)) if ds.pid == de.pid => {
                match (
                    gs.dedicated_bytes.get(&ds.pid),
                    ge.dedicated_bytes.get(&de.pid),
                ) {
                    (Some(&b0), Some(&b1)) => Some(((b1 - b0) / BYTES_PER_MB) * 60.0 / window_s),
                    _ => None,
                }
            }
            _ => None,
        }
    } else {
        None
    };

    let overlay_ded_growth_mb_per_min = if window_s > 0.0 {
        match (&gpu_start, &gpu_end) {
            (Some(gs), Some(ge)) if !start_targets.overlay.is_empty() && !end_targets.overlay.is_empty() => {
                let sum_for = |procs: &[RawProc], g: &GpuMemSample| -> Option<f64> {
                    let mut sum = 0.0;
                    let mut any = false;
                    for p in procs {
                        if let Some(&b) = g.dedicated_bytes.get(&p.pid) {
                            sum += b;
                            any = true;
                        }
                    }
                    any.then_some(sum / BYTES_PER_MB)
                };
                match (
                    sum_for(&start_targets.overlay, gs),
                    sum_for(&end_targets.overlay, ge),
                ) {
                    (Some(m0), Some(m1)) => Some((m1 - m0) * 60.0 / window_s),
                    _ => None,
                }
            }
            _ => None,
        }
    } else {
        None
    };

    // Assess using a snapshot of the probe's history plus this capture (never mutating PROBE_HISTORY).
    let mut local_history = {
        let h = PROBE_HISTORY.lock();
        SharedHistory {
            slow: h.slow.clone(),
            windows: h.windows.clone(),
        }
    };
    if let Some(ref hot) = dwm_hot {
        local_history.push_window(FastWindow {
            dwm_pid: dwm.as_ref().map(|d| d.pid),
            cpu_pct_of_core: hot.cpu_pct_of_core,
            ms_per_switch: hot.ms_per_switch,
        });
    }
    local_history.push_slow(make_slow_sample(taken_unix_ms, dwm.as_ref(), &overlay));
    let (slow_vec, win_vec) = local_history.clone_slices();
    let verdicts = assess(&slow_vec, &win_vec);
    // A few seconds of allocation churn extrapolated to a minute reads as a leak (a 5 s export
    // capture printed +1876 MB/min with a game starting): the background history's slope wins,
    // and the window's own delta is shown only for windows of a minute or more.
    let short = window_s < 60.0;
    let dwm_ded_growth_mb_per_min = history_dwm_slope(&slow_vec)
        .or(if short { None } else { dwm_ded_growth_mb_per_min });
    let overlay_ded_growth_mb_per_min = history_overlay_slope(&slow_vec)
        .or(if short { None } else { overlay_ded_growth_mb_per_min });

    let cost_ms = (work1 + t_w2.elapsed()).as_secs_f64() * 1000.0;
    CompositorReport {
        taken_unix_ms,
        window_s,
        uptime_s: system_uptime_s(),
        dwm,
        dwm_age_s,
        dwm_hot,
        dwm_ded_growth_mb_per_min,
        composed_fps,
        refresh_hz,
        dwm_timing_call_ms,
        overlay,
        overlay_ded_growth_mb_per_min,
        system_type_totals: types.system_totals,
        gpu_process_count: gpu_end.as_ref().map(|g| g.gpu_process_count),
        gpu_3d_pct: whole_gpu_pct(),
        monitors_hz,
        vram_age_s: gpu_end.is_some().then_some(0),
        verdicts,
        cost_ms,
        pdh_cost_ms,
    }
}

// =============================================================================
// Formatting (one-line log summary + multi-line debug export report)
// =============================================================================

fn fmt_duration_human(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{:.1} d", secs as f64 / 86_400.0)
    } else if secs >= 3_600 {
        format!("{:.1} h", secs as f64 / 3_600.0)
    } else if secs >= 60 {
        format!("{} m", secs / 60)
    } else {
        format!("{secs} s")
    }
}

fn fmt_opt_mb(v: Option<f64>) -> String {
    match v {
        Some(m) => format!("{m:.1} MB"),
        None => "?".into(),
    }
}

fn fmt_opt_u32(v: Option<u32>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "?".into(),
    }
}

fn fmt_opt_f64(v: Option<f64>, prec: usize) -> String {
    match v {
        Some(x) => format!("{x:.prec$}"),
        None => "?".into(),
    }
}

fn format_summary(r: &CompositorReport) -> String {
    let mut s = String::with_capacity(320);

    // DWM section
    if let Some(ref d) = r.dwm {
        let age = r
            .dwm_age_s
            .map(fmt_duration_human)
            .unwrap_or_else(|| "?".into());
        let growth = match r.dwm_ded_growth_mb_per_min {
            Some(g) => format!(" ({g:+.1} MB/min)"),
            None => String::new(),
        };
        let ht = d.handle_types.as_deref();
        let c_comp = fmt_opt_u32(find_handle_count(ht, "Composition"));
        let c_res = fmt_opt_u32(find_handle_count(ht, "DxgkSharedResource"));
        let c_obj = fmt_opt_u32(find_handle_count(ht, "DxgkCompositionObject"));
        let _ = write!(
            s,
            "dwm pid {} age {} ded {}{} shared {} priv {:.1} MB thr {} handles Composition {} DxgkSharedResource {} DxgkCompositionObject {}",
            d.pid,
            age,
            fmt_opt_mb(d.dedicated_mb),
            growth,
            fmt_opt_mb(d.shared_mb),
            d.private_mb,
            d.threads,
            c_comp,
            c_res,
            c_obj,
        );
    } else {
        s.push_str("dwm ?");
    }

    // Hottest DWM thread
    if let Some(ref h) = r.dwm_hot {
        let _ = write!(
            s,
            " | hot tid {} prio {} cpu {:.0}% {:.0} ctx/s {} ms/switch",
            h.tid,
            h.priority,
            h.cpu_pct_of_core,
            h.ctx_per_s,
            fmt_opt_f64(h.ms_per_switch, 1),
        );
    } else {
        s.push_str(" | hot ?");
    }

    // DWM composition rate
    let _ = write!(
        s,
        " | composed {} fps @ {} Hz",
        fmt_opt_f64(r.composed_fps, 0),
        fmt_opt_f64(r.refresh_hz, 0),
    );
    if let Some(call_ms) = r.dwm_timing_call_ms {
        let _ = write!(s, " (timing call {call_ms:.1} ms)");
    }

    // NVIDIA Overlay section
    if !r.overlay.is_empty() {
        let pids: Vec<String> = r.overlay.iter().map(|o| o.pid.to_string()).collect();
        let thrs: Vec<String> = r.overlay.iter().map(|o| o.threads.to_string()).collect();
        let ded_sum = sum_overlay_dedicated_mb(&r.overlay);
        let growth = match r.overlay_ded_growth_mb_per_min {
            Some(g) => format!(" ({g:+.1} MB/min)"),
            None => String::new(),
        };
        let _ = write!(
            s,
            " | NVIDIA Overlay pids {} ded {}{} thr {}",
            pids.join(","),
            fmt_opt_mb(ded_sum),
            growth,
            thrs.join("+"),
        );
    } else {
        s.push_str(" | NVIDIA Overlay none");
    }

    // GPU procs, monitors, uptime, probe cost
    let monitors = if r.monitors_hz.is_empty() {
        "?".to_string()
    } else {
        r.monitors_hz
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    let _ = write!(
        s,
        " | gpu procs {} | monitors {} Hz | uptime {} | probe {:.1} ms",
        fmt_opt_u32(r.gpu_process_count),
        monitors,
        fmt_duration_human(r.uptime_s),
        r.cost_ms,
    );

    s
}

/// Multi-line English report covering every field of [`CompositorReport`], for debug export.
pub fn format_report(r: &CompositorReport) -> String {
    let mut out = String::with_capacity(1024);
    let _ = writeln!(out, "=== CorePilot Compositor Health Report ===");
    let _ = writeln!(out, "summary: {}", format_summary(r));
    let _ = writeln!(out, "taken_unix_ms: {}", r.taken_unix_ms);
    let _ = writeln!(out, "window_s: {:.3}", r.window_s);
    let _ = writeln!(
        out,
        "uptime_s: {} ({})",
        r.uptime_s,
        fmt_duration_human(r.uptime_s)
    );
    let _ = writeln!(out, "cost_ms: {:.2}", r.cost_ms);
    let _ = writeln!(
        out,
        "pdh_cost_ms: {}",
        fmt_opt_f64(r.pdh_cost_ms, 2)
    );
    let _ = writeln!(
        out,
        "vram_age_s: {}",
        r.vram_age_s
            .map(|s| s.to_string())
            .unwrap_or_else(|| "?".into())
    );
    let _ = writeln!(
        out,
        "gpu_process_count: {}",
        fmt_opt_u32(r.gpu_process_count)
    );
    let _ = writeln!(
        out,
        "gpu_3d_pct: {}",
        r.gpu_3d_pct
            .map(|v| format!("{v:.2}%"))
            .unwrap_or_else(|| "?".into())
    );
    let _ = writeln!(
        out,
        "monitors_hz: {}",
        if r.monitors_hz.is_empty() {
            "?".into()
        } else {
            r.monitors_hz
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    let _ = writeln!(
        out,
        "composed_fps: {}",
        fmt_opt_f64(r.composed_fps, 2)
    );
    let _ = writeln!(out, "refresh_hz: {}", fmt_opt_f64(r.refresh_hz, 2));
    let _ = writeln!(
        out,
        "dwm_timing_call_ms: {}",
        r.dwm_timing_call_ms
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "none (<= 50 ms)".into())
    );

    let _ = writeln!(out, "\n[Verdicts]");
    let _ = writeln!(out, "  overlay_leak: {}", r.verdicts.overlay_leak);
    let _ = writeln!(out, "  dwm_vram_bloat: {}", r.verdicts.dwm_vram_bloat);
    let _ = writeln!(out, "  dwm_handle_bloat: {}", r.verdicts.dwm_handle_bloat);
    let _ = writeln!(out, "  dwm_cpu_bound: {}", r.verdicts.dwm_cpu_bound);
    let _ = writeln!(
        out,
        "  likely_cause: {}",
        if r.verdicts.likely_cause.is_empty() {
            "none"
        } else {
            r.verdicts.likely_cause
        }
    );

    let _ = writeln!(out, "\n[DWM]");
    let _ = writeln!(
        out,
        "  dwm_age_s: {}",
        r.dwm_age_s
            .map(|s| format!("{s} ({})", fmt_duration_human(s)))
            .unwrap_or_else(|| "?".into())
    );
    let _ = writeln!(
        out,
        "  dwm_ded_growth_mb_per_min: {}",
        r.dwm_ded_growth_mb_per_min
            .map(|g| format!("{g:+.2}"))
            .unwrap_or_else(|| "?".into())
    );
    match r.dwm {
        Some(ref d) => write_proc_gpu(&mut out, d),
        None => {
            let _ = writeln!(out, "  process: not found");
        }
    }
    match r.dwm_hot {
        Some(ref h) => {
            let _ = writeln!(
                out,
                "  hot_thread: tid={} priority={} cpu_pct_of_core={:.2}% ctx_per_s={:.1} ms_per_switch={}",
                h.tid,
                h.priority,
                h.cpu_pct_of_core,
                h.ctx_per_s,
                fmt_opt_f64(h.ms_per_switch, 2)
            );
        }
        None => {
            let _ = writeln!(out, "  hot_thread: ?");
        }
    }

    let _ = writeln!(out, "\n[NVIDIA Overlay]");
    let _ = writeln!(
        out,
        "  overlay_ded_growth_mb_per_min: {}",
        r.overlay_ded_growth_mb_per_min
            .map(|g| format!("{g:+.2}"))
            .unwrap_or_else(|| "?".into())
    );
    if r.overlay.is_empty() {
        let _ = writeln!(out, "  processes: none");
    } else {
        for o in &r.overlay {
            write_proc_gpu(&mut out, o);
        }
    }

    let _ = writeln!(out, "\n[System Object Type Totals]");
    if r.system_type_totals.is_empty() {
        let _ = writeln!(out, "  unavailable");
    } else {
        for t in &r.system_type_totals {
            let _ = writeln!(
                out,
                "  {}: objects={} handles={}",
                t.name, t.objects, t.handles
            );
        }
    }

    out
}

fn write_proc_gpu(out: &mut String, p: &ProcGpu) {
    let _ = writeln!(
        out,
        "  pid={} name={} dedicated={} shared={} private={:.1} MB working_set={:.1} MB threads={} handles={} cpu_pct={}",
        p.pid,
        p.name,
        fmt_opt_mb(p.dedicated_mb),
        fmt_opt_mb(p.shared_mb),
        p.private_mb,
        p.working_set_mb,
        p.threads,
        p.handles,
        p.cpu_pct
            .map(|c| format!("{c:.2}%"))
            .unwrap_or_else(|| "?".into()),
    );
    match &p.handle_types {
        Some(list) => {
            let pairs: Vec<String> = list.iter().map(|(k, v)| format!("{k}={v}")).collect();
            let _ = writeln!(out, "    handle_types: {}", pairs.join(", "));
        }
        None => {
            let _ = writeln!(out, "    handle_types: unavailable");
        }
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_slow(
        unix_ms: u64,
        dwm_ded: f64,
        ov_ded: f64,
        comp_handles: u32,
    ) -> Slow {
        Slow {
            unix_ms,
            dwm_pid: Some(2704),
            dwm_ded_mb: Some(dwm_ded),
            _dwm_shared_mb: Some(512.0),
            dwm_handles_composition: Some(comp_handles),
            _dwm_handles_shared_res: Some(233),
            _dwm_handles_comp_obj: Some(168),
            _dwm_threads: Some(192),
            _dwm_private_mb: Some(1085.4),
            overlay_pids: vec![25848, 26252],
            overlay_ded_sum_mb: Some(ov_ded),
        }
    }

    #[test]
    fn user_capture_trips_overlay_and_dwm() {
        let base = 1_700_000_000_000u64;
        // 6 samples over 30 min ending at the 2026-11-21 measured state.
        let history: Vec<Slow> = (0..7)
            .map(|i| {
                let mins_before = (6 - i) as f64 * 5.0;
                mk_slow(
                    base + i * 5 * 60 * 1000,
                    16_668.9 - mins_before * 212.3,
                    131_593.6 + 382.0 - mins_before * 49.1,
                    1200,
                )
            })
            .collect();
        let windows = vec![
            FastWindow {
                dwm_pid: Some(2704),
                cpu_pct_of_core: 52.0,
                ms_per_switch: Some(6.7),
            },
            FastWindow {
                dwm_pid: Some(2704),
                cpu_pct_of_core: 85.0,
                ms_per_switch: Some(7.1),
            },
            FastWindow {
                dwm_pid: Some(2704),
                cpu_pct_of_core: 110.0,
                ms_per_switch: Some(6.4),
            },
        ];
        let v = assess(&history, &windows);
        assert!(v.overlay_leak);
        assert!(v.dwm_vram_bloat);
        assert!(v.dwm_handle_bloat);
        assert!(v.dwm_cpu_bound);
        assert_eq!(v.likely_cause, "nvidia_overlay_leak");
    }

    #[test]
    fn healthy_machine_trips_nothing() {
        let base = 1_700_000_000_000u64;
        let history: Vec<Slow> = (0..72)
            .map(|i| mk_slow(base + i * 5 * 60 * 1000, 400.0, 300.0, 150))
            .collect();
        let windows: Vec<FastWindow> = (0..6)
            .map(|_| FastWindow {
                dwm_pid: Some(2704),
                cpu_pct_of_core: 6.0,
                ms_per_switch: Some(0.8),
            })
            .collect();
        let v = assess(&history, &windows);
        assert!(!v.overlay_leak);
        assert!(!v.dwm_vram_bloat);
        assert!(!v.dwm_handle_bloat);
        assert!(!v.dwm_cpu_bound);
        assert_eq!(v.likely_cause, "");
    }

    #[test]
    fn short_growth_burst_does_not_trip_slope() {
        let base = 1_700_000_000_000u64;
        // 10 min of +40 MB/min growth on low absolute values (6 samples, 2 min apart).
        let history: Vec<Slow> = (0..6)
            .map(|i| {
                let mins = i as f64 * 2.0;
                mk_slow(
                    base + i * 2 * 60 * 1000,
                    300.0 + mins * 40.0,
                    200.0 + mins * 40.0,
                    150,
                )
            })
            .collect();
        let v = assess(&history, &[]);
        assert!(!v.overlay_leak);
        assert!(!v.dwm_vram_bloat);
        assert!(!v.dwm_handle_bloat);
        assert!(!v.dwm_cpu_bound);
        assert_eq!(v.likely_cause, "");
    }

    #[test]
    fn cpu_bound_needs_three_windows() {
        let bad = FastWindow {
            dwm_pid: Some(2704),
            cpu_pct_of_core: 55.0,
            ms_per_switch: Some(5.5),
        };
        let good = FastWindow {
            dwm_pid: Some(2704),
            cpu_pct_of_core: 12.0,
            ms_per_switch: Some(1.0),
        };
        assert!(!assess(&[], &[bad.clone(), bad.clone(), good]).dwm_cpu_bound);
        assert!(!assess(&[], &[bad.clone(), bad.clone()]).dwm_cpu_bound);
        let v = assess(&[], &[bad.clone(), bad.clone(), bad]);
        assert!(v.dwm_cpu_bound);
        assert_eq!(v.likely_cause, "dwm_bloat");
    }

    #[test]
    fn handle_bloat_relative_to_minimum() {
        let base = 1_700_000_000_000u64;
        let h_trip = vec![
            mk_slow(base, 400.0, 200.0, 200),
            mk_slow(base + 300_000, 400.0, 200.0, 950),
        ];
        assert!(assess(&h_trip, &[]).dwm_handle_bloat);

        let h_ok = vec![
            mk_slow(base, 400.0, 200.0, 200),
            mk_slow(base + 300_000, 400.0, 200.0, 850),
        ];
        assert!(!assess(&h_ok, &[]).dwm_handle_bloat);
    }

    #[test]
    fn pid_from_pdh_instance() {
        assert_eq!(
            pid_of_instance("pid_2704_luid_0x00000000_0x0000D1B5_phys_0"),
            Some(2704)
        );
        assert_eq!(pid_of_instance("pid_x"), None);
        assert_eq!(pid_of_instance(""), None);
    }

    #[test]
    fn parses_synthetic_process_table() {
        let proc_sz = std::mem::size_of::<SysProc>();
        let thr_sz = std::mem::size_of::<SysThread>();

        let name1: Vec<u16> = "dwm.exe".encode_utf16().collect();
        let name2: Vec<u16> = "NVIDIA Overlay.exe".encode_utf16().collect();

        let e1_off = 0usize;
        let e1_name_off = proc_sz + 2 * thr_sz;
        let e2_off = align_up(e1_name_off + name1.len() * 2, 8).unwrap();
        let e2_name_off = e2_off + proc_sz + thr_sz;
        let total = align_up(e2_name_off + name2.len() * 2, 8).unwrap();

        let mut words = vec![0u64; total / 8];
        let base_ptr = words.as_mut_ptr().cast::<u8>();

        // SAFETY: All offsets are computed within `total == words.len() * 8`.
        unsafe {
            // Copy UTF-16 names into the buffer first.
            std::ptr::copy_nonoverlapping(
                name1.as_ptr().cast::<u8>(),
                base_ptr.add(e1_name_off),
                name1.len() * 2,
            );
            std::ptr::copy_nonoverlapping(
                name2.as_ptr().cast::<u8>(),
                base_ptr.add(e2_name_off),
                name2.len() * 2,
            );

            // Process 1: dwm.exe with 2 threads.
            let mut p1: SysProc = std::mem::zeroed();
            p1.next_entry_offset = (e2_off - e1_off) as u32;
            p1.number_of_threads = 2;
            p1.unique_process_id = 2704;
            p1.handle_count = 1600;
            p1.session_id = 1;
            p1.pagefile_usage = 1024 * 1024 * 500;
            p1.image_name = UnicodeString {
                length: (name1.len() * 2) as u16,
                maximum_length: (name1.len() * 2) as u16,
                buffer: base_ptr.add(e1_name_off).cast::<u16>(),
            };
            base_ptr.add(e1_off).cast::<SysProc>().write_unaligned(p1);

            let mut t1: SysThread = std::mem::zeroed();
            t1.client_id_thread = 2776;
            t1.priority = 30;
            t1.kernel_time = 100_000;
            t1.user_time = 200_000;
            t1.context_switches = 420;
            base_ptr
                .add(e1_off + proc_sz)
                .cast::<SysThread>()
                .write_unaligned(t1);

            let mut t2: SysThread = std::mem::zeroed();
            t2.client_id_thread = 2777;
            t2.priority = 13;
            t2.kernel_time = 10_000;
            t2.user_time = 20_000;
            t2.context_switches = 99;
            base_ptr
                .add(e1_off + proc_sz + thr_sz)
                .cast::<SysThread>()
                .write_unaligned(t2);

            // Process 2: NVIDIA Overlay.exe with 1 thread.
            let mut p2: SysProc = std::mem::zeroed();
            p2.next_entry_offset = 0;
            p2.number_of_threads = 1;
            p2.unique_process_id = 26252;
            p2.handle_count = 900;
            p2.session_id = 1;
            p2.image_name = UnicodeString {
                length: (name2.len() * 2) as u16,
                maximum_length: (name2.len() * 2) as u16,
                buffer: base_ptr.add(e2_name_off).cast::<u16>(),
            };
            base_ptr.add(e2_off).cast::<SysProc>().write_unaligned(p2);

            let mut t3: SysThread = std::mem::zeroed();
            t3.client_id_thread = 30001;
            t3.priority = 8;
            t3.context_switches = 777;
            base_ptr
                .add(e2_off + proc_sz)
                .cast::<SysThread>()
                .write_unaligned(t3);
        }

        let parsed = parse_process_table(view_bytes(&words, total));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "dwm.exe");
        assert_eq!(parsed[0].pid, 2704);
        assert_eq!(parsed[0].threads_count, 2);
        assert_eq!(parsed[0].threads.len(), 2);
        assert_eq!(parsed[0].threads[0].tid, 2776);
        assert_eq!(parsed[0].threads[0].priority, 30);
        assert_eq!(parsed[0].threads[0].cpu_100ns, 300_000);
        assert_eq!(parsed[0].threads[0].context_switches, 420);
        assert_eq!(parsed[0].threads[1].context_switches, 99);

        assert_eq!(parsed[1].name, "NVIDIA Overlay.exe");
        assert_eq!(parsed[1].pid, 26252);
        assert_eq!(parsed[1].threads_count, 1);
        assert_eq!(parsed[1].threads.len(), 1);
        assert_eq!(parsed[1].threads[0].context_switches, 777);

        // Corrupted NextEntryOffset pointing past the end must stop cleanly without panicking.
        // SAFETY: `e2_off..e2_off + proc_sz` lies inside `words`.
        unsafe {
            let p2_ptr = base_ptr.add(e2_off).cast::<SysProc>();
            let mut p2 = p2_ptr.read_unaligned();
            p2.next_entry_offset = 0x00FF_FFFF;
            p2_ptr.write_unaligned(p2);
        }
        let parsed_corrupt = parse_process_table(view_bytes(&words, total));
        assert_eq!(parsed_corrupt.len(), 2);
    }

    #[test]
    fn parses_synthetic_object_types() {
        let entry_sz = std::mem::size_of::<ObjectTypeInfo>();
        // Odd UTF-16 lengths (11 chars -> 22 B, max 24 B; 5 chars -> 10 B, max 12 B -> pads by 4 B).
        let n1: Vec<u16> = "Composition".encode_utf16().chain(std::iter::once(0)).collect(); // 12 u16 = 24 B
        let n0: Vec<u16> = "Event".encode_utf16().chain(std::iter::once(0)).collect(); // 6 u16 = 12 B (non-8-aligned!)

        let e0_off = 8usize;
        let e0_str_off = e0_off + entry_sz;
        let e1_off = align_up(e0_str_off + n0.len() * 2, 8).unwrap();
        assert_eq!(e1_off - (e0_str_off + n0.len() * 2), 4, "must exercise 8-byte padding");
        let e1_str_off = e1_off + entry_sz;
        let total = align_up(e1_str_off + n1.len() * 2, 8).unwrap();

        let mut words = vec![0u64; total / 8];
        let base_ptr = words.as_mut_ptr().cast::<u8>();

        // SAFETY: All offsets lie inside `total == words.len() * 8`.
        unsafe {
            // Header: NumberOfTypes = 2.
            base_ptr.cast::<u32>().write_unaligned(2u32);

            std::ptr::copy_nonoverlapping(
                n0.as_ptr().cast::<u8>(),
                base_ptr.add(e0_str_off),
                n0.len() * 2,
            );
            std::ptr::copy_nonoverlapping(
                n1.as_ptr().cast::<u8>(),
                base_ptr.add(e1_str_off),
                n1.len() * 2,
            );

            let mut o0: ObjectTypeInfo = std::mem::zeroed();
            o0.type_name = UnicodeString {
                length: ((n0.len() - 1) * 2) as u16,
                maximum_length: (n0.len() * 2) as u16,
                buffer: base_ptr.add(e0_str_off).cast::<u16>(),
            };
            o0.type_index = 17;
            o0.total_number_of_objects = 500;
            o0.total_number_of_handles = 600;
            base_ptr
                .add(e0_off)
                .cast::<ObjectTypeInfo>()
                .write_unaligned(o0);

            let mut o1: ObjectTypeInfo = std::mem::zeroed();
            o1.type_name = UnicodeString {
                length: ((n1.len() - 1) * 2) as u16,
                maximum_length: (n1.len() * 2) as u16,
                buffer: base_ptr.add(e1_str_off).cast::<u16>(),
            };
            o1.type_index = 54;
            o1.total_number_of_objects = 1400;
            o1.total_number_of_handles = 1500;
            base_ptr
                .add(e1_off)
                .cast::<ObjectTypeInfo>()
                .write_unaligned(o1);
        }

        let (map, totals) = parse_object_types(view_bytes(&words, total));
        assert_eq!(map.get(&17).map(String::as_str), Some("Event"));
        assert_eq!(map.get(&54).map(String::as_str), Some("Composition"));
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].name, "Composition");
        assert_eq!(totals[0].objects, 1400);
        assert_eq!(totals[0].handles, 1500);
    }

    #[test]
    #[ignore]
    fn live_capture_prints_report() {
        let report = capture(Duration::from_secs(5));
        println!("{}", format_report(&report));
    }
}
