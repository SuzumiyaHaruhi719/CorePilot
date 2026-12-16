//! System optimization actions. Memory ops use the documented
//! `NtSetSystemInformation` memory-list commands (like RAMMap / ISLC).

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken, TerminateProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};

use crate::error::{CoreError, CoreResult};
use crate::win_util::system_tool;

#[link(name = "ntdll")]
extern "system" {
    fn NtSetSystemInformation(info_class: i32, info: *mut c_void, len: u32) -> i32;
}

const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
const MEMORY_EMPTY_WORKING_SETS: u32 = 2;
const MEMORY_FLUSH_MODIFIED_LIST: u32 = 3;
const MEMORY_PURGE_STANDBY_LIST: u32 = 4;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PLAN_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
const PLAN_HIGH: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

#[derive(Serialize, Clone, Copy, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemDetail {
    pub total: u64,
    pub avail: u64,
    pub used: u64,
    pub load_pct: u32,
}

#[derive(Serialize, Clone, Copy, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct CleanResult {
    pub bytes: u64,
    pub files: u32,
}

pub fn enable_privilege(name: &str) -> CoreResult<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )?;
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut luid = LUID::default();
        let lookup = LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(wide.as_ptr()), &mut luid);
        if let Err(e) = lookup {
            let _ = CloseHandle(token);
            return Err(e.into());
        }
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let result = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
        let _ = CloseHandle(token);
        result?;
    }
    Ok(())
}

fn memory_command(command: u32) -> CoreResult<()> {
    enable_privilege("SeProfileSingleProcessPrivilege")?;
    unsafe {
        let mut cmd = command;
        let status = NtSetSystemInformation(
            SYSTEM_MEMORY_LIST_INFORMATION,
            &mut cmd as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if status != 0 {
            return Err(CoreError::Msg(format!(
                "NtSetSystemInformation failed: 0x{:08X}",
                status
            )));
        }
    }
    Ok(())
}

/// Empty the working sets of all processes (trim resident memory).
pub fn free_working_sets() -> CoreResult<()> {
    memory_command(MEMORY_EMPTY_WORKING_SETS)
}

/// Write the modified page list back to disk so those pages become standby —
/// RAMMap's "Empty Modified Page List"; run before a standby purge to free more.
pub fn flush_modified() -> CoreResult<()> {
    memory_command(MEMORY_FLUSH_MODIFIED_LIST)
}

/// Purge the standby list (cached memory) — frees "cached" RAM.
pub fn purge_standby() -> CoreResult<()> {
    memory_command(MEMORY_PURGE_STANDBY_LIST)
}

pub fn memory_detail() -> CoreResult<MemDetail> {
    unsafe {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..std::mem::zeroed()
        };
        GlobalMemoryStatusEx(&mut status)?;
        Ok(MemDetail {
            total: status.ullTotalPhys,
            avail: status.ullAvailPhys,
            used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
            load_pct: status.dwMemoryLoad,
        })
    }
}

/// Windows file attribute marking a reparse point (junction, symlink, mount
/// point, …). We never follow one of these during cleanup.
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_ATTRIBUTE_DIRECTORY_BIT: u32 = 0x10;

/// True if the symlink-level metadata describes a reparse point or symlink.
fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

/// An open handle on a directory that has been verified NOT to be a reparse
/// point. Opened without `FILE_SHARE_DELETE` so nobody can swap it for a
/// junction mid-walk while running elevated.
struct PinnedDir(HANDLE);

impl Drop for PinnedDir {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn pin_dir(path: &Path) -> Option<PinnedDir> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_LIST_DIRECTORY, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let handle = CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
        .ok()?;
        let pin = PinnedDir(handle);
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        GetFileInformationByHandle(pin.0, &mut info).ok()?;
        let attrs = info.dwFileAttributes;
        (attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0 && attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0)
            .then_some(pin)
    }
}

