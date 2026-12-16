//! 定时任务 (Cron) and the memory-leak watcher.
//!
//! Full native port of `origin/main:src-tauri/src/automation.rs` (zero Tauri deps):
//! - Background jobs (`purge_standby`, `trim_ws`, `clean_temp`, `flush_dns`, `leak_alert`)
//!   run in `CoreRuntime` Daemon #14 and keep working while the window sits in the tray.
//! - Every task enforces a safe minimum interval here (not just in the UI).
//! - `purge_standby` supports ISLC-style condition triggering (`free < free_mb && standby > standby_mb`).
//! - Per-job `skip_in_game` strictly skips while `fps::game_running()` (a game is running, in
//!   front or not) so timed working-set trims / standby purges NEVER induce mid-game stutters.
//! - The memory-leak watcher tracks every process's private bytes and the Windows kernel
//!   paged/non-paged pools once a minute for 60 minutes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Serialize;

pub use crate::store::AutomationJobCfg as JobCfg;

const MB: u64 = 1024 * 1024;

// =============================================================================
// Windows Memory Lists (`NtQuerySystemInformation(80)`) & Full Breakdown
// =============================================================================

#[repr(C)]
#[derive(Default)]
struct SysMemList {
    zero: usize,
    free: usize,
    modified: usize,
    modified_no_write: usize,
    bad: usize,
    standby: [usize; 8],
    repurposed: [usize; 8],
    modified_pagefile: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: i32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemLists {
    pub free: u64,
    pub standby: u64,
    pub modified: u64,
    pub total: u64,
}

/// Complete physical + list + commit memory breakdown for the Optimize telemetry card.
#[derive(Serialize, Clone, Copy, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryBreakdown {
    pub total: u64,
    pub avail: u64,
    pub used: u64,
    pub load_pct: u32,
    pub free_list: Option<u64>,
    pub standby_list: Option<u64>,
    pub modified_list: Option<u64>,
    pub commit_used: Option<u64>,
    pub commit_limit: Option<u64>,
}

static PRIV: AtomicBool = AtomicBool::new(false);

fn page_size() -> u64 {
    use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    let mut si = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut si) };
    (si.dwPageSize as u64).max(4096)
}

/// Free (+zeroed), standby, and modified page lists — what RAMMap shows.
pub fn mem_lists() -> Option<MemLists> {
    if !PRIV.load(Ordering::Relaxed) {
        crate::optimize::enable_privilege("SeProfileSingleProcessPrivilege").ok()?;
        PRIV.store(true, Ordering::Relaxed);
    }
    let mut info = SysMemList::default();
    let mut ret = 0u32;
    let st = unsafe {
        NtQuerySystemInformation(
            80,
            &mut info as *mut _ as *mut c_void,
            std::mem::size_of::<SysMemList>() as u32,
            &mut ret,
        )
    };
    if st != 0 {
        return None;
    }
    let page = page_size();
    Some(MemLists {
        free: (info.free + info.zero) as u64 * page,
        standby: info.standby.iter().sum::<usize>() as u64 * page,
        modified: info.modified as u64 * page,
        total: crate::optimize::memory_detail()
            .map(|m| m.total)
            .unwrap_or(0),
    })
}

/// Physical RAM + Standby/Modified lists + Committed/Pagefile telemetry (honest Win32 readings).
pub fn memory_breakdown() -> Option<MemoryBreakdown> {
    use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};

    let detail = crate::optimize::memory_detail().ok()?;
    let lists = mem_lists();
    let commit = unsafe {
        let mut pi = PERFORMANCE_INFORMATION {
            cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
            ..Default::default()
        };
        GetPerformanceInfo(&mut pi, pi.cb).ok().map(|_| {
            let p = pi.PageSize as u64;
            (pi.CommitTotal as u64 * p, pi.CommitLimit as u64 * p)
        })
    };
    Some(MemoryBreakdown {
        total: detail.total,
        avail: detail.avail,
        used: detail.used,
        load_pct: detail.load_pct,
        free_list: lists.map(|l| l.free),
        standby_list: lists.map(|l| l.standby),
        modified_list: lists.map(|l| l.modified),
        commit_used: commit.map(|c| c.0),
        commit_limit: commit.map(|c| c.1),
    })
}

