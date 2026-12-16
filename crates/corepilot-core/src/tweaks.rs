//! Reversible Windows performance tweaks — the "深度优化" feature.
//!
//! Every tweak is split into an `apply` (capture prior values + set optimized
//! value) and a `revert` (restore captured snapshot or Windows' documented
//! default). Registry writes use native Win32 `RegCreateKeyExW` / `RegSetValueExW`
//! so UCPD never blocks policy keys like Widgets (`AllowNewsAndInterests`).

use std::os::windows::process::CommandExt;
use std::process::Command;

use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_SET_VALUE, REG_DWORD, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
};

use crate::error::{CoreError, CoreResult};
use crate::win_util::system_tool;

/// `CREATE_NO_WINDOW` — never flash a console for helper processes.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn run(program: &str, args: &[&str]) -> CoreResult<()> {
    let out = Command::new(system_tool(program))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| CoreError::Msg(format!("{program} 启动失败: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if msg.is_empty() {
        msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    Err(CoreError::Msg(format!(
        "{program} {} 失败: {}",
        args.join(" "),
        if msg.is_empty() {
            "非零退出".into()
        } else {
            msg
        }
    )))
}

fn run_soft(program: &str, args: &[&str]) {
    let _ = Command::new(system_tool(program))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

fn run_capture(program: &str, args: &[&str]) -> (bool, String) {
    match Command::new(system_tool(program))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(out) => (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ),
        Err(_) => (false, String::new()),
    }
}

fn split_hive(key: &str) -> CoreResult<(HKEY, &str)> {
    let (hive, sub) = key.split_once('\\').unwrap_or((key, ""));
    let root = match hive.to_ascii_uppercase().as_str() {
        "HKLM" | "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKCU" | "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        "HKCR" | "HKEY_CLASSES_ROOT" => HKEY_CLASSES_ROOT,
        "HKU" | "HKEY_USERS" => HKEY_USERS,
        _ => return Err(CoreError::Msg(format!("未知的注册表根键: {key}"))),
    };
    Ok((root, sub))
}

fn parse_reg_num(data: &str) -> Option<u64> {
    let d = data.trim();
    match d.strip_prefix("0x").or_else(|| d.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => d.parse().ok(),
    }
}

fn reg_payload(kind: &str, data: &str) -> CoreResult<(REG_VALUE_TYPE, Vec<u8>)> {
    let bad = || CoreError::Msg(format!("无效的注册表数据 {kind} {data}"));
    Ok(match kind.to_ascii_uppercase().as_str() {
        "REG_DWORD" => (
            REG_DWORD,
            u32::try_from(parse_reg_num(data).ok_or_else(bad)?)
                .map_err(|_| bad())?
                .to_le_bytes()
                .to_vec(),
        ),
        "REG_QWORD" => (
            REG_QWORD,
            parse_reg_num(data)
                .ok_or_else(bad)?
                .to_le_bytes()
                .to_vec(),
        ),
        k @ ("REG_SZ" | "REG_EXPAND_SZ") => (
            if k == "REG_SZ" { REG_SZ } else { REG_EXPAND_SZ },
            data.encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect(),
        ),
        _ => return Err(CoreError::Msg(format!("不支持的注册表类型 {kind}"))),
    })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn reg_add(key: &str, name: &str, kind: &str, data: &str) -> CoreResult<()> {
    let (root, sub) = split_hive(key)?;
    let (ty, bytes) = reg_payload(kind, data)?;
    let fail = |what: &str, rc: WIN32_ERROR| {
        CoreError::Msg(format!("写入 {key}\\{name} 失败（{what} 错误 {}）", rc.0))
    };
    let (sub_w, name_w) = (wide(sub), wide(name));
    let mut hkey = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(sub_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(fail("RegCreateKeyExW", rc));
    }
    let rc = unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, ty, Some(&bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if rc != ERROR_SUCCESS {
        return Err(fail("RegSetValueExW", rc));
    }
    Ok(())
}

fn reg_del(key: &str, name: &str) {
    if let Ok((root, sub)) = split_hive(key) {
        let (sub_w, name_w) = (wide(sub), wide(name));
        unsafe {
            let _ = RegDeleteKeyValueW(root, PCWSTR(sub_w.as_ptr()), PCWSTR(name_w.as_ptr()));
        }
    }
}

fn sc_config(service: &str, start: &str) -> CoreResult<()> {
    run("sc", &["config", service, "start=", start])
}

fn powercfg(args: &[&str]) -> CoreResult<()> {
    run("powercfg", args)
}

fn ps(script: &str) -> CoreResult<()> {
    run(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", script],
    )
}

const MMCSS_GAMES: &str =
    r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games";
const MMCSS_PROFILE: &str =
    r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile";
const POWER_BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub(crate) const POWER_ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";
pub(crate) const POWER_ULTIMATE_COPY: &str = "c09e7a11-0e5a-4d1f-b2c3-e9a42b02d5df";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum Snapshot {
    #[serde(rename = "reg")]
    Reg {
        key: String,
        name: String,
        #[serde(rename = "type")]
        ty: Option<String>,
        data: Option<String>,
    },
    #[serde(rename = "service")]
    Service { name: String, start: Option<String> },
    #[serde(rename = "power")]
    Power { guid: Option<String> },
}

fn normalize_reg_data(ty: &str, raw: &str) -> String {
    let raw = raw.trim();
    if ty.eq_ignore_ascii_case("REG_DWORD") || ty.eq_ignore_ascii_case("REG_QWORD") {
        if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            if let Ok(v) = u64::from_str_radix(hex, 16) {
                return v.to_string();
            }
        }
    }
    raw.to_string()
}

fn parse_reg_query(stdout: &str, name: &str) -> Option<(String, String)> {
    for line in stdout.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with(name) {
            continue;
        }
        let (_, rest) = trimmed.split_once("REG_")?;
        let (ty_suffix, data) = rest
            .split_once(char::is_whitespace)
            .map_or((rest, ""), |(t, d)| (t, d.trim()));
        let ty = format!("REG_{ty_suffix}");
        return Some((ty.clone(), normalize_reg_data(&ty, data)));
    }
    None
}

fn capture_reg(key: &str, name: &str) -> Snapshot {
    let (ok, stdout) = run_capture("reg", &["query", key, "/v", name]);
    if ok {
        if let Some((ty, data)) = parse_reg_query(&stdout, name) {
            return Snapshot::Reg {
                key: key.to_string(),
                name: name.to_string(),
                ty: Some(ty),
                data: Some(data),
            };
        }
    }
    Snapshot::Reg {
        key: key.to_string(),
        name: name.to_string(),
        ty: None,
        data: None,
    }
}

fn start_code_to_token(code: u32, label: &str) -> &'static str {
    match code {
        2 => {
            if label.to_uppercase().contains("DELAYED") {
                "delayed-auto"
            } else {
                "auto"
            }
        }
        3 => "demand",
        4 => "disabled",
        _ => "demand",
    }
}