fn pinned_path(pin: &PinnedDir) -> Option<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED};
    let mut buf = vec![0u16; 1024];
    let len = unsafe { GetFinalPathNameByHandleW(pin.0, &mut buf, FILE_NAME_NORMALIZED) } as usize;
    (len > 0 && len < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

fn clean_dir(dir: &Path, acc: &mut CleanResult) {
    let Some(_pin) = pin_dir(dir) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) {
            if meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY_BIT != 0 {
                let _ = std::fs::remove_dir(&p);
            } else {
                let _ = std::fs::remove_file(&p);
            }
            continue;
        }
        if meta.is_dir() {
            clean_dir(&p, acc);
            let _ = std::fs::remove_dir(&p);
        } else {
            let len = meta.len();
            if std::fs::remove_file(&p).is_ok() {
                acc.bytes = acc.bytes.saturating_add(len);
                acc.files += 1;
            }
        }
    }
}

fn canonical_temp_root(path: &Path) -> Option<PathBuf> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if is_reparse_or_symlink(&meta) {
            return None;
        }
    }
    let real = std::fs::canonicalize(path).ok()?;
    real.is_dir().then_some(real)
}

fn clean_root(path: &Path, acc: &mut CleanResult) {
    let Some(root) = canonical_temp_root(path) else {
        return;
    };
    let Some(pin) = pin_dir(&root) else {
        return;
    };
    let same = pinned_path(&pin).is_some_and(|real| {
        real.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&root.as_os_str().to_string_lossy())
    });
    if same {
        clean_dir(&root, acc);
    }
}

/// Best-effort race-free cleanup of user + Windows temp directories (skips locked files).
pub fn clean_temp() -> CleanResult {
    let mut acc = CleanResult { bytes: 0, files: 0 };

    clean_root(&std::env::temp_dir(), &mut acc);

    let windir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from);
    if let Some(windir) = windir {
        clean_root(&windir.join("Temp"), &mut acc);
    }

    acc
}

pub fn flush_dns() -> CoreResult<()> {
    let status = std::process::Command::new(system_tool("ipconfig"))
        .arg("/flushdns")
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| CoreError::Msg(e.to_string()))?;
    if !status.success() {
        return Err(CoreError::Msg("ipconfig /flushdns failed".into()));
    }
    Ok(())
}

