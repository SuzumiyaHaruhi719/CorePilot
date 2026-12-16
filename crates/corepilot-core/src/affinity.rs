//! Process CPU affinity + priority control via Win32.

use std::collections::HashMap;

use crate::error::{CoreError, CoreResult};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessAffinityMask, OpenProcess, QueryFullProcessImageNameW, SetPriorityClass,
    SetProcessAffinityMask, NORMAL_PRIORITY_CLASS, PROCESS_CREATION_FLAGS, PROCESS_NAME_WIN32,
    PROCESS_QUERY_INFORMATION, PROCESS_SET_INFORMATION, REALTIME_PRIORITY_CLASS,
};

/// Metadata recorded for a PID actively modified by CorePilot's scheduler so
/// disabling the scheduler can safely restore it without touching recycled PIDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedAffinity {
    pub name_lc: String,
    pub reset_priority: bool,
}

/// Summary returned by bulk affinity restore operations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AffinityResetReport {
    pub restored: usize,
    pub failed: usize,
}

/// Ultra-lightweight `TH32CS_SNAPPROCESS` PID + lowercased exe basename snapshot.
/// Takes `<0.3 ms` with zero `TH32CS_SNAPTHREAD`, zero PDH, and zero `OpenProcess`
/// calls so Daemon #5 (Affinity Enforcer) never causes micro-stutters during gaming.
pub fn enumerate_pids_lightweight() -> Vec<(u32, String)> {
    let mut out = Vec::with_capacity(256);
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid > 4 {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name_lc = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
                    if !name_lc.is_empty() && !crate::process::is_scheduling_protected_name(&name_lc) {
                        out.push((pid, name_lc));
                    }
                }
                entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

/// Restore every currently running non-critical process matching `patterns` (lowercased
/// exe names) back to full-core affinity (`sys_mask`) and normal priority if requested.
pub fn restore_group_members(
    patterns: &std::collections::HashSet<String>,
    reset_priority: bool,
) -> AffinityResetReport {
    let mut report = AffinityResetReport::default();
    if patterns.is_empty() {
        return report;
    }
    for (pid, name_lc) in enumerate_pids_lightweight() {
        if !patterns.contains(&name_lc) {
            continue;
        }
        unsafe {
            let Ok(handle) = OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION,
                false,
                pid,
            ) else {
                continue;
            };
            let live_ok = image_basename_lower(handle)
                .is_some_and(|live| live == name_lc && !crate::process::is_critical_name(&live));
            if live_ok {
                let mut proc_mask: usize = 0;
                let mut sys_mask: usize = 0;
                let mut affinity_failed = false;
                let mut touched = false;
                if GetProcessAffinityMask(handle, &mut proc_mask, &mut sys_mask).is_ok()
                    && should_restore_mask(proc_mask, sys_mask)
                {
                    if SetProcessAffinityMask(handle, sys_mask).is_ok() {
                        touched = true;
                    } else {
                        affinity_failed = true;
                    }
                }
                if reset_priority && SetPriorityClass(handle, NORMAL_PRIORITY_CLASS).is_ok() {
                    touched = true;
                }
                if affinity_failed {
                    report.failed += 1;
                } else if touched {
                    report.restored += 1;
                }
            }
            let _ = CloseHandle(handle);
        }
    }
    report
}