fn capture_service(name: &str) -> Snapshot {
    let (ok, stdout) = run_capture("sc", &["qc", name]);
    let start = if ok {
        let mut found: Option<String> = None;
        for line in stdout.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("START_TYPE") {
                let rest = rest.trim_start_matches(':').trim();
                let (code, label) = rest
                    .split_once(char::is_whitespace)
                    .map_or((rest, ""), |(c, lbl)| (c.trim(), lbl.trim()));
                if let Ok(code) = code.parse::<u32>() {
                    found = Some(start_code_to_token(code, label).to_string());
                }
                break;
            }
        }
        found
    } else {
        None
    };
    Snapshot::Service {
        name: name.to_string(),
        start,
    }
}

fn capture_power() -> Snapshot {
    let (ok, stdout) = run_capture("powercfg", &["/getactivescheme"]);
    let guid = if ok {
        stdout.split_whitespace().find_map(|tok| {
            let t = tok.trim_matches(|c| c == '(' || c == ')');
            is_guid(t).then(|| t.to_string())
        })
    } else {
        None
    };
    Snapshot::Power { guid }
}

fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let lens = [8usize, 4, 4, 4, 12];
    parts.len() == 5
        && parts
            .iter()
            .zip(lens)
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

const KNOWN_TWEAKS: &[&str] = &[
    // safe
    "mmcss_gaming",
    "network_throttling_off",
    "foreground_boost",
    "menu_delay_0",
    "ntfs_lastaccess_off",
    "telemetry_off",
    "ultimate_power_plan",
    "game_dvr_off",
    // danger / system
    "defender_rt_off",
    "vbs_off",
    "smartscreen_off",
    "sysmain_off",
    "search_off",
    "auto_update_off",
];