fn run_powercfg(args: &[&str]) -> CoreResult<()> {
    let status = std::process::Command::new(system_tool("powercfg"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| CoreError::Msg(e.to_string()))?;
    if !status.success() {
        return Err(CoreError::Msg("powercfg failed".into()));
    }
    Ok(())
}

/// Switch the active Windows power plan (`"balanced"` | `"high"` | `"ultimate"`).
pub fn set_power_plan(plan: &str) -> CoreResult<()> {
    use crate::tweaks::{POWER_ULTIMATE, POWER_ULTIMATE_COPY};
    let guid = match plan {
        "balanced" => PLAN_BALANCED,
        "high" => PLAN_HIGH,
        "ultimate" => {
            let _ = run_powercfg(&["-duplicatescheme", POWER_ULTIMATE, POWER_ULTIMATE_COPY]);
            POWER_ULTIMATE_COPY
        }
        _ => return Err(CoreError::Msg(format!("unknown power plan: {plan}"))),
    };
    run_powercfg(&["/setactive", guid])
}

pub fn get_power_plan() -> CoreResult<String> {
    let output = std::process::Command::new(system_tool("powercfg"))
        .args(["/getactivescheme"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| CoreError::Msg(e.to_string()))?;
    let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let name = if is_ultimate(&text) {
        "ultimate"
    } else if text.contains(PLAN_HIGH) {
        "high"
    } else if text.contains(PLAN_BALANCED) {
        "balanced"
    } else {
        "other"
    };
    Ok(name.to_string())
}

/// Detects CorePilot's copy, the hidden Ultimate template, or a user-made copy
/// by GUID or localized plan name (`"卓越性能"` / `"ultimate performance"`).
fn is_ultimate(active_scheme_lower: &str) -> bool {
    use crate::tweaks::{POWER_ULTIMATE, POWER_ULTIMATE_COPY};
    [
        POWER_ULTIMATE_COPY,
        POWER_ULTIMATE,
        "ultimate performance",
        "卓越性能",
    ]
    .iter()
    .any(|k| active_scheme_lower.contains(k))
}

// =============================================================================
// 清理残留进程 (one-click step "reap", commit 8088ba1)
// =============================================================================
// Ends orphaned agent/MCP helper process trees whose owning agent process is gone.
// Strictly verifies: orphaned root, >= 2 min old, every process in tree (conhost
// aside) is a helper image carrying an agent-helper signature, and re-checks the
// process creation time on the opened handle before terminating.

const HELPER_IMAGES: &[&str] = &[
    "node.exe",
    "cmd.exe",
    "bash.exe",
    "sh.exe",
    "python.exe",
    "pythonw.exe",
    "uv.exe",
    "uvx.exe",
    "bun.exe",
    "deno.exe",
    "powershell.exe",
    "pwsh.exe",
];

const HELPER_SIGNATURES: &[&str] = &[
    "@modelcontextprotocol/",
    "-mcp",
    "mcp-",
    "/mcp/",
    "_mcp",
    "mcp_",
    "/.claude/shell-snapshots/",
    "/.claude/hooks/",
];

const REAP_MIN_AGE_S: u64 = 120;

pub struct ReapProc {
    pub pid: u32,
    pub parent: u32,
    /// Creation time, seconds since the Unix epoch (sysinfo's `start_time`).
    pub start: u64,
    pub image: String,
    pub cmd: String,
}

#[derive(Serialize, Clone, Copy, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReapResult {
    pub trees: u32,
    pub killed: u32,
}

fn is_helper(p: &ReapProc) -> bool {
    HELPER_IMAGES.contains(&p.image.as_str())
        && HELPER_SIGNATURES.iter().any(|s| p.cmd.contains(s))
}

/// Trees to end, each as indices into `procs`, children first and root last. Pure.
pub fn leftover_trees(procs: &[ReapProc], now: u64) -> Vec<Vec<usize>> {
    let by_pid: HashMap<u32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let real_parent = |p: &ReapProc| {
        by_pid
            .get(&p.parent)
            .copied()
            .filter(|&pi| p.parent != p.pid && procs[pi].start <= p.start)
    };
    let mut kids: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, p) in procs.iter().enumerate() {
        if let Some(pi) = real_parent(p) {
            kids.entry(pi).or_default().push(i);
        }
    }
    let mut trees = Vec::new();
    for (root, p) in procs.iter().enumerate() {
        if !is_helper(p) || real_parent(p).is_some() || now.saturating_sub(p.start) < REAP_MIN_AGE_S
        {
            continue;
        }
        let (mut order, mut seen, mut stack, mut ok) =
            (Vec::new(), HashSet::new(), vec![(root, false)], true);
        while let Some((j, done)) = stack.pop() {
            if done {
                order.push(j);
                continue;
            }
            if !seen.insert(j) {
                continue;
            }
            if procs[j].image != "conhost.exe" && !is_helper(&procs[j]) {
                ok = false;
                break;
            }
            stack.push((j, true));
            stack.extend(kids.get(&j).into_iter().flatten().map(|&c| (c, false)));
        }
        if ok {
            trees.push(order);
        }
    }
    trees
}

fn reap_snapshot() -> Vec<ReapProc> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    sys.processes()
        .iter()
        .map(|(pid, p)| ReapProc {
            pid: pid.as_u32(),
            parent: p.parent().map_or(0, |x| x.as_u32()),
            start: p.start_time(),
            image: p.name().to_string_lossy().to_lowercase(),
            cmd: p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
                .replace('\\', "/")
                .replace('^', ""),
        })
        .collect()
}

fn handle_start_secs(h: HANDLE) -> Option<u64> {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) }.ok()?;
    let ticks = (u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime);
    (ticks / 10_000_000).checked_sub(11_644_473_600)
}

fn end_if_same(pid: u32, start: u64) -> bool {
    if crate::process::guard_critical_pid(pid).is_err() {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) else {
            return false;
        };
        let same = handle_start_secs(h).is_some_and(|s| s.abs_diff(start) <= 1);
        let ended = same && TerminateProcess(h, 1).is_ok();
        let _ = CloseHandle(h);
        ended
    }
}

pub fn reap_leftovers() -> CoreResult<ReapResult> {
    let procs = reap_snapshot();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut r = ReapResult {
        trees: 0,
        killed: 0,
    };
    for tree in leftover_trees(&procs, now) {
        let n = tree
            .iter()
            .filter(|&&i| end_if_same(procs[i].pid, procs[i].start))
            .count() as u32;
        if n > 0 {
            r.trees += 1;
            r.killed += n;
        }
    }
    Ok(r)
}