/// Pin a process to the given logical-CPU mask (group 0).
///
/// The mask is validated against the process's *system* affinity mask
/// (`GetProcessAffinityMask`): it must be non-zero and a subset of the CPUs the
/// process is actually allowed to run on. A zero mask is rejected by Windows
/// anyway, and a superset silently includes CPUs that don't exist for the
/// process — both are refused here with a clear error instead.
pub fn set_affinity(pid: u32, mask: u64) -> CoreResult<()> {
    // Defense in depth: refuse critical/system PIDs here too, so every caller
    // (IPC command surface and the CLI binary alike) is gated, not just the
    // ones that remember to call the guard first.
    crate::process::guard_scheduling_pid(pid)?;
    unsafe {
        let handle = OpenProcess(
            PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION,
            false,
            pid,
        )?;

        // Read the system affinity mask so we can validate the request against
        // the CPUs this process may actually use.
        let mut proc_mask: usize = 0;
        let mut sys_mask: usize = 0;
        if let Err(e) = GetProcessAffinityMask(handle, &mut proc_mask, &mut sys_mask) {
            let _ = CloseHandle(handle);
            return Err(CoreError::from(e));
        }
        let sys_mask = sys_mask as u64;

        if mask == 0 {
            let _ = CloseHandle(handle);
            return Err(CoreError::Msg("亲和性掩码不能为空".into()));
        }
        if mask & !sys_mask != 0 {
            let _ = CloseHandle(handle);
            return Err(CoreError::Msg(format!(
                "亲和性掩码超出该进程可用的逻辑处理器范围 (系统掩码: {sys_mask:#x})"
            )));
        }

        let result = SetProcessAffinityMask(handle, mask as usize);
        let _ = CloseHandle(handle);
        result?;
    }
    Ok(())
}

/// Returns (process affinity mask, system affinity mask).
pub fn get_affinity(pid: u32) -> CoreResult<(u64, u64)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_INFORMATION, false, pid)?;
        let mut process_mask: usize = 0;
        let mut system_mask: usize = 0;
        let result = GetProcessAffinityMask(handle, &mut process_mask, &mut system_mask);
        let _ = CloseHandle(handle);
        result?;
        Ok((process_mask as u64, system_mask as u64))
    }
}

/// HIGH_PRIORITY_CLASS — the safe ceiling we map a REALTIME request down to.
const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;

/// Set a Windows priority class (e.g. 0x80 = HIGH, 0x4000 = BELOW_NORMAL).
///
/// REALTIME (0x100) is never honored: at real-time priority a busy process can
/// starve kernel threads (input, disk, networking) and hang the whole machine.
/// A real-time request is transparently clamped down to HIGH instead.
pub fn set_priority(pid: u32, class: u32) -> CoreResult<()> {
    // Defense in depth: gate critical/system PIDs at the function boundary so
    // both the IPC command and the CLI binary are protected.
    crate::process::guard_scheduling_pid(pid)?;
    let class = if class == REALTIME_PRIORITY_CLASS.0 {
        HIGH_PRIORITY_CLASS
    } else {
        class
    };
    unsafe {
        let handle = OpenProcess(PROCESS_SET_INFORMATION, false, pid)?;
        let result = SetPriorityClass(handle, PROCESS_CREATION_FLAGS(class));
        let _ = CloseHandle(handle);
        result?;
    }
    Ok(())
}

/// True when `GetProcessAffinityMask` reports a valid single-group process
/// whose affinity is currently narrower than the system mask.
#[inline]
fn should_restore_mask(proc_mask: usize, sys_mask: usize) -> bool {
    sys_mask != 0 && proc_mask != 0 && proc_mask != sys_mask
}