pub fn is_known_tweak(id: &str) -> bool {
    KNOWN_TWEAKS.contains(&id) || reg_tweak(id).is_some()
}

struct RegSet {
    key: &'static str,
    name: &'static str,
    ty: &'static str,
    on: &'static str,
    off: Option<&'static str>,
}

const fn rs(
    key: &'static str,
    name: &'static str,
    ty: &'static str,
    on: &'static str,
    off: Option<&'static str>,
) -> RegSet {
    RegSet {
        key,
        name,
        ty,
        on,
        off,
    }
}

const GAMEBAR: &str = r"HKCU\Software\Microsoft\GameBar";
const MOUSE: &str = r"HKCU\Control Panel\Mouse";

const REG_TWEAKS: &[(&str, &[RegSet])] = &[
    (
        "game_mode_on",
        &[
            rs(GAMEBAR, "AutoGameModeEnabled", "REG_DWORD", "1", None),
            rs(GAMEBAR, "AllowAutoGameMode", "REG_DWORD", "1", None),
        ],
    ),
    (
        "mouse_accel_off",
        &[
            rs(MOUSE, "MouseSpeed", "REG_SZ", "0", Some("1")),
            rs(MOUSE, "MouseThreshold1", "REG_SZ", "0", Some("6")),
            rs(MOUSE, "MouseThreshold2", "REG_SZ", "0", Some("10")),
        ],
    ),
    (
        "startup_delay_off",
        &[rs(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize",
            "StartupDelayInMSec",
            "REG_DWORD",
            "0",
            None,
        )],
    ),
    (
        "background_apps_off",
        &[rs(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy",
            "LetAppsRunInBackground",
            "REG_DWORD",
            "2",
            None,
        )],
    ),
    (
        "power_throttling_off",
        &[rs(
            r"HKLM\SYSTEM\CurrentControlSet\Control\Power\PowerThrottling",
            "PowerThrottlingOff",
            "REG_DWORD",
            "1",
            None,
        )],
    ),
    (
        "global_timer_res",
        &[rs(
            r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\kernel",
            "GlobalTimerResolutionRequests",
            "REG_DWORD",
            "1",
            None,
        )],
    ),
    (
        "delivery_p2p_off",
        &[rs(
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization",
            "DODownloadMode",
            "REG_DWORD",
            "0",
            None,
        )],
    ),
    (
        "widgets_off",
        &[rs(
            r"HKLM\SOFTWARE\Policies\Microsoft\Dsh",
            "AllowNewsAndInterests",
            "REG_DWORD",
            "0",
            None,
        )],
    ),
    (
        "edge_preload_off",
        &[
            rs(
                r"HKLM\SOFTWARE\Policies\Microsoft\Edge",
                "StartupBoostEnabled",
                "REG_DWORD",
                "0",
                None,
            ),
            rs(
                r"HKLM\SOFTWARE\Policies\Microsoft\Edge",
                "BackgroundModeEnabled",
                "REG_DWORD",
                "0",
                None,
            ),
        ],
    ),
    (
        "transparency_off",
        &[rs(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "EnableTransparency",
            "REG_DWORD",
            "0",
            Some("1"),
        )],
    ),
    (
        "hags_on",
        &[rs(
            r"HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
            "HwSchMode",
            "REG_DWORD",
            "2",
            None,
        )],
    ),
];