#[cfg(test)]
mod power_tests {
    use super::is_ultimate;

    #[test]
    fn ultimate_detected_by_guid_or_name() {
        assert!(is_ultimate(
            "power scheme guid: c09e7a11-0e5a-4d1f-b2c3-e9a42b02d5df  (卓越性能)"
        ));
        assert!(is_ultimate(
            "power scheme guid: 1234abcd-0000-0000-0000-000000000000  (ultimate performance)"
        ));
        assert!(!is_ultimate(
            "power scheme guid: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (高性能)"
        ));
    }
}

#[cfg(test)]
mod clean_tests {
    use super::*;

    #[test]
    fn junctions_are_unlinked_never_followed() {
        let base = std::env::temp_dir().join(format!("cp-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("a.tmp"), b"1234").unwrap();
        std::fs::write(root.join("sub").join("b.tmp"), b"56").unwrap();
        std::fs::write(outside.join("keep.txt"), b"precious").unwrap();
        let junction = root.join("link");
        let made = std::process::Command::new(system_tool("cmd"))
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(made, "mklink /J failed");

        let mut acc = CleanResult { bytes: 0, files: 0 };
        clean_root(&root, &mut acc);

        assert_eq!(acc.files, 2);
        assert_eq!(acc.bytes, 6);
        assert!(!junction.exists(), "junction should be unlinked");
        assert!(!root.join("sub").exists());
        assert_eq!(
            std::fs::read(outside.join("keep.txt")).unwrap(),
            b"precious"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_root_that_is_a_junction_is_refused() {
        let base = std::env::temp_dir().join(format!("cp-clean-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let target = base.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.txt"), b"x").unwrap();
        let link = base.join("rootlink");
        let made = std::process::Command::new(system_tool("cmd"))
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(made, "mklink /J failed");

        let mut acc = CleanResult { bytes: 0, files: 0 };
        clean_root(&link, &mut acc);
        assert_eq!(acc.files, 0);
        assert!(target.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod reap_tests {
    use super::*;

    fn p(pid: u32, parent: u32, start: u64, image: &str, cmd: &str) -> ReapProc {
        ReapProc {
            pid,
            parent,
            start,
            image: image.into(),
            cmd: cmd.into(),
        }
    }

    #[test]
    fn picks_only_whole_orphaned_helper_trees() {
        let now = 10_000;
        let procs = vec![
            p(1, 0, 0, "explorer.exe", ""),
            p(
                10,
                50,
                100,
                "cmd.exe",
                "cmd /c node c:/npm/firecrawl-mcp/dist/index.js",
            ),
            p(
                11,
                10,
                100,
                "node.exe",
                "node c:/npm/firecrawl-mcp/dist/index.js",
            ),
            p(12, 10, 100, "conhost.exe", "conhost.exe 0x4"),
            p(20, 1, 50, "claude.exe", "claude"),
            p(
                21,
                20,
                60,
                "cmd.exe",
                "cmd /c npx -y @modelcontextprotocol/server-pdf --stdio",
            ),
            p(30, 31, 100, "node.exe", "node chrome-devtools-mcp.js"),
            p(31, 1, 500, "notepad.exe", ""),
            p(40, 99, now - 30, "node.exe", "node x-mcp"),
            p(
                60,
                98,
                100,
                "bash.exe",
                "bash -c source /c/users/t/.claude/shell-snapshots/s.sh",
            ),
            p(61, 60, 100, "python.exe", "python tools/serve.py 8090"),
            p(70, 97, 100, "discord.exe", "discord --mcp-x"),
        ];
        let got: Vec<Vec<u32>> = leftover_trees(&procs, now)
            .into_iter()
            .map(|t| t.into_iter().map(|i| procs[i].pid).collect())
            .collect();
        assert_eq!(got.len(), 2, "{got:?}");
        let t10 = got.iter().find(|t| t.last() == Some(&10)).expect("tree 10");
        assert_eq!(t10.len(), 3);
        assert!(got.contains(&vec![30]));
    }
}