// =============================================================================
// Memory-Leak Watcher (60-minute sliding window, per-process + kernel pools)
// =============================================================================

const LEAK_WINDOW: usize = 60;
const LEAK_MIN_SAMPLES: usize = 15;
const LEAK_MIN_GROWTH: u64 = 300 * MB;
const LEAK_MIN_SLOPE_MB_MIN: f64 = 4.0;
const LEAK_MIN_RISING: f64 = 0.75;
const LEAK_MIN_UPS: f64 = 0.3;
const LEAK_MAX_JUMP_SHARE: f64 = 0.4;

struct Track {
    name: String,
    path: Option<String>,
    samples: VecDeque<u64>,
}

#[derive(Default)]
struct LeakState {
    procs: HashMap<(u32, u64), Track>,
    /// `(paged_pool, nonpaged_pool, commit_total, commit_limit)` per minute.
    kernel: VecDeque<(u64, u64, u64, u64)>,
    minutes: u64,
}

static LEAK: Lazy<Mutex<LeakState>> = Lazy::new(|| Mutex::new(LeakState::default()));

/// Least-squares slope (units per sample), total growth, and share of non-falling steps.
fn trend(v: &[u64]) -> (f64, u64, f64) {
    let n = v.len();
    if n < 2 {
        return (0.0, 0, 0.0);
    }
    let mean_x = (n - 1) as f64 / 2.0;
    let mean_y = v.iter().map(|&y| y as f64).sum::<f64>() / n as f64;
    let (mut num, mut den) = (0.0, 0.0);
    for (i, &y) in v.iter().enumerate() {
        let dx = i as f64 - mean_x;
        num += dx * (y as f64 - mean_y);
        den += dx * dx;
    }
    let rising = v
        .windows(2)
        .filter(|w| w[1] as f64 >= w[0] as f64 * 0.99)
        .count() as f64
        / (n - 1) as f64;
    (num / den, v[n - 1].saturating_sub(v[0]), rising)
}

/// Sustained, mostly-monotonic growth of private bytes — the signature of a leak.
pub fn is_leak(v: &[u64]) -> bool {
    if v.len() < LEAK_MIN_SAMPLES {
        return false;
    }
    let (slope, growth, rising) = trend(v);
    let steps = v.windows(2).map(|w| w[1] as i64 - w[0] as i64);
    let ups = steps.clone().filter(|&d| d > MB as i64).count() as f64 / (v.len() - 1) as f64;
    let max_jump = steps.max().unwrap_or(0).max(0) as f64;
    growth >= LEAK_MIN_GROWTH
        && slope / MB as f64 >= LEAK_MIN_SLOPE_MB_MIN
        && rising >= LEAK_MIN_RISING
        && ups >= LEAK_MIN_UPS
        && max_jump <= growth as f64 * LEAK_MAX_JUMP_SHARE
}