fn reg_tweak(id: &str) -> Option<&'static [RegSet]> {
    REG_TWEAKS.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

#[derive(Debug, Clone, Copy)]
enum Target {
    Reg(&'static str, &'static str),
    Service(&'static str),
    Power,
}

const PRIORITY_CONTROL: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\PriorityControl";
const HVCI: &str =
    r"HKLM\SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity";
const EXPLORER: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer";
const WU_AU: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU";
const GAME_CONFIG: &str = r"HKCU\System\GameConfigStore";
const GAME_DVR_POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\GameDVR";

fn targets(id: &str) -> Vec<Target> {
    let mut v = static_targets(id).to_vec();
    if let Some(sets) = reg_tweak(id) {
        v.extend(sets.iter().map(|r| Target::Reg(r.key, r.name)));
    }
    v
}

fn static_targets(id: &str) -> &'static [Target] {
    use Target::{Power, Reg, Service};
    match id {
        "mmcss_gaming" => &[
            Reg(MMCSS_PROFILE, "SystemResponsiveness"),
            Reg(MMCSS_GAMES, "GPU Priority"),
            Reg(MMCSS_GAMES, "Priority"),
            Reg(MMCSS_GAMES, "Scheduling Category"),
            Reg(MMCSS_GAMES, "SFIO Priority"),
        ],
        "network_throttling_off" => &[Reg(MMCSS_PROFILE, "NetworkThrottlingIndex")],
        "foreground_boost" => &[Reg(PRIORITY_CONTROL, "Win32PrioritySeparation")],
        "menu_delay_0" => &[Reg(r"HKCU\Control Panel\Desktop", "MenuShowDelay")],
        "ntfs_lastaccess_off" => &[Reg(
            r"HKLM\SYSTEM\CurrentControlSet\Control\FileSystem",
            "NtfsDisableLastAccessUpdate",
        )],
        "telemetry_off" => &[Service("DiagTrack"), Service("dmwappushservice")],
        "ultimate_power_plan" => &[Power],
        "game_dvr_off" => &[
            Reg(GAME_CONFIG, "GameDVR_Enabled"),
            Reg(GAME_DVR_POLICY, "AllowGameDVR"),
        ],
        "defender_rt_off" => &[],
        "vbs_off" => &[Reg(HVCI, "Enabled")],
        "smartscreen_off" => &[Reg(EXPLORER, "SmartScreenEnabled")],
        "sysmain_off" => &[Service("SysMain")],
        "search_off" => &[Service("WSearch")],
        "auto_update_off" => &[Reg(WU_AU, "NoAutoUpdate")],
        _ => &[],
    }
}

fn capture(target: Target) -> Snapshot {
    match target {
        Target::Reg(key, name) => capture_reg(key, name),
        Target::Service(name) => capture_service(name),
        Target::Power => capture_power(),
    }
}

const START_TOKENS: &[&str] = &["auto", "demand", "disabled", "delayed-auto"];

fn validate_snapshot(id: &str, snaps: &[Snapshot]) -> CoreResult<()> {
    let allowed = targets(id);
    for snap in snaps {
        let ok = match snap {
            Snapshot::Reg {
                key,
                name,
                ty,
                data,
            } => {
                allowed.iter().any(
                    |t| matches!(t, Target::Reg(k, n) if k.eq_ignore_ascii_case(key) && n == name),
                ) && match (ty.as_deref(), data) {
                    (None, None) => true,
                    (Some("REG_DWORD"), Some(d)) => d.parse::<u32>().is_ok(),
                    (Some("REG_SZ"), Some(d)) => !d.contains(['\0', '\n', '\r']),
                    _ => false,
                }
            }
            Snapshot::Service { name, start } => {
                allowed
                    .iter()
                    .any(|t| matches!(t, Target::Service(n) if n.eq_ignore_ascii_case(name)))
                    && start.as_deref().is_none_or(|s| START_TOKENS.contains(&s))
            }
            Snapshot::Power { guid } => {
                allowed.iter().any(|t| matches!(t, Target::Power))
                    && guid.as_deref().is_none_or(is_guid)
            }
        };
        if !ok {
            return Err(CoreError::Msg(format!(
                "还原数据与优化项 {id} 不符，已拒绝还原"
            )));
        }
    }
    Ok(())
}

