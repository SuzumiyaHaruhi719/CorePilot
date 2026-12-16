//! Minimal, dependency-free DLL injector (Win32 `LoadLibraryW` technique).
//!
//! We deliberately hand-roll injection on the `windows` crate the project already
//! uses instead of pulling in a third-party injector.
//!
//! Technique (inject):
//!   0. If the module is already loaded in the target (ToolHelp snapshot), return
//!      early — injection is idempotent and never bumps the load count twice.
//!   1. `OpenProcess` with create-thread + VM rights.
//!   2. `VirtualAllocEx` a buffer for the DLL path (UTF-16, NUL-terminated).
//!   3. `WriteProcessMemory` the path into it.
//!   4. `CreateRemoteThread` whose start address is `LoadLibraryW`, arg = the
//!      remote path.
//!   5. Wait for the thread; a non-zero exit code = the `HMODULE` loaded OK.
//!
//! There is deliberately NO eject (`FreeLibrary`). A `FreeLibrary` from outside
//! unmaps the DLL while hudhook's Present hooks and window subclass still point
//! into it, crashing the game on its next frame or message. The DLL goes inert
//! instead when CorePilot stops targeting its PID (see `overlay_inject`).

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::s;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetExitCodeThread, OpenProcess, WaitForSingleObject,
    LPTHREAD_START_ROUTINE, PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION,
    PROCESS_VM_READ, PROCESS_VM_WRITE,
};

/// How long to wait for the remote LoadLibrary thread before giving up (ms).
const REMOTE_THREAD_TIMEOUT_MS: u32 = 10_000;

/// RAII process handle (always closed).
struct ProcHandle(HANDLE);
impl Drop for ProcHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// RAII thread handle (always closed).
struct ThreadHandle(HANDLE);
impl Drop for ThreadHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Open `pid` with the rights needed to inject.
fn open_for_inject(pid: u32) -> Result<ProcHandle, String> {
    let access = PROCESS_CREATE_THREAD
        | PROCESS_QUERY_INFORMATION
        | PROCESS_VM_OPERATION
        | PROCESS_VM_WRITE
        | PROCESS_VM_READ;
    let handle = unsafe { OpenProcess(access, false, pid) }
        .map_err(|e| format!("无法打开目标进程 (pid {pid}): {e}"))?;
    Ok(ProcHandle(handle))
}

/// Resolve a `kernel32.dll` export's address as an `LPTHREAD_START_ROUTINE`.
fn kernel32_proc(name: windows::core::PCSTR) -> Result<LPTHREAD_START_ROUTINE, String> {
    unsafe {
        let kernel32 =
            GetModuleHandleW(windows::core::w!("kernel32.dll")).map_err(|e| e.to_string())?;
        let proc = GetProcAddress(kernel32, name)
            .ok_or_else(|| "无法解析 kernel32 导出函数".to_string())?;
        Ok(Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(*mut c_void) -> u32,
        >(proc)))
    }
}

/// Run a remote thread `start(arg)` in `proc` and wait for it. Returns
/// `Ok(Some(code))` when the thread exits in time, `Ok(None)` on timeout so
/// the caller can avoid freeing the remote argument buffer while the late
/// thread may still read it.
fn run_remote_thread(
    proc: &ProcHandle,
    start: LPTHREAD_START_ROUTINE,
    arg: *const c_void,
) -> Result<Option<u32>, String> {
    unsafe {
        let thread = CreateRemoteThread(proc.0, None, 0, start, Some(arg), 0, None)
            .map_err(|e| format!("无法在目标进程创建远程线程: {e}"))?;
        let thread = ThreadHandle(thread);

        let wait = WaitForSingleObject(thread.0, REMOTE_THREAD_TIMEOUT_MS);
        if wait != WAIT_OBJECT_0 {
            return Ok(None);
        }
        let mut code: u32 = 0;
        GetExitCodeThread(thread.0, &mut code).map_err(|e| e.to_string())?;
        Ok(Some(code))
    }
}

/// Inject `dll_path` into `pid` via `LoadLibraryW`. Returns `Ok(())` on success.
pub fn inject(pid: u32, dll_path: &Path) -> Result<(), String> {
    let proc = open_for_inject(pid)?;

    // Idempotency guard: if our overlay module is already loaded in the target,
    // do not LoadLibraryW it again.
    if let Some(file_name) = dll_path.file_name().and_then(|n| n.to_str()) {
        if find_remote_module(pid, file_name).is_some() {
            return Ok(());
        }
    }

    let wide: Vec<u16> = dll_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let remote = VirtualAllocEx(
            proc.0,
            None,
            bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            return Err("目标进程内存分配失败 (VirtualAllocEx)".to_string());
        }
        let remote_guard = RemoteAlloc {
            proc: proc.0,
            addr: remote,
        };

        let mut written = 0usize;
        WriteProcessMemory(
            proc.0,
            remote,
            wide.as_ptr() as *const c_void,
            bytes,
            Some(&mut written),
        )
        .map_err(|e| format!("写入目标进程内存失败: {e}"))?;
        if written != bytes {
            return Err("写入目标进程内存不完整".to_string());
        }

        let load_library = kernel32_proc(s!("LoadLibraryW"))?;
        let Some(code) = run_remote_thread(&proc, load_library, remote)? else {
            // The game is suspended / holding its loader lock. Freeing the path
            // now would let the late-running thread read freed memory, so leak
            // the few hundred bytes instead.
            std::mem::forget(remote_guard);
            return Err("远程线程超时（目标进程无响应）".to_string());
        };

        drop(remote_guard);

        if code == 0 {
            return Err("LoadLibrary 在目标进程中失败（DLL 未加载）".to_string());
        }
    }
    Ok(())
}

/// RAII for a `VirtualAllocEx` region in another process.
struct RemoteAlloc {
    proc: HANDLE,
    addr: *mut c_void,
}
impl Drop for RemoteAlloc {
    fn drop(&mut self) {
        unsafe {
            let _ = VirtualFreeEx(self.proc, self.addr, 0, MEM_RELEASE);
        }
    }
}

/// Find the remote base address of a loaded module named `dll_name`
/// (case-insensitive) in `pid`, via a ToolHelp module snapshot.
fn find_remote_module(pid: u32, dll_name: &str) -> Option<HMODULE> {
    let target = dll_name.to_lowercase();
    unsafe {
        let snapshot =
            CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid).ok()?;
        let snapshot = ProcHandle(snapshot);
        let mut entry = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        if Module32FirstW(snapshot.0, &mut entry).is_err() {
            return None;
        }
        loop {
            let end = entry
                .szModule
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szModule.len());
            let name = String::from_utf16_lossy(&entry.szModule[..end]).to_lowercase();
            if name == target {
                return Some(HMODULE(entry.modBaseAddr as *mut c_void));
            }
            if Module32NextW(snapshot.0, &mut entry).is_err() {
                break;
            }
        }
    }
    None
}