pub fn leak_sample() {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{
        GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION, PROCESS_MEMORY_COUNTERS,
        PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let mut seen: HashMap<(u32, u64), (String, u64)> = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let pid = e.th32ProcessID;
            if pid > 4 {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..len]);
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
                if let Ok(h) = h {
                    let (mut c, mut x, mut k, mut u) = (
                        FILETIME::default(),
                        FILETIME::default(),
                        FILETIME::default(),
                        FILETIME::default(),
                    );
                    let born = if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() {
                        ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64
                    } else {
                        0
                    };
                    let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
                        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                        ..Default::default()
                    };
                    if GetProcessMemoryInfo(
                        h,
                        &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                        pmc.cb,
                    )
                    .is_ok()
                    {
                        seen.insert((pid, born), (name, pmc.PrivateUsage as u64));
                    }
                    let _ = CloseHandle(h);
                }
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }

    let kernel = unsafe {
        let mut pi = PERFORMANCE_INFORMATION {
            cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
            ..Default::default()
        };
        GetPerformanceInfo(&mut pi, pi.cb).ok().map(|_| {
            let p = pi.PageSize as u64;
            (
                pi.KernelPaged as u64 * p,
                pi.KernelNonpaged as u64 * p,
                pi.CommitTotal as u64 * p,
                pi.CommitLimit as u64 * p,
            )
        })
    };

    let new_pids: Vec<(u32, u64)> = {
        let st = LEAK.lock();
        seen.keys()
            .filter(|k| !st.procs.contains_key(k))
            .copied()
            .collect()
    };
    let paths: HashMap<(u32, u64), Option<String>> = new_pids
        .into_iter()
        .map(|k| (k, crate::fps::process_image_path(k.0)))
        .collect();

    let mut st = LEAK.lock();
    st.procs.retain(|k, _| seen.contains_key(k));
    for (k, (name, private)) in seen {
        let t = st.procs.entry(k).or_insert_with(|| Track {
            name,
            path: paths.get(&k).cloned().flatten(),
            samples: VecDeque::new(),
        });
        t.samples.push_back(private);
        if t.samples.len() > LEAK_WINDOW {
            t.samples.pop_front();
        }
    }
    if let Some(k) = kernel {
        st.kernel.push_back(k);
        if st.kernel.len() > LEAK_WINDOW {
            st.kernel.pop_front();
        }
    }
    st.minutes += 1;

    // Prune exited processes from ALERTED so it stays bounded over multi-day uptime.
    let live_alert_keys: HashSet<(u32, String)> = st
        .procs
        .iter()
        .map(|(&(pid, _), t)| (pid, t.name.clone()))
        .collect();
    drop(st);
    ALERTED
        .lock()
        .retain(|k| (k.0 == 0 && k.1 == "kernel") || live_alert_keys.contains(k));
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LeakSuspect {
    pub pid: u32,
    pub name: String,
    pub path: Option<String>,
    pub private_bytes: u64,
    pub growth_bytes: u64,
    pub slope_mb_per_min: f64,
    pub minutes: u64,
    pub trend: Vec<u64>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KernelMem {
    pub paged: u64,
    pub nonpaged: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub nonpaged_slope_mb_per_min: f64,
    pub paged_slope_mb_per_min: f64,
    pub nonpaged_trend: Vec<u64>,
    pub leak: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LeakReport {
    pub suspects: Vec<LeakSuspect>,
    pub growers: Vec<LeakSuspect>,
    pub kernel: Option<KernelMem>,
    pub minutes: u64,
    pub needed_minutes: u64,
}

impl Default for LeakReport {
    fn default() -> Self {
        Self {
            suspects: Vec::new(),
            growers: Vec::new(),
            kernel: None,
            minutes: 0,
            needed_minutes: LEAK_MIN_SAMPLES as u64,
        }
    }
}

fn suspect(k: &(u32, u64), t: &Track) -> LeakSuspect {
    let v: Vec<u64> = t.samples.iter().copied().collect();
    let (slope, growth, _) = trend(&v);
    LeakSuspect {
        pid: k.0,
        name: t.name.clone(),
        path: t.path.clone(),
        private_bytes: *v.last().unwrap_or(&0),
        growth_bytes: growth,
        slope_mb_per_min: slope / MB as f64,
        minutes: v.len() as u64,
        trend: v.iter().map(|b| b / MB).collect(),
    }
}

pub fn leak_report_now() -> LeakReport {
    let st = LEAK.lock();
    let mut suspects = Vec::new();
    let mut growers = Vec::new();
    for (k, t) in &st.procs {
        let v: Vec<u64> = t.samples.iter().copied().collect();
        if is_leak(&v) {
            suspects.push(suspect(k, t));
        } else if v.len() >= 5 && v[v.len() - 1] > v[0] + 50 * MB {
            growers.push(suspect(k, t));
        }
    }
    suspects.sort_by_key(|s| std::cmp::Reverse(s.growth_bytes));
    growers.sort_by_key(|s| std::cmp::Reverse(s.growth_bytes));
    growers.truncate(8);

    let kernel = st.kernel.back().map(|&(paged, nonpaged, commit, commit_limit)| {
        let np: Vec<u64> = st.kernel.iter().map(|x| x.1).collect();
        let pp: Vec<u64> = st.kernel.iter().map(|x| x.0).collect();
        let (ns, _, nr) = trend(&np);
        let (ps, _, _) = trend(&pp);
        KernelMem {
            paged,
            nonpaged,
            commit,
            commit_limit,
            nonpaged_slope_mb_per_min: ns / MB as f64,
            paged_slope_mb_per_min: ps / MB as f64,
            nonpaged_trend: np.iter().map(|b| b / MB).collect(),
            leak: np.len() >= LEAK_MIN_SAMPLES
                && nonpaged >= 1024 * MB
                && ns / MB as f64 >= 2.0
                && nr >= LEAK_MIN_RISING,
        }
    });

    LeakReport {
        suspects,
        growers,
        kernel,
        minutes: st.minutes,
        needed_minutes: LEAK_MIN_SAMPLES as u64,
    }
}

// =============================================================================
// Background Cron Scheduler (safe minimum intervals + ISLC condition trigger)
// =============================================================================

/// Minimum allowed interval (seconds) for each automation task.
pub fn min_secs(task: &str) -> Option<u64> {
    match task {
        "trim_ws" => Some(300),
        "purge_standby" => Some(300),
        "clean_temp" => Some(3600),
        "flush_dns" => Some(600),
        "leak_alert" => Some(60),
        _ => None,
    }
}

/// Condition-triggered standby purge fires at most once per `COND_GAP`.
pub const COND_GAP: Duration = Duration::from_secs(60);
/// Condition-triggered standby list check cadence.
pub const COND_CHECK: Duration = Duration::from_secs(10);

static JOBS: Lazy<Mutex<Vec<JobCfg>>> = Lazy::new(|| Mutex::new(Vec::new()));
static LAST: Lazy<Mutex<HashMap<String, Instant>>> = Lazy::new(|| Mutex::new(HashMap::new()));
static HISTORY: Lazy<Mutex<VecDeque<RunRecord>>> = Lazy::new(|| Mutex::new(VecDeque::new()));
static ALERTED: Lazy<Mutex<HashSet<(u32, String)>>> = Lazy::new(|| Mutex::new(HashSet::new()));

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub at: f64,
    pub id: String,
    pub task: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoStatus {
    pub history: Vec<RunRecord>,
    /// Job ID -> seconds remaining until next interval run (`cond` jobs omitted).
    pub next: HashMap<String, u64>,
    pub mem: Option<MemLists>,
}

/// Trust-boundary validation: drop unknown tasks, clamp intervals to safe minimums,
/// clamp memory thresholds, and restrict `cond` to `purge_standby`.
pub fn sanitize(jobs: Vec<JobCfg>) -> Vec<JobCfg> {
    jobs.into_iter()
        .filter(|j| j.id.len() <= 64)
        .filter_map(|mut j| {
            let min = min_secs(&j.task)?;
            j.every_secs = j.every_secs.max(min);
            j.free_mb = j.free_mb.clamp(64, 1 << 20);
            j.standby_mb = j.standby_mb.min(1 << 20);
            j.cond &= j.task == "purge_standby";
            Some(j)
        })
        .take(32)
        .collect()
}

pub fn automation_config(jobs: Vec<JobCfg>) {
    let jobs = sanitize(jobs);
    let leak_enabled = jobs.iter().any(|j| j.enabled && j.task == "leak_alert");
    let mut last = LAST.lock();
    for j in &jobs {
        last.entry(j.id.clone()).or_insert_with(Instant::now);
    }
    *JOBS.lock() = jobs;
    if !leak_enabled {
        // Release leak-tracker history immediately when leak monitoring is disabled.
        let mut st = LEAK.lock();
        st.procs.clear();
        st.procs.shrink_to_fit();
        st.kernel.clear();
        st.kernel.shrink_to_fit();
        st.minutes = 0;
        drop(st);
        let mut alerted = ALERTED.lock();
        alerted.clear();
        alerted.shrink_to_fit();
    }
}

/// Returns `(any_enabled, any_cond_enabled, leak_alert_enabled)` so Daemon #14 can
/// park with 0 CPU when everything is disabled and sleep dynamically otherwise.
pub fn active_summary() -> (bool, bool, bool) {
    let jobs = JOBS.lock();
    let any_enabled = jobs.iter().any(|j| j.enabled);
    let any_cond = jobs.iter().any(|j| j.enabled && j.cond);
    let leak_enabled = jobs.iter().any(|j| j.enabled && j.task == "leak_alert");
    (any_enabled, any_cond, leak_enabled)
}

/// Seconds until the soonest interval-based enabled job is due.
pub fn seconds_until_next_due() -> Option<u64> {
    let jobs = JOBS.lock();
    let last = LAST.lock();
    jobs.iter()
        .filter(|j| j.enabled && !j.cond)
        .map(|j| {
            let since = last.get(&j.id).map(|t| t.elapsed().as_secs()).unwrap_or(0);
            j.every_secs.saturating_sub(since)
        })
        .min()
}

pub fn automation_status_blocking() -> AutoStatus {
    let last = LAST.lock().clone();
    let next = JOBS
        .lock()
        .iter()
        .filter(|j| j.enabled && !j.cond)
        .map(|j| {
            let since = last.get(&j.id).map(|t| t.elapsed().as_secs()).unwrap_or(0);
            (j.id.clone(), j.every_secs.saturating_sub(since))
        })
        .collect();
    AutoStatus {
        history: HISTORY.lock().iter().rev().cloned().collect(),
        next,
        mem: mem_lists(),
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn run_task(j: &JobCfg) -> Option<(bool, String)> {
    let mb = |b: u64| format!("{:.0} MB", b as f64 / MB as f64);
    Some(match j.task.as_str() {
        "trim_ws" => {
            let before = crate::optimize::memory_detail().ok().map(|m| m.avail);
            match crate::optimize::free_working_sets() {
                Ok(()) => {
                    let freed = before
                        .and_then(|b| {
                            crate::optimize::memory_detail()
                                .ok()
                                .map(|a| a.avail.saturating_sub(b))
                        })
                        .unwrap_or(0);
                    if freed >= MB {
                        (true, format!("工作集已释放 · 可用 +{}", mb(freed)))
                    } else {
                        (true, "工作集已释放".into())
                    }
                }
                Err(e) => (false, e.to_string()),
            }
        }
        "purge_standby" => {
            let before = mem_lists().map(|m| m.free).unwrap_or(0);
            match crate::optimize::purge_standby() {
                Ok(()) => (
                    true,
                    format!(
                        "空闲内存 +{}",
                        mb(mem_lists()
                            .map(|m| m.free)
                            .unwrap_or(0)
                            .saturating_sub(before))
                    ),
                ),
                Err(e) => (false, e.to_string()),
            }
        }
        "clean_temp" => {
            let r = crate::optimize::clean_temp();
            (true, format!("清理 {} · {} 个文件", mb(r.bytes), r.files))
        }
        "flush_dns" => match crate::optimize::flush_dns() {
            Ok(()) => (true, "DNS 缓存已刷新".into()),
            Err(e) => (false, e.to_string()),
        },
        "leak_alert" => {
            let report = leak_report_now();
            let mut alerted = ALERTED.lock();
            let fresh: Vec<String> = report
                .suspects
                .iter()
                .filter(|s| alerted.insert((s.pid, s.name.clone())))
                .map(|s| {
                    format!(
                        "{} +{} ({:.1} MB/min)",
                        s.name,
                        mb(s.growth_bytes),
                        s.slope_mb_per_min
                    )
                })
                .collect();
            let kernel = report
                .kernel
                .as_ref()
                .filter(|k| k.leak)
                .map(|k| format!("内核非分页池 {} 持续增长", mb(k.nonpaged)));
            let lines: Vec<String> = fresh
                .into_iter()
                .chain(kernel.filter(|_| alerted.insert((0, "kernel".into()))))
                .collect();
            if lines.is_empty() {
                return None;
            }
            (true, format!("疑似内存泄漏：{}", lines.join("；")))
        }
        _ => return None,
    })
}

fn push_history(rec: &RunRecord) {
    let mut h = HISTORY.lock();
    h.push_back(rec.clone());
    if h.len() > 80 {
        h.pop_front();
    }
}

/// Immediately execute one configured job by ID (for the UI "立即运行" button).
pub fn run_job_by_id_now(job_id: &str) -> Option<RunRecord> {
    let job = JOBS.lock().iter().find(|j| j.id == job_id).cloned()?;
    LAST.lock().insert(job.id.clone(), Instant::now());
    let (ok, detail) = match run_task(&job) {
        Some(res) => res,
        None if job.task == "leak_alert" => (true, "当前未发现疑似内存泄漏".into()),
        None => return None,
    };
    let rec = RunRecord {
        at: now_ms(),
        id: job.id,
        task: job.task,
        ok,
        detail,
    };
    push_history(&rec);
    Some(rec)
}

/// Execute one scheduler tick (blocking — run on Tokio's blocking pool).
/// Returns `(fired_records, deferred_by_game)` so the caller can back off to
/// a 20s sleep instead of busy-looping at 1s when due jobs are deferred by a game.
pub fn tick_once(need_leak_sample: bool, check_cond: bool) -> (Vec<RunRecord>, bool) {
    if need_leak_sample {
        leak_sample();
    }
    let jobs = JOBS.lock().clone();
    let mut in_game: Option<bool> = None;
    let mut fired = Vec::new();
    let mut deferred_by_game = false;

    for j in jobs.iter().filter(|j| j.enabled) {
        let since = LAST
            .lock()
            .get(&j.id)
            .map(|t| t.elapsed())
            .unwrap_or(Duration::MAX);
        let due = if j.cond {
            check_cond
                && since >= COND_GAP
                && mem_lists()
                    .is_some_and(|m| m.free < j.free_mb * MB && m.standby > j.standby_mb * MB)
        } else {
            since >= Duration::from_secs(j.every_secs)
        };
        if !due {
            continue;
        }
        // Strictly skip while a game is RUNNING, in front or not, so timed trim/purge never lags
        // one. Asking only about the window in front let every held-back job fire the moment the
        // user switched away from the game (2026-11-21: "打开corepilot对我的游戏帧数影响很大").
        if j.skip_in_game
            && j.task != "leak_alert"
            && *in_game.get_or_insert_with(crate::fps::game_running)
        {
            deferred_by_game = true;
            continue;
        }
        LAST.lock().insert(j.id.clone(), Instant::now());
        let Some((ok, detail)) = run_task(j) else {
            continue;
        };
        if !ok {
            tracing::warn!("automation {} ({}) failed: {detail}", j.id, j.task);
        }
        let rec = RunRecord {
            at: now_ms(),
            id: j.id.clone(),
            task: j.task.clone(),
            ok,
            detail,
        };
        push_history(&rec);
        fired.push(rec);
    }

    (fired, deferred_by_game)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leak_needs_sustained_monotonic_growth() {
        let rising: Vec<u64> = (0..20).map(|i| 500 * MB + i * 20 * MB).collect();
        assert!(is_leak(&rising));
        let saw: Vec<u64> = (0..20)
            .map(|i| 500 * MB + if i % 2 == 0 { 0 } else { 400 * MB })
            .collect();
        assert!(!is_leak(&saw), "fluctuating is not a leak");
        let slow: Vec<u64> = (0..20).map(|i| 500 * MB + i * MB).collect();
        assert!(!is_leak(&slow), "19 MB over 20 min is not a leak");
        assert!(!is_leak(&rising[..10]), "needs 15 minutes of history");
        let step: Vec<u64> = (0..33)
            .map(|i| 100 * MB + if i >= 4 { 1000 * MB } else { 0 })
            .collect();
        assert!(
            !is_leak(&step),
            "a single jump then a plateau is not a leak"
        );
        let bursty: Vec<u64> = (0..30).map(|i| 500 * MB + (i / 2) * 40 * MB).collect();
        assert!(is_leak(&bursty));
    }

    #[test]
    fn jobs_are_clamped_to_safe_minimums() {
        let j = |task: &str, every: u64| JobCfg {
            id: task.into(),
            task: task.into(),
            enabled: true,
            every_secs: every,
            cond: true,
            free_mb: 0,
            standby_mb: 0,
            skip_in_game: true,
        };
        let out = sanitize(vec![j("purge_standby", 10), j("trim_ws", 60), j("rm_rf", 1)]);
        assert_eq!(out.len(), 2, "unknown task dropped");
        assert_eq!(out[0].every_secs, 300);
        assert!(out[0].cond && out[0].free_mb >= 64);
        assert_eq!(out[1].every_secs, 300);
        assert!(!out[1].cond, "only standby purge can be conditional");
    }
}