fn snapshot_before_apply(id: &str) -> String {
    let snaps: Vec<Snapshot> = targets(id).iter().map(|t| capture(*t)).collect();
    if snaps.is_empty() {
        return String::new();
    }
    serde_json::to_string(&snaps).unwrap_or_default()
}

fn restore_one(snap: &Snapshot) -> CoreResult<()> {
    match snap {
        Snapshot::Reg {
            key,
            name,
            ty,
            data,
        } => match (ty, data) {
            (Some(ty), Some(data)) => reg_add(key, name, ty, data),
            _ => {
                reg_del(key, name);
                Ok(())
            }
        },
        Snapshot::Service { name, start } => {
            if let Some(start) = start {
                sc_config(name, start)?;
                if start != "disabled" {
                    run_soft("sc", &["start", name]);
                }
            }
            Ok(())
        }
        Snapshot::Power { guid } => match guid {
            Some(guid) if is_guid(guid) => powercfg(&["-setactive", guid]),
            _ => Ok(()),
        },
    }
}

fn restore_from_snapshot(id: &str, snapshot: &str) -> CoreResult<bool> {
    if snapshot.trim().is_empty() {
        return Ok(false);
    }
    let Ok(snaps) = serde_json::from_str::<Vec<Snapshot>>(snapshot) else {
        return Ok(false);
    };
    if snaps.is_empty() {
        return Ok(false);
    }
    validate_snapshot(id, &snaps)?;
    let failures: Vec<String> = snaps
        .iter()
        .filter_map(|s| restore_one(s).err().map(|e| e.to_string()))
        .collect();
    if failures.is_empty() {
        Ok(true)
    } else {
        Err(CoreError::Msg(format!(
            "部分设置未能还原: {}",
            failures.join("；")
        )))
    }
}