/// Resolve lowercased executable basename from an already-open process handle.
unsafe fn image_basename_lower(handle: HANDLE) -> Option<String> {
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    if QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
        .is_err()
        || len == 0
    {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
    let name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Restore only the PIDs actively managed by CorePilot back to full-core
/// affinity (`sys_mask`) — and normal priority when CorePilot changed priority.
///
/// Validates each live PID's executable basename before mutating so recycled
/// PIDs and critical Windows processes are never touched. Exited or protected
/// PIDs are skipped cleanly without counting as errors.
pub fn restore_managed_affinities(entries: &[(u32, ManagedAffinity)]) -> AffinityResetReport {
    let mut report = AffinityResetReport::default();
    for (pid, rec) in entries {
        if *pid == 0 || *pid == 4 || crate::process::is_critical_name(&rec.name_lc) {
            continue;
        }
        unsafe {
            let Ok(handle) = OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION,
                false,
                *pid,
            ) else {
                continue;
            };

            let live_matches = image_basename_lower(handle).is_some_and(|live| {
                live == rec.name_lc && !crate::process::is_critical_name(&live)
            });
            if !live_matches {
                let _ = CloseHandle(handle);
                continue;
            }

            let mut proc_mask: usize = 0;
            let mut sys_mask: usize = 0;
            let mut affinity_failed = false;
            let mut touched = false;
            if GetProcessAffinityMask(handle, &mut proc_mask, &mut sys_mask).is_ok()
                && should_restore_mask(proc_mask, sys_mask)
            {
                if SetProcessAffinityMask(handle, sys_mask).is_ok() {
                    touched = true;
                } else {
                    affinity_failed = true;
                }
            }
            if rec.reset_priority && SetPriorityClass(handle, NORMAL_PRIORITY_CLASS).is_ok() {
                touched = true;
            }

            let _ = CloseHandle(handle);
            if affinity_failed {
                report.failed += 1;
            } else if touched {
                report.restored += 1;
            }
        }
    }
    report
}

/// One-shot sweep over all accessible non-critical processes, restoring any
/// process whose CPU affinity mask is narrower than `sys_mask` back to full
/// cores (`sys_mask`). Also resets priority to `NORMAL_PRIORITY_CLASS` only
/// for PIDs explicitly listed in `priority_reset_pids` (PIDs whose priority
/// CorePilot previously modified).
pub fn reset_all_restricted_affinities(
    priority_reset_pids: &HashMap<u32, String>,
) -> AffinityResetReport {
    let mut report = AffinityResetReport::default();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return report;
        };
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);

                if pid != 0 && pid != 4 && !crate::process::is_critical_name(&name) {
                    if let Ok(handle) = OpenProcess(
                        PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION,
                        false,
                        pid,
                    ) {
                        let critical_live = image_basename_lower(handle)
                            .is_some_and(|live| crate::process::is_critical_name(&live));
                        if !critical_live {
                            let mut proc_mask: usize = 0;
                            let mut sys_mask: usize = 0;
                            let mut affinity_failed = false;
                            let mut touched = false;
                            if GetProcessAffinityMask(handle, &mut proc_mask, &mut sys_mask).is_ok()
                                && should_restore_mask(proc_mask, sys_mask)
                            {
                                if SetProcessAffinityMask(handle, sys_mask).is_ok() {
                                    touched = true;
                                } else {
                                    affinity_failed = true;
                                }
                            }
                            if priority_reset_pids
                                .get(&pid)
                                .is_some_and(|expected| expected.eq_ignore_ascii_case(&name))
                                && SetPriorityClass(handle, NORMAL_PRIORITY_CLASS).is_ok()
                            {
                                touched = true;
                            }
                            if affinity_failed {
                                report.failed += 1;
                            } else if touched {
                                report.restored += 1;
                            }
                        }
                        let _ = CloseHandle(handle);
                    }
                }

                entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_restore_mask_handles_subset_full_and_multigroup() {
        assert!(should_restore_mask(0xFFFF_0000, 0xFFFF_FFFF));
        assert!(should_restore_mask(0x0000_FFFF, 0xFFFF_FFFF));
        assert!(!should_restore_mask(0xFFFF_FFFF, 0xFFFF_FFFF));
        // Multi-group processes report 0/0 from GetProcessAffinityMask and must be skipped.
        assert!(!should_restore_mask(0, 0));
        assert!(!should_restore_mask(0, 0xFFFF_FFFF));
        assert!(!should_restore_mask(0xFFFF_0000, 0));
    }

    #[test]
    fn restore_managed_affinities_skips_critical_and_missing_pids() {
        let entries = vec![
            (
                0,
                ManagedAffinity {
                    name_lc: "system".into(),
                    reset_priority: true,
                },
            ),
            (
                4,
                ManagedAffinity {
                    name_lc: "system".into(),
                    reset_priority: true,
                },
            ),
            (
                u32::MAX - 1,
                ManagedAffinity {
                    name_lc: "nonexistent.exe".into(),
                    reset_priority: false,
                },
            ),
        ];
        assert_eq!(
            restore_managed_affinities(&entries),
            AffinityResetReport {
                restored: 0,
                failed: 0
            }
        );
    }
}