/// Apply the tweak with the given `id` synchronously on a blocking thread,
/// returning a serialized JSON snapshot of the prior state.
pub fn tweak_apply_blocking(id: &str) -> CoreResult<String> {
    let snapshot = snapshot_before_apply(id);
    let applied: CoreResult<()> = match id {
        "mmcss_gaming" => {
            reg_add(MMCSS_PROFILE, "SystemResponsiveness", "REG_DWORD", "10")?;
            reg_add(MMCSS_GAMES, "GPU Priority", "REG_DWORD", "8")?;
            reg_add(MMCSS_GAMES, "Priority", "REG_DWORD", "6")?;
            reg_add(MMCSS_GAMES, "Scheduling Category", "REG_SZ", "High")?;
            reg_add(MMCSS_GAMES, "SFIO Priority", "REG_SZ", "High")?;
            Ok(())
        }
        "network_throttling_off" => reg_add(
            MMCSS_PROFILE,
            "NetworkThrottlingIndex",
            "REG_DWORD",
            "4294967295",
        ),
        "foreground_boost" => reg_add(
            PRIORITY_CONTROL,
            "Win32PrioritySeparation",
            "REG_DWORD",
            "38",
        ),
        "menu_delay_0" => reg_add(r"HKCU\Control Panel\Desktop", "MenuShowDelay", "REG_SZ", "0"),
        "ntfs_lastaccess_off" => run("fsutil", &["behavior", "set", "disablelastaccess", "1"]),
        "telemetry_off" => {
            run_soft("sc", &["stop", "DiagTrack"]);
            sc_config("DiagTrack", "disabled")?;
            run_soft("sc", &["stop", "dmwappushservice"]);
            sc_config("dmwappushservice", "disabled")?;
            Ok(())
        }
        "ultimate_power_plan" => {
            run_soft(
                "powercfg",
                &["-duplicatescheme", POWER_ULTIMATE, POWER_ULTIMATE_COPY],
            );
            powercfg(&["-setactive", POWER_ULTIMATE_COPY])
        }
        "game_dvr_off" => {
            reg_add(GAME_CONFIG, "GameDVR_Enabled", "REG_DWORD", "0")?;
            reg_add(GAME_DVR_POLICY, "AllowGameDVR", "REG_DWORD", "0")
        }
        "defender_rt_off" => ps("Set-MpPreference -DisableRealtimeMonitoring $true"),
        "vbs_off" => reg_add(HVCI, "Enabled", "REG_DWORD", "0"),
        "smartscreen_off" => reg_add(EXPLORER, "SmartScreenEnabled", "REG_SZ", "Off"),
        "sysmain_off" => {
            run_soft("sc", &["stop", "SysMain"]);
            sc_config("SysMain", "disabled")
        }
        "search_off" => {
            run_soft("sc", &["stop", "WSearch"]);
            sc_config("WSearch", "disabled")
        }
        "auto_update_off" => reg_add(WU_AU, "NoAutoUpdate", "REG_DWORD", "1"),
        other => match reg_tweak(other) {
            Some(sets) => sets
                .iter()
                .try_for_each(|r| reg_add(r.key, r.name, r.ty, r.on)),
            None => Err(CoreError::Msg(format!("未知的优化项: {other}"))),
        },
    };
    if let Err(e) = applied {
        if let Err(rollback) = restore_from_snapshot(id, &snapshot) {
            tracing::warn!("tweak {id}: rollback after failed apply also failed: {rollback}");
        }
        return Err(e);
    }
    Ok(snapshot)
}

/// Revert the tweak synchronously using its pre-apply snapshot or Windows defaults.
pub fn tweak_revert_blocking(id: &str, snapshot: &str) -> CoreResult<()> {
    if !is_known_tweak(id) {
        return Err(CoreError::Msg(format!("未知的优化项: {id}")));
    }
    if restore_from_snapshot(id, snapshot)? {
        return Ok(());
    }
    match id {
        "mmcss_gaming" => {
            reg_add(MMCSS_PROFILE, "SystemResponsiveness", "REG_DWORD", "20")?;
            reg_add(MMCSS_GAMES, "GPU Priority", "REG_DWORD", "8")?;
            reg_add(MMCSS_GAMES, "Priority", "REG_DWORD", "2")?;
            reg_add(MMCSS_GAMES, "Scheduling Category", "REG_SZ", "Medium")?;
            reg_add(MMCSS_GAMES, "SFIO Priority", "REG_SZ", "Normal")?;
            Ok(())
        }
        "network_throttling_off" => {
            reg_add(MMCSS_PROFILE, "NetworkThrottlingIndex", "REG_DWORD", "10")
        }
        "foreground_boost" => reg_add(
            PRIORITY_CONTROL,
            "Win32PrioritySeparation",
            "REG_DWORD",
            "2",
        ),
        "menu_delay_0" => reg_add(
            r"HKCU\Control Panel\Desktop",
            "MenuShowDelay",
            "REG_SZ",
            "400",
        ),
        "ntfs_lastaccess_off" => run("fsutil", &["behavior", "set", "disablelastaccess", "2"]),
        "telemetry_off" => {
            sc_config("DiagTrack", "auto")?;
            run_soft("sc", &["start", "DiagTrack"]);
            sc_config("dmwappushservice", "demand")?;
            Ok(())
        }
        "ultimate_power_plan" => powercfg(&["-setactive", POWER_BALANCED]),
        "game_dvr_off" => {
            reg_add(GAME_CONFIG, "GameDVR_Enabled", "REG_DWORD", "1")?;
            reg_del(GAME_DVR_POLICY, "AllowGameDVR");
            Ok(())
        }
        "defender_rt_off" => ps("Set-MpPreference -DisableRealtimeMonitoring $false"),
        "vbs_off" => reg_add(HVCI, "Enabled", "REG_DWORD", "1"),
        "smartscreen_off" => reg_add(EXPLORER, "SmartScreenEnabled", "REG_SZ", "Warn"),
        "sysmain_off" => {
            sc_config("SysMain", "auto")?;
            run_soft("sc", &["start", "SysMain"]);
            Ok(())
        }
        "search_off" => {
            sc_config("WSearch", "delayed-auto")?;
            run_soft("sc", &["start", "WSearch"]);
            Ok(())
        }
        "auto_update_off" => {
            reg_del(WU_AU, "NoAutoUpdate");
            Ok(())
        }
        other => match reg_tweak(other) {
            Some(sets) => sets.iter().try_for_each(|r| match r.off {
                Some(d) => reg_add(r.key, r.name, r.ty, d),
                None => {
                    reg_del(r.key, r.name);
                    Ok(())
                }
            }),
            None => Err(CoreError::Msg(format!("未知的优化项: {other}"))),
        },
    }
}

const RESTORE_POINT_NOT_CREATED: i32 = 3;

pub fn create_restore_point_blocking() -> CoreResult<()> {
    const SCRIPT: &str = "$d = $env:SystemDrive + '\\'; \
        Enable-ComputerRestore -Drive $d -ErrorAction SilentlyContinue; \
        $b = (Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Measure-Object -Property SequenceNumber -Maximum).Maximum; \
        Checkpoint-Computer -Description 'CorePilot 优化前' -RestorePointType MODIFY_SETTINGS -WarningAction SilentlyContinue; \
        $a = (Get-ComputerRestorePoint -ErrorAction SilentlyContinue | Measure-Object -Property SequenceNumber -Maximum).Maximum; \
        if ($a -eq $b) { exit 3 }";
    let out = Command::new(system_tool("powershell"))
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| CoreError::Msg(format!("powershell 启动失败: {e}")))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(RESTORE_POINT_NOT_CREATED) => Err(CoreError::Msg(
            "未新建还原点：Windows 每 24 小时只允许创建一个，或系统保护已关闭".into(),
        )),
        _ => {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(CoreError::Msg(format!("创建还原点失败: {msg}")))
        }
    }
}

pub async fn tweak_apply_async(id: String) -> CoreResult<String> {
    crate::win_util::run_blocking("tweak_apply", move || tweak_apply_blocking(&id)).await
}

pub async fn tweak_revert_async(id: String, snapshot: String) -> CoreResult<()> {
    crate::win_util::run_blocking("tweak_revert", move || {
        tweak_revert_blocking(&id, &snapshot)
    })
    .await
}

pub async fn create_restore_point_async() -> CoreResult<()> {
    crate::win_util::run_blocking("create_restore_point", create_restore_point_blocking).await
}

#[cfg(test)]
mod revert_validation_tests {
    use super::*;

    fn reg(key: &str, name: &str, ty: Option<&str>, data: Option<&str>) -> Snapshot {
        Snapshot::Reg {
            key: key.into(),
            name: name.into(),
            ty: ty.map(Into::into),
            data: data.map(Into::into),
        }
    }

    #[test]
    fn accepts_what_capture_produces() {
        let snaps = vec![
            reg(HVCI, "Enabled", Some("REG_DWORD"), Some("1")),
            reg(&HVCI.to_lowercase(), "Enabled", None, None),
        ];
        assert!(validate_snapshot("vbs_off", &snaps).is_ok());
        let svc = vec![Snapshot::Service {
            name: "diagtrack".into(),
            start: Some("delayed-auto".into()),
        }];
        assert!(validate_snapshot("telemetry_off", &svc).is_ok());
        let power = vec![Snapshot::Power {
            guid: Some(POWER_BALANCED.into()),
        }];
        assert!(validate_snapshot("ultimate_power_plan", &power).is_ok());
    }

    #[test]
    fn rejects_targets_outside_the_tweak() {
        let foreign = vec![reg(WU_AU, "NoAutoUpdate", Some("REG_DWORD"), Some("0"))];
        assert!(validate_snapshot("vbs_off", &foreign).is_err());
        let image_path = vec![reg(
            r"HKLM\SYSTEM\CurrentControlSet\Services\DiagTrack",
            "ImagePath",
            Some("REG_EXPAND_SZ"),
            Some(r"C:\evil.exe"),
        )];
        assert!(validate_snapshot("telemetry_off", &image_path).is_err());
        let svc = vec![Snapshot::Service {
            name: "WinDefend".into(),
            start: Some("disabled".into()),
        }];
        assert!(validate_snapshot("sysmain_off", &svc).is_err());
        let power = vec![Snapshot::Power {
            guid: Some(POWER_BALANCED.into()),
        }];
        assert!(validate_snapshot("vbs_off", &power).is_err());
    }

    #[test]
    fn rejects_value_shapes_capture_cannot_produce() {
        for (ty, data) in [
            (Some("REG_EXPAND_SZ"), Some("x")),
            (Some("REG_DWORD"), Some("abc")),
            (Some("REG_SZ"), Some("a\nb")),
            (Some("REG_DWORD"), None),
        ] {
            let snaps = vec![reg(EXPLORER, "SmartScreenEnabled", ty, data)];
            assert!(
                validate_snapshot("smartscreen_off", &snaps).is_err(),
                "{ty:?} {data:?}"
            );
        }
        let bad_start = vec![Snapshot::Service {
            name: "SysMain".into(),
            start: Some("boot".into()),
        }];
        assert!(validate_snapshot("sysmain_off", &bad_start).is_err());
        let bad_guid = vec![Snapshot::Power {
            guid: Some("not-a-guid".into()),
        }];
        assert!(validate_snapshot("ultimate_power_plan", &bad_guid).is_err());
    }

    #[test]
    fn table_tweaks_declare_their_targets() {
        for (id, sets) in REG_TWEAKS {
            assert!(is_known_tweak(id), "{id}");
            assert_eq!(targets(id).len(), sets.len(), "{id}");
        }
    }

    #[test]
    fn every_known_tweak_but_defender_declares_targets() {
        for id in KNOWN_TWEAKS {
            assert_eq!(targets(id).is_empty(), *id == "defender_rt_off", "{id}");
        }
        assert!(is_guid(POWER_ULTIMATE_COPY));
    }
}

#[cfg(test)]
mod native_reg_tests {
    use super::*;

    #[test]
    fn payloads_match_reg_add_syntax() {
        assert_eq!(parse_reg_num("10"), Some(10));
        assert_eq!(parse_reg_num("0xffffffff"), Some(0xffff_ffff));
        assert_eq!(
            reg_payload("REG_DWORD", "4294967295").unwrap().1,
            vec![0xff; 4]
        );
        assert!(reg_payload("REG_DWORD", "4294967296").is_err());
        assert_eq!(
            reg_payload("REG_SZ", "Hi").unwrap().1,
            vec![b'H', 0, b'i', 0, 0, 0]
        );
        assert!(split_hive(r"HKXX\Foo").is_err());
    }

    #[test]
    fn hkcu_roundtrip() {
        let key = r"HKCU\Software\CorePilot-test-native-reg";
        reg_add(key, "D", "REG_DWORD", "0x1a").unwrap();
        reg_add(key, "S", "REG_SZ", "high prio").unwrap();
        assert!(matches!(capture_reg(key, "D"), Snapshot::Reg { data: Some(d), .. } if d == "26"));
        assert!(
            matches!(capture_reg(key, "S"), Snapshot::Reg { data: Some(d), .. } if d == "high prio")
        );
        reg_del(key, "D");
        reg_del(key, "S");
        assert!(matches!(
            capture_reg(key, "D"),
            Snapshot::Reg { data: None, .. }
        ));
        run_soft("reg", &["delete", key, "/f"]);
    }
}
