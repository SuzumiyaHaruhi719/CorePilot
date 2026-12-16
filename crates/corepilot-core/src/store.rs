//! 100% backwards-compatible persistence layer for `corepilot.store.json`.
//!
//! Preserves the exact zustand persist format (a flat JSON object mapping each
//! store key like `"corepilot-settings"` to a JSON-encoded string envelope
//! `"{\"state\":{...},\"version\":N}"`), including:
//! - `{"$bigint":"<dec>"}` affinity mask encoding in `corepilot-groups`
//!   (accepting `{"$bigint":"..."}`, integer, float, or decimal string on read;
//!   writing `{"$bigint":"..."}` on save)
//! - All schema migrations (`settings` v1→v2, `groups` v1→v2→v3, `osd` v1..v3→v4
//!   resetting `#D2D2D2`→`#0B0F16`, `perf-history` v1→v2 inline sample split,
//!   `tweaks` v1→v2)
//! - Endfield-native additive fields (`fxTier`, `startInOrbital`, `hudHotkey`)
//!   serialized with `#[serde(default)]` without bumping legacy version numbers.
//!
//! All disk IO flows exclusively through [`crate::persist`].

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::fan::{CurvePoint, FanCalibration, FanChannelConfig};
use crate::fan_autotune::io::{AutoTuneParams, AutoTuneResult};
use crate::fan_autotune::model::TunedFanCurve;
use crate::gpu::GpuOcSettings;
use crate::perf_recorder::{PerfSampleOut, PerfSummaryOut};
use crate::persist;

// =============================================================================
// Store keys & schema versions (exact zustand parity)
// =============================================================================

pub const KEY_SETTINGS: &str = "corepilot-settings";
pub const VER_SETTINGS: u32 = 3;

pub const KEY_GROUPS: &str = "corepilot-groups";
pub const VER_GROUPS: u32 = 3;

pub const KEY_OSD: &str = "corepilot-osd";
pub const VER_OSD: u32 = 4;

pub const KEY_OSD_TARGETS: &str = "corepilot-osd-targets";
pub const VER_OSD_TARGETS: u32 = 1;

pub const KEY_RECORD_TARGETS: &str = "corepilot-record-targets";
pub const VER_RECORD_TARGETS: u32 = 0;

pub const KEY_PERF_HISTORY: &str = "corepilot-perf-history";
pub const VER_PERF_HISTORY: u32 = 2;

pub const KEY_FAN_PROFILES: &str = "corepilot-fan-profiles";
pub const VER_FAN_PROFILES: u32 = 1;

pub const KEY_FAN_AUTOTUNE: &str = "corepilot-fan-autotune";
pub const VER_FAN_AUTOTUNE: u32 = 1;

pub const KEY_GPU_PROFILES: &str = "corepilot-gpu-profiles";
pub const VER_GPU_PROFILES: u32 = 1;

pub const KEY_TWEAKS: &str = "corepilot-tweaks";
pub const VER_TWEAKS: u32 = 2;

pub const KEY_UI: &str = "corepilot-ui";
pub const VER_UI: u32 = 1;

/// Primary unified `origin/main` zustand store keys (take precedence over
/// legacy `corepilot-*` keys when present on disk).
pub const KEY_CP_SETTINGS: &str = "cp.settings";
pub const VER_CP_SETTINGS: u32 = 3;

pub const KEY_CP_PROFILES: &str = "cp.profiles";
pub const VER_CP_PROFILES: u32 = 2;

/// Maximum persisted performance history sessions (oldest evicted first).
pub const MAX_PERF_SESSIONS: usize = 50;

/// Safe minimum PWM duty (%) for managed fan curves.
pub const MIN_SAFE_FAN_DUTY: f32 = 20.0;

// =============================================================================
// Zustand JSON-string envelope + BigInt serde
// =============================================================================

#[derive(Serialize, Deserialize)]
struct ZustandEnvelope<T> {
    state: T,
    #[serde(default)]
    version: u32,
}

/// Deserialize a zustand-persisted value (normally a JSON string containing
/// `{"state":...,"version":N}`, or defensively a direct JSON object).
fn decode_envelope<T: for<'de> Deserialize<'de>>(val: &Value) -> Option<(T, u32)> {
    match val {
        Value::String(s) => serde_json::from_str::<ZustandEnvelope<T>>(s)
            .ok()
            .map(|e| (e.state, e.version)),
        Value::Object(_) => serde_json::from_value::<ZustandEnvelope<T>>(val.clone())
            .ok()
            .map(|e| (e.state, e.version)),
        _ => None,
    }
}

/// Encode `state` + `version` into zustand's exact JSON-string envelope.
fn encode_envelope<T: Serialize>(state: &T, version: u32) -> Result<Value, String> {
    let env = ZustandEnvelope { state, version };
    serde_json::to_string(&env)
        .map(Value::String)
        .map_err(|e| format!("failed to serialize store envelope: {e}"))
}

/// Custom serde for `u64` affinity masks compatible with zustand's
/// `{"$bigint":"<decimal>"}` replacer/reviver as well as plain integers/strings.
pub mod bigint_mask {
    use super::*;

    pub fn serialize<S: Serializer>(mask: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Tagged {
            #[serde(rename = "$bigint")]
            bigint: String,
        }
        Tagged {
            bigint: mask.to_string(),
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Ok(value_to_mask(&v))
    }

    pub fn value_to_mask(v: &Value) -> u64 {
        match v {
            Value::Number(n) => {
                if let Some(u) = n.as_u64() {
                    u
                } else if let Some(i) = n.as_i64() {
                    i.max(0) as u64
                } else if let Some(f) = n.as_f64() {
                    if f.is_finite() && f >= 0.0 {
                        f.trunc() as u64
                    } else {
                        0
                    }
                } else {
                    0
                }
            }
            Value::String(s) => s.trim().parse::<u64>().unwrap_or(0),
            Value::Object(map) => map
                .get("$bigint")
                .and_then(|inner| inner.as_str())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(0),
            _ => 0,
        }
    }
}

/// Deserialize a JS numeric timestamp (int or float) into `u64` safely.
fn deserialize_u64_flexible<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let v = Value::deserialize(deserializer)?;
    Ok(match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite() && *f >= 0.0).map(|f| f.round() as u64))
            .unwrap_or(0),
        Value::String(s) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    })
}

// =============================================================================
// 1. Settings (`corepilot-settings`, v2)
// =============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FxTier {
    Eco,
    #[default]
    Tactical,
    Overdrive,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PerfCards {
    pub cpu: bool,
    pub mem: bool,
    pub gpu: bool,
    pub disk: bool,
    pub net: bool,
    pub power: bool,
}

impl Default for PerfCards {
    fn default() -> Self {
        Self {
            cpu: true,
            mem: true,
            gpu: true,
            disk: true,
            net: true,
            power: true,
        }
    }
}

fn default_theme() -> String {
    "light".to_string()
}
fn default_theme_style() -> String {
    "graphite".to_string()
}
fn default_glow() -> String {
    "medium".to_string()
}
fn default_true() -> bool {
    true
}
fn default_window_opacity() -> u8 {
    100
}
fn default_language() -> String {
    "zh".to_string()
}
fn default_poll_ms() -> u64 {
    1500
}
fn default_hud_hotkey() -> String {
    "Ctrl+`".to_string()
}
fn default_gpu_mode() -> String {
    "auto".to_string()
}
fn default_proc_cols() -> Vec<String> {
    ["cpu", "mem", "gpu", "vram"]
        .into_iter()
        .map(String::from)
        .collect()
}

/// Persisted scheduled automation job configuration — exact schema parity with
/// `origin/main`'s `automation.rs::JobCfg` / `store.ts::Settings.automation`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationJobCfg {
    pub id: String,
    pub task: String,
    pub enabled: bool,
    pub every_secs: u64,
    /// `purge_standby` only: ISLC-style trigger when `free < free_mb && standby > standby_mb`.
    #[serde(default)]
    pub cond: bool,
    #[serde(default)]
    pub free_mb: u64,
    #[serde(default)]
    pub standby_mb: u64,
    /// Pause job while a fullscreen game is active (prevents mid-game stutter).
    #[serde(default = "default_true")]
    pub skip_in_game: bool,
}

/// Default 5 background automation jobs (matching `origin/main:src/lib/store.ts`).
pub fn default_automation_jobs() -> Vec<AutomationJobCfg> {
    vec![
        AutomationJobCfg {
            id: "purge_standby".into(),
            task: "purge_standby".into(),
            enabled: false,
            every_secs: 1800,
            cond: true,
            free_mb: 1024,
            standby_mb: 1024,
            skip_in_game: true,
        },
        AutomationJobCfg {
            id: "trim_ws".into(),
            task: "trim_ws".into(),
            enabled: false,
            every_secs: 1800,
            cond: false,
            free_mb: 1024,
            standby_mb: 0,
            skip_in_game: true,
        },
        AutomationJobCfg {
            id: "clean_temp".into(),
            task: "clean_temp".into(),
            enabled: false,
            every_secs: 86_400,
            cond: false,
            free_mb: 1024,
            standby_mb: 0,
            skip_in_game: true,
        },
        AutomationJobCfg {
            id: "flush_dns".into(),
            task: "flush_dns".into(),
            enabled: false,
            every_secs: 3600,
            cond: false,
            free_mb: 1024,
            standby_mb: 0,
            skip_in_game: true,
        },
        AutomationJobCfg {
            id: "leak_alert".into(),
            task: "leak_alert".into(),
            enabled: true,
            every_secs: 300,
            cond: false,
            free_mb: 1024,
            standby_mb: 0,
            skip_in_game: false,
        },
    ]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsState {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_theme_style")]
    pub theme_style: String,
    #[serde(default = "default_glow")]
    pub glow: String,
    #[serde(default = "default_true")]
    pub acrylic: bool,
    #[serde(default = "default_window_opacity")]
    pub window_opacity: u8,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default = "default_true")]
    pub gpu_render: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_poll_ms")]
    pub poll_ms: u64,
    #[serde(default)]
    pub perf_cards: PerfCards,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub perf_recording: bool,
    #[serde(default)]
    pub bg_record: bool,
    #[serde(default = "default_true")]
    pub auto_show_report: bool,
    #[serde(default = "default_true")]
    pub game_notify: bool,
    #[serde(default)]
    pub ccd_notice_seen: bool,
    #[serde(default)]
    pub tune_allow_busy: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub skipped_version: Option<String>,
    #[serde(default, deserialize_with = "deserialize_u64_flexible")]
    pub last_update_check: u64,
    // --- Endfield-native additive fields (backwards-compatible via #[serde(default)]) ---
    #[serde(default)]
    pub fx_tier: FxTier,
    #[serde(default)]
    pub start_in_orbital: bool,
    #[serde(default = "default_hud_hotkey")]
    pub hud_hotkey: String,
    /// Background Cron jobs (`purge_standby`, `trim_ws`, `clean_temp`, `flush_dns`, `leak_alert`).
    #[serde(default = "default_automation_jobs")]
    pub automation: Vec<AutomationJobCfg>,
    /// Low-GPU mode (`"full"` | `"auto"` | `"low"`).
    #[serde(default = "default_gpu_mode")]
    pub gpu_mode: String,
    /// Honor Windows system reduced-motion preference.
    #[serde(default)]
    pub follow_system_motion: bool,
    /// Optional Process Manager columns selected by the user.
    #[serde(default = "default_proc_cols")]
    pub proc_cols: Vec<String>,
}

impl SettingsState {
    /// Migrate settings v1/v2 → v3: switch legacy default `"dark"` once to `"light"`
    /// (Alabaster Light default) while preserving any subsequent user choice at v3+.
    /// Also backfills any missing built-in automation jobs without overwriting user edits.
    fn migrate(mut self, version: u32) -> (Self, bool) {
        let mut migrated = version < VER_SETTINGS;
        if version < 3 && self.theme.eq_ignore_ascii_case("dark") {
            self.theme = default_theme();
            migrated = true;
        }
        if self.ensure_automation_defaults() {
            migrated = true;
        }
        (self, migrated)
    }

    /// Backfill any missing built-in automation tasks (e.g. when upgrading from a
    /// store saved before Cron jobs existed) while preserving existing job settings.
    pub fn ensure_automation_defaults(&mut self) -> bool {
        let mut added = false;
        for def in default_automation_jobs() {
            if !self.automation.iter().any(|j| j.task == def.task) {
                self.automation.push(def);
                added = true;
            }
        }
        added
    }
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            theme_style: default_theme_style(),
            glow: default_glow(),
            acrylic: true,
            window_opacity: 100,
            reduce_motion: false,
            gpu_render: true,
            language: default_language(),
            poll_ms: 1500,
            perf_cards: PerfCards::default(),
            close_to_tray: true,
            perf_recording: true,
            bg_record: false,
            auto_show_report: true,
            game_notify: true,
            ccd_notice_seen: false,
            tune_allow_busy: false,
            auto_check_updates: true,
            skipped_version: None,
            last_update_check: 0,
            fx_tier: FxTier::Tactical,
            start_in_orbital: false,
            hud_hotkey: default_hud_hotkey(),
            automation: default_automation_jobs(),
            gpu_mode: default_gpu_mode(),
            follow_system_motion: false,
            proc_cols: default_proc_cols(),
        }
    }
}

// =============================================================================
// 2. Process Groups (`corepilot-groups`, v3)
// =============================================================================

pub const GROUP_PALETTE: [f64; 12] = [
    12.0, 30.0, 55.0, 90.0, 140.0, 165.0, 188.0, 220.0, 255.0, 280.0, 312.0, 340.0,
];

/// Shortest angular distance between two OKLCH hues on the 0..360 wheel.
pub fn hue_distance(a: f64, b: f64) -> f64 {
    (((a - b + 540.0).rem_euclid(360.0)) - 180.0).abs()
}

/// Pick a hue visually distinct from every hue in `used`.
pub fn pick_distinct_hue(used: &[f64]) -> f64 {
    if used.is_empty() {
        return GROUP_PALETTE[0];
    }
    if let Some(&free) = GROUP_PALETTE
        .iter()
        .find(|&&h| used.iter().all(|&u| hue_distance(h, u) >= 18.0))
    {
        return free;
    }
    let mut best = GROUP_PALETTE[0];
    let mut best_dist = -1.0_f64;
    let mut h = 0.0;
    while h < 360.0 {
        let dist = used
            .iter()
            .map(|&u| hue_distance(h, u))
            .fold(f64::INFINITY, f64::min);
        if dist > best_dist {
            best_dist = dist;
            best = h;
        }
        h += 4.0;
    }
    best
}

fn deserialize_optional_priority<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u32>, D::Error> {
    let v = Value::deserialize(deserializer)?;
    Ok(match v {
        Value::Null => None,
        Value::Number(n) => n.as_u64().filter(|&p| p != 0).map(|p| p as u32),
        _ => None,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRule {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub hue: f64,
    #[serde(default, with = "bigint_mask")]
    pub mask: u64,
    /// Windows process priority class (`None` = Unchanged/保持默认, `Some(0x20)` = Normal,
    /// `Some(0x8000)` = AboveNormal, `Some(0x80)` = High, `Some(0x4000)` = BelowNormal, `Some(0x40)` = Idle).
    #[serde(default, deserialize_with = "deserialize_optional_priority")]
    pub priority: Option<u32>,
    #[serde(default)]
    pub patterns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GroupsState {
    pub groups: Vec<GroupRule>,
    pub selected_id: Option<String>,
    pub seeded: bool,
}

impl GroupsState {
    fn migrate(mut self, version: u32) -> (Self, bool) {
        let mut migrated = version < VER_GROUPS;
        if version < 2 {
            let mut seen: Vec<f64> = Vec::with_capacity(self.groups.len());
            for g in &mut self.groups {
                let collides = seen.iter().any(|&h| hue_distance(h, g.hue) < 12.0);
                if collides {
                    g.hue = pick_distinct_hue(&seen);
                }
                seen.push(g.hue);
            }
            migrated = true;
        }
        // v2 -> v3 mask coercion already performed by `bigint_mask::deserialize`.
        (self, migrated)
    }

    pub fn group_for_process(&self, exe_name: &str) -> Option<&GroupRule> {
        let name = exe_name.to_lowercase();
        self.groups.iter().find(|g| g.patterns.contains(&name))
    }
}

// =============================================================================
// 3. OSD Config & Targets (`corepilot-osd` v4, `corepilot-osd-targets` v1)
// =============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsdStyle {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsdPosition {
    #[default]
    Tl,
    Tr,
    Tc,
    Bl,
    Br,
    Bc,
    Free,
}

pub fn default_osd_metrics() -> Vec<String> {
    [
        "fps",
        "fps.low1",
        "cpu.util",
        "cpu.temp",
        "gpu.util",
        "gpu.temp",
        "gpu.power",
        "mem.util",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

pub fn default_tb_metrics() -> Vec<String> {
    [
        "cpu.util",
        "cpu.temp",
        "cpu.freq",
        "mem.used",
        "gpu.util",
        "gpu.temp",
        "net.up",
        "net.down",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

fn default_scale() -> f64 {
    1.0
}
fn default_opacity() -> f64 {
    0.55
}
fn default_free_xy() -> f64 {
    0.04
}
fn default_tb_bg() -> String {
    "#0B0F16".to_string()
}
fn default_tb_label() -> String {
    "#141414".to_string()
}
fn default_tb_safe() -> String {
    "#008040".to_string()
}
fn default_tb_warn() -> String {
    "#B57500".to_string()
}
fn default_tb_crit() -> String {
    "#C03030".to_string()
}
fn default_tb_warn_load() -> f64 {
    60.0
}
fn default_tb_crit_load() -> f64 {
    85.0
}
fn default_tb_warn_temp() -> f64 {
    50.0
}
fn default_tb_crit_temp() -> f64 {
    70.0
}
fn default_tb_bar_pos() -> String {
    "left".to_string()
}
fn default_tb_size() -> i32 {
    9
}
fn default_tb_item_space() -> i32 {
    6
}
fn default_tb_inner_space() -> i32 {
    8
}
fn default_tb_padding() -> i32 {
    2
}
fn default_osd_hotkey() -> String {
    "Alt+Shift+O".to_string()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OsdConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub style: OsdStyle,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default)]
    pub position: OsdPosition,
    #[serde(default = "default_free_xy")]
    pub free_x: f64,
    #[serde(default = "default_free_xy")]
    pub free_y: f64,
    #[serde(default = "default_true")]
    pub rounded: bool,
    #[serde(default)]
    pub oled_shift: bool,
    #[serde(default)]
    pub desktop_mode: bool,
    #[serde(default)]
    pub inject: bool,
    /// Hand the plate to a running RTSS, which draws it inside the game's frame; the desktop
    /// window stays hidden while RTSS is hooked into the foreground game (`rtss_osd`).
    #[serde(default)]
    pub rtss: bool,
    #[serde(default = "default_osd_metrics")]
    pub metrics: Vec<String>,
    /// Global hotkey toggling the OSD (default `"Alt+Shift+O"`, honors `cp.settings.osd.hotkey`).
    #[serde(default = "default_osd_hotkey")]
    pub osd_hotkey: String,
    /// Fail-closed per-game allowlist of lowercased `.exe` names permitted for in-game DLL injection.
    #[serde(default)]
    pub inject_allow: Vec<String>,
    /// Automatically show OSD on detected fullscreen games (`cp.settings.osd.autoGames`).
    #[serde(default = "default_true")]
    pub auto_games: bool,
    // Taskbar color skin
    #[serde(default)]
    pub tb_colors_enabled: bool,
    #[serde(default = "default_tb_bg")]
    pub tb_bg: String,
    #[serde(default = "default_tb_label")]
    pub tb_label: String,
    #[serde(default = "default_tb_safe")]
    pub tb_safe: String,
    #[serde(default = "default_tb_warn")]
    pub tb_warn: String,
    #[serde(default = "default_tb_crit")]
    pub tb_crit: String,
    #[serde(default = "default_tb_warn_load")]
    pub tb_warn_load: f64,
    #[serde(default = "default_tb_crit_load")]
    pub tb_crit_load: f64,
    #[serde(default = "default_tb_warn_temp")]
    pub tb_warn_temp: f64,
    #[serde(default = "default_tb_crit_temp")]
    pub tb_crit_temp: f64,
    /// Optional per-device color overrides for the taskbar monitor (`None` = follow theme palette).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tb_theme_fps: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tb_theme_cpu: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tb_theme_gpu: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tb_theme_mem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tb_theme_disk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tb_theme_net: Option<String>,
    // Independent taskbar monitor
    #[serde(default)]
    pub tb_enabled: bool,
    #[serde(default)]
    pub tb_single_line: bool,
    #[serde(default = "default_tb_bar_pos")]
    pub tb_bar_position: String,
    #[serde(default)]
    pub tb_offset: i32,
    #[serde(default = "default_true")]
    pub tb_custom_layout: bool,
    #[serde(default = "default_tb_size")]
    pub tb_size: i32,
    #[serde(default = "default_true")]
    pub tb_bold: bool,
    #[serde(default = "default_tb_item_space")]
    pub tb_item_space: i32,
    #[serde(default = "default_tb_inner_space")]
    pub tb_inner_space: i32,
    #[serde(default = "default_tb_padding")]
    pub tb_padding: i32,
    #[serde(default = "default_tb_metrics")]
    pub tb_metrics: Vec<String>,
}

impl Default for OsdConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: OsdStyle::Horizontal,
            scale: 1.0,
            opacity: 0.55,
            position: OsdPosition::Tl,
            free_x: 0.04,
            free_y: 0.04,
            rounded: true,
            oled_shift: false,
            desktop_mode: false,
            inject: false,
            rtss: false,
            metrics: default_osd_metrics(),
            osd_hotkey: default_osd_hotkey(),
            inject_allow: Vec::new(),
            auto_games: true,
            tb_colors_enabled: false,
            tb_bg: default_tb_bg(),
            tb_label: default_tb_label(),
            tb_safe: default_tb_safe(),
            tb_warn: default_tb_warn(),
            tb_crit: default_tb_crit(),
            tb_warn_load: 60.0,
            tb_crit_load: 85.0,
            tb_warn_temp: 50.0,
            tb_crit_temp: 70.0,
            tb_theme_fps: None,
            tb_theme_cpu: None,
            tb_theme_gpu: None,
            tb_theme_mem: None,
            tb_theme_disk: None,
            tb_theme_net: None,
            tb_enabled: false,
            tb_single_line: false,
            tb_bar_position: default_tb_bar_pos(),
            tb_offset: 0,
            tb_custom_layout: true,
            tb_size: 9,
            tb_bold: true,
            tb_item_space: 6,
            tb_inner_space: 8,
            tb_padding: 2,
            tb_metrics: default_tb_metrics(),
        }
    }
}

impl OsdConfig {
    /// Migrate v1..v3 → v4: backfill taskbar fields (via `#[serde(default)]`)
    /// and reset legacy `#D2D2D2` color-key bg to `#0B0F16`.
    fn migrate(mut self, version: u32) -> (Self, bool) {
        let mut migrated = version < VER_OSD;
        if version < 4 && self.tb_bg.eq_ignore_ascii_case("#D2D2D2") {
            self.tb_bg = default_tb_bg();
            migrated = true;
        }
        (self, migrated)
    }
}

/// Partial per-game override merged on top of global [`OsdConfig`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OsdConfigPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<OsdStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<OsdPosition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rounded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oled_shift: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inject: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListKind {
    White,
    Black,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsdTarget {
    pub name: String,
    pub list: ListKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<OsdConfigPatch>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OsdTargetsState {
    pub targets: Vec<OsdTarget>,
}

/// Merge a per-game override onto the global config (`enabled` always comes
/// from the global master switch).
pub fn effective_osd_config(global: &OsdConfig, patch: Option<&OsdConfigPatch>) -> OsdConfig {
    let mut out = global.clone();
    if let Some(p) = patch {
        if let Some(v) = p.style {
            out.style = v;
        }
        if let Some(v) = p.scale {
            out.scale = v;
        }
        if let Some(v) = p.opacity {
            out.opacity = v;
        }
        if let Some(v) = p.position {
            out.position = v;
        }
        if let Some(v) = p.free_x {
            out.free_x = v;
        }
        if let Some(v) = p.free_y {
            out.free_y = v;
        }
        if let Some(v) = p.rounded {
            out.rounded = v;
        }
        if let Some(v) = p.oled_shift {
            out.oled_shift = v;
        }
        if let Some(v) = p.desktop_mode {
            out.desktop_mode = v;
        }
        if let Some(v) = p.inject {
            out.inject = v;
        }
        if let Some(ref v) = p.metrics {
            out.metrics = v.clone();
        }
    }
    out.enabled = global.enabled;
    out
}

/// Exact Rust port of `src/store/osd.ts::resolveOsd`.
pub fn resolve_osd(
    global: &OsdConfig,
    targets: &[OsdTarget],
    exe: Option<&str>,
    is_game: bool,
) -> Option<OsdConfig> {
    let norm = exe.map(|e| e.trim().to_lowercase()).unwrap_or_default();
    let matched = if norm.is_empty() {
        None
    } else {
        targets.iter().find(|t| t.name.eq_ignore_ascii_case(&norm))
    };
    if let Some(m) = matched {
        if m.list == ListKind::White {
            return Some(effective_osd_config(global, m.config.as_ref()));
        }
    }
    let blacked = matched.is_some_and(|m| m.list == ListKind::Black);
    if !blacked && is_game {
        return if global.enabled {
            Some(effective_osd_config(global, None))
        } else {
            None
        };
    }
    if global.desktop_mode {
        Some(effective_osd_config(
            global,
            matched.and_then(|m| m.config.as_ref()),
        ))
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdVisibilityKind {
    ShownGame,
    ShownDesktop,
    HiddenMasterOff,
    HiddenBlacklist,
    HiddenNotGame,
}

#[derive(Clone, Debug)]
pub struct OsdVisibility {
    pub kind: OsdVisibilityKind,
    pub shown: bool,
    pub exe: Option<String>,
    pub treated_as_game: bool,
    pub config: Option<OsdConfig>,
    pub needs_inject_hint: bool,
}

/// Exact Rust port of `src/store/osd.ts::explainOsd`.
pub fn explain_osd(
    global: &OsdConfig,
    targets: &[OsdTarget],
    exe: Option<&str>,
    is_game: bool,
) -> OsdVisibility {
    let norm = exe.map(|e| e.trim().to_lowercase()).unwrap_or_default();
    let matched = if norm.is_empty() {
        None
    } else {
        targets.iter().find(|t| t.name.eq_ignore_ascii_case(&norm))
    };
    let whitelisted = matched.is_some_and(|m| m.list == ListKind::White);
    let blacked = matched.is_some_and(|m| m.list == ListKind::Black);
    let treated_as_game = whitelisted || (is_game && !blacked);
    let exe_owned = exe.map(str::to_string);

    if !global.enabled && !global.desktop_mode && !whitelisted {
        return OsdVisibility {
            kind: OsdVisibilityKind::HiddenMasterOff,
            shown: false,
            exe: exe_owned,
            treated_as_game,
            config: None,
            needs_inject_hint: false,
        };
    }
    if let Some(cfg) = resolve_osd(global, targets, exe, is_game) {
        return OsdVisibility {
            kind: if treated_as_game {
                OsdVisibilityKind::ShownGame
            } else {
                OsdVisibilityKind::ShownDesktop
            },
            shown: true,
            exe: exe_owned,
            treated_as_game,
            needs_inject_hint: treated_as_game && !global.inject,
            config: Some(cfg),
        };
    }
    let kind = if blacked {
        OsdVisibilityKind::HiddenBlacklist
    } else if is_game {
        OsdVisibilityKind::HiddenMasterOff
    } else {
        OsdVisibilityKind::HiddenNotGame
    };
    OsdVisibility {
        kind,
        shown: false,
        exe: exe_owned,
        treated_as_game,
        config: None,
        needs_inject_hint: false,
    }
}

/// Derive `corepilot_osd_ipc::show::*` bitfield from selected OSD metric keys.
pub fn layout_flags_from_metrics(metrics: &[String]) -> u32 {
    use corepilot_osd_ipc::show;
    let mut flags = 0u32;
    for key in metrics {
        if key == "fps" {
            flags |= show::FPS;
        } else if key == "fps.frametime" || key == "fps.low1" || key == "fps.low01" {
            flags |= show::FRAMETIME;
        } else if key.starts_with("cpu.") {
            flags |= show::CPU;
        } else if key == "gpu.vramPct" || key == "gpu.vramUsed" || key == "gpu.memClock" {
            flags |= show::VRAM;
        } else if key.starts_with("gpu.") {
            flags |= show::GPU;
        } else if key.starts_with("mem.") {
            flags |= show::RAM;
        } else if key.starts_with("disk.") {
            flags |= show::DISK;
        } else if key.starts_with("net.") {
            flags |= show::NET;
        }
    }
    flags
}

/// Six OSD metric categories in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdCategory {
    Fps,
    Cpu,
    Gpu,
    Mem,
    Disk,
    Net,
}

#[derive(Clone, Copy, Debug)]
pub struct OsdThemePalette {
    pub fps: &'static str,
    pub cpu: &'static str,
    pub gpu: &'static str,
    pub mem: &'static str,
    pub disk: &'static str,
    pub net: &'static str,
}

/// Single source of truth for OSD category colors across Endfield and legacy themes.
pub fn osd_palette_for(theme_style: &str) -> OsdThemePalette {
    match theme_style {
        "endfield" => OsdThemePalette {
            fps: "#feef00",
            cpu: "#ffae00",
            gpu: "#00e5ff",
            mem: "#4ec9c4",
            disk: "#5aaee6",
            net: "#5fd08f",
        },
        "midnight" => OsdThemePalette {
            fps: "#a78bfa",
            cpu: "#818cf8",
            gpu: "#5b9bf0",
            mem: "#4cc6e0",
            disk: "#c77df0",
            net: "#5fd0b0",
        },
        "terminal" => OsdThemePalette {
            fps: "#46e07a",
            cpu: "#8fe04a",
            gpu: "#36e0a0",
            mem: "#3fd9c0",
            disk: "#d7e04a",
            net: "#36d6e0",
        },
        "cyberpunk" => OsdThemePalette {
            fps: "#ffe600",
            cpu: "#ffc42e",
            gpu: "#18c5de",
            mem: "#11a9e8",
            disk: "#3b90f0",
            net: "#5e84f2",
        },
        "porcelain" => OsdThemePalette {
            fps: "#5ab0f5",
            cpu: "#4fc4e6",
            gpu: "#7a9cf5",
            mem: "#54c8c0",
            disk: "#c78cee",
            net: "#5fcf92",
        },
        "sandstone" => OsdThemePalette {
            fps: "#f0a24e",
            cpu: "#f08259",
            gpu: "#e6b43c",
            mem: "#6cc78a",
            disk: "#5aaee6",
            net: "#f07aa8",
        },
        // Default / graphite (Endfield tactical yellow-accented warm palette)
        _ => OsdThemePalette {
            fps: "#ff9e47",
            cpu: "#ff8259",
            gpu: "#f2b43c",
            mem: "#4ec9c4",
            disk: "#5aaee6",
            net: "#5fd08f",
        },
    }
}

pub fn hex_to_rgba_u32(hex: &str) -> u32 {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 {
        return 0xFFFF_FFFF;
    }
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(255) as u32;
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(255) as u32;
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(255) as u32;
    (r << 24) | (g << 16) | (b << 8) | 0xFF
}

/// Packed `0xRRGGBBAA` row colors for `corepilot_osd_ipc`:
/// `[FPS, FRAMETIME, CPU, GPU, VRAM, RAM, DISK, NET]`.
pub fn osd_row_colors_rgba(theme_style: &str) -> Vec<u32> {
    let p = osd_palette_for(theme_style);
    [p.fps, p.fps, p.cpu, p.gpu, p.gpu, p.mem, p.disk, p.net]
        .into_iter()
        .map(hex_to_rgba_u32)
        .collect()
}

// =============================================================================
// 4. Record Targets (`corepilot-record-targets`, v0)
// =============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordTarget {
    pub name: String,
    pub list: ListKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RecordTargetsState {
    pub targets: Vec<RecordTarget>,
}

// =============================================================================
// 5. Perf History (`corepilot-perf-history`, v2)
// =============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfSessionMeta {
    pub id: String,
    pub exe: String,
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    pub started_at: f64,
    pub ended_at: f64,
    #[serde(default, deserialize_with = "deserialize_u64_flexible")]
    pub duration_sec: u64,
    #[serde(default)]
    pub cpu_name: Option<String>,
    #[serde(default)]
    pub gpu_name: Option<String>,
    #[serde(default)]
    pub refresh_hz: Option<f64>,
    #[serde(default)]
    pub summary: PerfSummaryOut,
    /// Legacy v1 inline samples fallback (written out to `perf-sessions/<id>.json`
    /// during v1→v2 migration and cleared only once the atomic write succeeds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<Vec<PerfSampleOut>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PerfHistoryState {
    pub sessions: Vec<PerfSessionMeta>,
}

/// Strip `.exe` extension (case-insensitive) for display name.
pub fn game_display_name(exe: &str) -> String {
    let trimmed = exe.trim();
    if trimmed.len() >= 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".exe") {
        trimmed[..trimmed.len() - 4].to_string()
    } else {
        trimmed.to_string()
    }
}

impl PerfHistoryState {
    /// Migrate v1 → v2 (and repair any leftover inline samples): writes each
    /// inline `samples` array to `perf-sessions/<id>.json` via `persist.rs`,
    /// clearing `row.samples = None` ONLY once the file write succeeds.
    fn migrate_and_repair(mut self, version: u32) -> (Self, bool) {
        let mut changed = version < VER_PERF_HISTORY;
        for row in &mut self.sessions {
            if let Some(ref samples) = row.samples {
                if let Ok(json) = serde_json::to_string(samples) {
                    if persist::perf_session_save_blocking(&row.id, &json).is_ok() {
                        row.samples = None;
                        changed = true;
                    }
                }
            }
        }
        (self, changed)
    }

    /// Scan `perf-sessions/*.json` on disk and import any self-contained
    /// `origin/main` session files (`{ id, meta, summary, samples }`) that are
    /// not yet present in `self.sessions`, sorting newest-first.
    pub fn import_disk_sessions(&mut self) {
        let existing: HashSet<String> = self.sessions.iter().map(|s| s.id.clone()).collect();
        let mut imported = 0usize;
        for id in persist::perf_session_all_ids_blocking() {
            if existing.contains(&id) {
                continue;
            }
            let Some(raw) = persist::perf_session_load_blocking(&id) else {
                continue;
            };
            if let Some(meta) = parse_self_contained_perf_session(&id, &raw) {
                self.sessions.push(meta);
                imported += 1;
            }
        }
        if imported > 0 {
            self.sessions
                .sort_by(|a, b| b.started_at.total_cmp(&a.started_at));
            self.sessions.truncate(MAX_PERF_SESSIONS);
        }
    }

    /// Safe non-destructive stub: `origin/main` stores self-contained session
    /// files directly in `perf-sessions/<id>.json` without an index, so
    /// deleting files absent from `corepilot-perf-history` would wipe real
    /// user game reports (P0 #2). Explicit deletion happens via
    /// `remove_perf_session` / `clear_perf_history` only.
    pub fn sweep_orphan_samples(&self, _recently_saved: &HashSet<String>) {}
}

/// Parse an `origin/main` self-contained `perf-sessions/<id>.json` payload
/// (`{ id?, meta: { exe, name?, path?, startedAt, endedAt, durationSec, cpuName?, gpuName?, refreshHz? }, summary, samples }`)
/// into a [`PerfSessionMeta`] index row (without keeping the heavy `samples` array in RAM).
pub fn parse_self_contained_perf_session(file_id: &str, raw: &str) -> Option<PerfSessionMeta> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;
    let meta = obj.get("meta")?.as_object()?;
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(file_id)
        .to_string();
    let exe = meta.get("exe").and_then(Value::as_str)?.to_string();
    let name = meta
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| game_display_name(&exe));
    let path = meta.get("path").and_then(Value::as_str).map(String::from);
    let started_at = meta.get("startedAt").and_then(Value::as_f64).unwrap_or(0.0);
    let ended_at = meta
        .get("endedAt")
        .and_then(Value::as_f64)
        .unwrap_or(started_at);
    let duration_sec = meta
        .get("durationSec")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_f64().map(|f| f.max(0.0).round() as u64))
        })
        .unwrap_or(0);
    let cpu_name = meta
        .get("cpuName")
        .and_then(Value::as_str)
        .map(String::from);
    let gpu_name = meta
        .get("gpuName")
        .and_then(Value::as_str)
        .map(String::from);
    let refresh_hz = meta.get("refreshHz").and_then(Value::as_f64);
    let summary = obj
        .get("summary")
        .and_then(|v| serde_json::from_value::<PerfSummaryOut>(v.clone()).ok())
        .unwrap_or_default();
    Some(PerfSessionMeta {
        id,
        exe,
        name,
        path,
        started_at,
        ended_at,
        duration_sec,
        cpu_name,
        gpu_name,
        refresh_hz,
        summary,
        samples: None,
    })
}

/// Extract the `Vec<PerfSampleOut>` from either a legacy array file (`[...]`)
/// or an `origin/main` self-contained session file (`{ meta, summary, samples: [...] }`).
pub fn parse_perf_session_samples(raw: &str) -> Vec<PerfSampleOut> {
    if let Ok(samples) = serde_json::from_str::<Vec<PerfSampleOut>>(raw) {
        return samples;
    }
    if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(raw) {
        if let Some(samples_val) = map.remove("samples") {
            if let Ok(samples) = serde_json::from_value::<Vec<PerfSampleOut>>(samples_val) {
                return samples;
            }
        }
    }
    Vec::new()
}

// =============================================================================
// 6. Fan Profiles (`corepilot-fan-profiles`, v1)
// =============================================================================

fn default_spin_pct() -> f32 {
    100.0
}
fn default_min_duty() -> f32 {
    20.0
}
fn default_manual_pct() -> f32 {
    50.0
}
fn default_fan_mode() -> String {
    "auto".to_string()
}

pub fn default_fan_curve() -> Vec<CurvePoint> {
    vec![
        CurvePoint { temp_c: 30.0, duty: 30.0 },
        CurvePoint { temp_c: 45.0, duty: 38.0 },
        CurvePoint { temp_c: 55.0, duty: 50.0 },
        CurvePoint { temp_c: 65.0, duty: 65.0 },
        CurvePoint { temp_c: 75.0, duty: 85.0 },
        CurvePoint { temp_c: 85.0, duty: 100.0 },
    ]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FanConfig {
    #[serde(default = "default_fan_mode")]
    pub mode: String,
    #[serde(default = "default_manual_pct")]
    pub manual_pct: f32,
    #[serde(default)]
    pub temp_source_id: Option<String>,
    #[serde(default = "default_fan_curve")]
    pub curve: Vec<CurvePoint>,
    #[serde(default = "default_min_duty")]
    pub min_duty: f32,
    #[serde(default = "default_spin_pct")]
    pub spin_up_pct: f32,
    #[serde(default = "default_spin_pct")]
    pub spin_down_pct: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_source_id2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve2: Option<Vec<CurvePoint>>,
}

impl Default for FanConfig {
    fn default() -> Self {
        Self {
            mode: default_fan_mode(),
            manual_pct: 50.0,
            temp_source_id: None,
            curve: default_fan_curve(),
            min_duty: 20.0,
            spin_up_pct: 100.0,
            spin_down_pct: 100.0,
            temp_source_id2: None,
            curve2: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FanProfile {
    pub id: String,
    pub name: String,
    pub configs: HashMap<String, FanConfig>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FanProfilesState {
    pub configs: HashMap<String, FanConfig>,
    pub apply_on_startup: bool,
    pub labels: HashMap<String, String>,
    pub spun_fans: Vec<String>,
    pub profiles: Vec<FanProfile>,
    pub active_profile_id: Option<String>,
    #[serde(default)]
    pub pending_profile_id: Option<String>,
    /// User-customized curves for built-in fan presets (`preset-*` id -> curve).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub preset_curves: HashMap<String, Vec<CurvePoint>>,
}

/// Convert UI fan config map into backend [`FanChannelConfig`] list.
pub fn to_backend_fan_configs(configs: &HashMap<String, FanConfig>) -> Vec<FanChannelConfig> {
    configs
        .iter()
        .map(|(control_id, c)| FanChannelConfig {
            control_id: control_id.clone(),
            mode: c.mode.clone(),
            manual_pct: c.manual_pct,
            temp_source_id: c.temp_source_id.clone(),
            curve: c.curve.clone(),
            min_duty: c.min_duty,
            spin_up_pct: c.spin_up_pct,
            spin_down_pct: c.spin_down_pct,
            temp_source_id2: c.temp_source_id2.clone(),
            curve2: c.curve2.clone().unwrap_or_default(),
        })
        .collect()
}

/// Apply synthesized auto-tune curves into `FanProfilesState` (GPU fans are
/// handed back to BIOS/driver auto, matching `fanAutotune.ts::applyTuned`).
pub fn apply_tuned_curves(
    fp: &mut FanProfilesState,
    curves: &[TunedFanCurve],
    cpu_source_id: Option<&str>,
    gpu_source_id: Option<&str>,
) {
    for c in curves {
        if c.control_id.starts_with("/gpu") {
            if let Some(existing) = fp.configs.get_mut(&c.control_id) {
                if existing.mode == "curve" {
                    existing.mode = "auto".to_string();
                }
            }
            continue;
        }
        let prev = fp.configs.get(&c.control_id).cloned().unwrap_or_default();
        fp.configs.insert(
            c.control_id.clone(),
            FanConfig {
                mode: "curve".to_string(),
                curve: c.curve.clone(),
                curve2: Some(c.curve2.clone()),
                temp_source_id: cpu_source_id
                    .map(str::to_string)
                    .or(prev.temp_source_id),
                temp_source_id2: if c.curve2.is_empty() {
                    None
                } else {
                    gpu_source_id.map(str::to_string)
                },
                min_duty: c.min_duty,
                spin_up_pct: c.spin_up_pct,
                spin_down_pct: c.spin_down_pct,
                ..prev
            },
        );
    }
}

/// True when the user hand-edited live fan configs away from the tuned curves.
pub fn curves_diverge(configs: &HashMap<String, FanConfig>, tuned: &[TunedFanCurve]) -> bool {
    fn points_differ(a: &[CurvePoint], b: &[CurvePoint]) -> bool {
        if a.len() != b.len() {
            return true;
        }
        a.iter()
            .zip(b.iter())
            .any(|(pa, pb)| (pa.temp_c - pb.temp_c).abs() > 0.05 || (pa.duty - pb.duty).abs() > 0.55)
    }

    for t in tuned {
        let Some(c) = configs.get(&t.control_id) else {
            return true;
        };
        if c.mode != "curve" {
            return true;
        }
        if points_differ(&c.curve, &t.curve) {
            return true;
        }
        if points_differ(c.curve2.as_deref().unwrap_or(&[]), &t.curve2) {
            return true;
        }
        if (c.min_duty - t.min_duty).abs() > 0.55 {
            return true;
        }
    }
    false
}

/// Invert measured calibration sweep points to build a smooth airflow-targeted curve.
pub fn calibrated_curve_from_points(cal: &FanCalibration, min_start_duty: f32) -> Vec<CurvePoint> {
    let lo = min_start_duty.clamp(MIN_SAFE_FAN_DUTY, 50.0).round();
    let usable: Vec<&crate::fan::CalibPoint> = cal
        .points
        .iter()
        .filter(|p| p.duty.is_finite() && p.rpm.is_finite() && p.rpm > 0.0)
        .collect();
    if usable.len() < 3 || cal.max_rpm <= 0.0 {
        let span = 100.0 - lo;
        return vec![
            CurvePoint { temp_c: 40.0, duty: lo },
            CurvePoint { temp_c: 60.0, duty: (lo + span * 0.28).round() },
            CurvePoint { temp_c: 75.0, duty: (lo + span * 0.60).round() },
            CurvePoint { temp_c: 85.0, duty: 100.0 },
        ];
    }
    let mut sorted = usable;
    sorted.sort_by(|a, b| a.duty.total_cmp(&b.duty));
    let targets = [(40.0_f32, 0.0_f32), (60.0, 0.35), (75.0, 0.65), (85.0, 1.0)];
    let mut curve: Vec<CurvePoint> = targets
        .into_iter()
        .map(|(temp_c, frac)| {
            let duty = if frac <= 0.0 {
                lo
            } else {
                let target_rpm = frac * cal.max_rpm;
                if target_rpm <= sorted[0].rpm {
                    sorted[0].duty.round().max(lo)
                } else if target_rpm >= sorted[sorted.len() - 1].rpm {
                    100.0
                } else {
                    let mut out = 100.0;
                    for w in sorted.windows(2) {
                        if target_rpm >= w[0].rpm && target_rpm <= w[1].rpm {
                            let span = w[1].rpm - w[0].rpm;
                            let d = if span <= 0.0 {
                                w[1].duty
                            } else {
                                w[0].duty + ((target_rpm - w[0].rpm) / span) * (w[1].duty - w[0].duty)
                            };
                            out = d.round().clamp(lo, 100.0);
                            break;
                        }
                    }
                    out
                }
            };
            CurvePoint { temp_c, duty }
        })
        .collect();
    for i in 1..curve.len() {
        if curve[i].duty < curve[i - 1].duty {
            curve[i].duty = curve[i - 1].duty;
        }
    }
    curve
}

// =============================================================================
// 7. Fan Autotune (`corepilot-fan-autotune`, v1)
// =============================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassiveLogEntry {
    pub at_ms: f64,
    pub axis: String,
    pub delta_c: f32,
    pub median_residual_c: f32,
}

pub fn default_tune_params() -> AutoTuneParams {
    AutoTuneParams {
        target_temp_c: 85.0,
        target_gpu_temp_c: 80.0,
        quiet_floor_pct: 25.0,
        noise_ceil_pct: 100.0,
        groups: HashMap::new(),
        reuse_calibration: None,
        allow_background_load: false,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FanAutotuneState {
    #[serde(default)]
    pub result: Option<AutoTuneResult>,
    #[serde(default = "default_tune_params")]
    pub params: AutoTuneParams,
    #[serde(default = "default_true")]
    pub passive_enabled: bool,
    #[serde(default)]
    pub passive_log: Vec<PassiveLogEntry>,
    /// Persisted standalone fan calibration sweeps (`cp.profiles.calibrations`) reused by AutoTune.
    #[serde(default)]
    pub calibrations: Vec<FanCalibration>,
    /// Transient session-only flag (matches `partialize` in `fanAutotune.ts`).
    #[serde(skip)]
    pub passive_paused: bool,
}

impl Default for FanAutotuneState {
    fn default() -> Self {
        Self {
            result: None,
            params: default_tune_params(),
            passive_enabled: true,
            passive_log: Vec::new(),
            calibrations: Vec::new(),
            passive_paused: false,
        }
    }
}

// =============================================================================
// 8. GPU Profiles (`corepilot-gpu-profiles`, v1)
// =============================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuProfile {
    pub id: String,
    pub name: String,
    pub settings: GpuOcSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpuProfilesState {
    pub profiles: Vec<GpuProfile>,
    pub active_id: Option<String>,
    pub apply_on_startup: bool,
}

// =============================================================================
// 9. Tweaks (`corepilot-tweaks`, v2)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TweaksState {
    pub applied: HashMap<String, bool>,
    pub snapshots: HashMap<String, String>,
}

// =============================================================================
// 10. UI Persisted Prefs (`corepilot-ui`, v1)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiPersistState {
    pub optimize_on_startup: bool,
    pub amd_tuning_unlocked: bool,
}

// =============================================================================
// Unified StoreBundle (load, migrate, and per-section crash-safe save)
// =============================================================================

#[derive(Clone, Debug, Default)]
pub struct StoreBundle {
    pub settings: SettingsState,
    pub groups: GroupsState,
    pub osd: OsdConfig,
    pub osd_targets: OsdTargetsState,
    pub record_targets: RecordTargetsState,
    pub perf_history: PerfHistoryState,
    pub fan_profiles: FanProfilesState,
    pub fan_autotune: FanAutotuneState,
    pub gpu_profiles: GpuProfilesState,
    pub tweaks: TweaksState,
    pub ui: UiPersistState,
    /// Original `cp.settings` JSON map preserved verbatim so unknown keys
    /// (`widgets`, `procCols`, `gpuMode`, `glass`, `tbV3`, `osd.injectAllow`, …)
    /// are never lost on write-back.
    cp_settings_base: Option<serde_json::Map<String, Value>>,
    /// Original `cp.profiles` JSON map preserved verbatim so unknown keys
    /// (`presetCurves`, `fanLabels`, `spun`, `legacy*`, …) are never lost on write-back.
    cp_profiles_base: Option<serde_json::Map<String, Value>>,
}

impl StoreBundle {
    /// Hydrate `cp.settings` (v3) fields on top of this bundle, preserving the
    /// raw JSON map for lossless write-back.
    pub fn apply_cp_settings_map(&mut self, map: serde_json::Map<String, Value>) {
        if let Some(v) = map.get("lang").and_then(Value::as_str) {
            self.settings.language = v.to_string();
        }
        if let Some(v) = map.get("style").and_then(Value::as_str) {
            self.settings.theme_style = v.to_string();
        }
        if let Some(v) = map.get("glow").and_then(Value::as_str) {
            self.settings.glow = v.to_string();
        }
        if let Some(v) = map.get("reduceMotion").and_then(Value::as_bool) {
            self.settings.reduce_motion = v;
        }
        if let Some(v) = map.get("followSystemMotion").and_then(Value::as_bool) {
            self.settings.follow_system_motion = v;
        }
        if let Some(v) = map.get("gpuMode").and_then(Value::as_str) {
            self.settings.gpu_mode = v.to_string();
        }
        if let Some(v) = map.get("glass").and_then(Value::as_bool) {
            self.settings.acrylic = v;
        }
        if let Some(v) = map.get("procCols") {
            if let Ok(cols) = serde_json::from_value::<Vec<String>>(v.clone()) {
                self.settings.proc_cols = cols;
            }
        }
        if let Some(v) = map.get("opacity").and_then(Value::as_u64) {
            self.settings.window_opacity = v.clamp(30, 100) as u8;
        }
        if let Some(v) = map.get("closeToTray").and_then(Value::as_bool) {
            self.settings.close_to_tray = v;
        }
        if let Some(v) = map.get("pollMs").and_then(Value::as_u64) {
            self.settings.poll_ms = v.clamp(250, 10_000);
        }
        if let Some(v) = map.get("bgRecord").and_then(Value::as_bool) {
            self.settings.bg_record = v;
        }
        if let Some(v) = map.get("autoShowReport").and_then(Value::as_bool) {
            self.settings.auto_show_report = v;
        }
        if let Some(v) = map.get("gameNotify").and_then(Value::as_bool) {
            self.settings.game_notify = v;
        }
        if let Some(v) = map.get("amdTuning").and_then(Value::as_bool) {
            self.ui.amd_tuning_unlocked = v;
        }
        if let Some(v) = map.get("tuneAllowBusy").and_then(Value::as_bool) {
            self.settings.tune_allow_busy = v;
        }
        if let Some(v) = map.get("autoCheckUpdates").and_then(Value::as_bool) {
            self.settings.auto_check_updates = v;
        }
        if let Some(v) = map.get("perfDevices") {
            if let Ok(cards) = serde_json::from_value::<PerfCards>(v.clone()) {
                self.settings.perf_cards = cards;
            }
        }
        if let Some(v) = map.get("automation") {
            if let Ok(jobs) = serde_json::from_value::<Vec<AutomationJobCfg>>(v.clone()) {
                self.settings.automation = jobs;
                self.settings.ensure_automation_defaults();
            }
        }
        if let Some(rec) = map.get("recorder").and_then(Value::as_object) {
            if let Some(en) = rec.get("enabled").and_then(Value::as_bool) {
                self.settings.perf_recording = en;
            }
            let mut targets = Vec::new();
            if let Some(arr) = rec.get("white").and_then(Value::as_array) {
                for item in arr.iter().filter_map(Value::as_str) {
                    targets.push(RecordTarget {
                        name: item.to_string(),
                        list: ListKind::White,
                    });
                }
            }
            if let Some(arr) = rec.get("black").and_then(Value::as_array) {
                for item in arr.iter().filter_map(Value::as_str) {
                    targets.push(RecordTarget {
                        name: item.to_string(),
                        list: ListKind::Black,
                    });
                }
            }
            if rec.contains_key("white") || rec.contains_key("black") {
                self.record_targets.targets = targets;
            }
        }
        if let Some(osd) = map.get("osd").and_then(Value::as_object) {
            if let Some(mode) = osd.get("mode").and_then(Value::as_str) {
                match mode {
                    "off" => {
                        self.osd.enabled = false;
                        self.osd.inject = false;
                    }
                    "window" => {
                        self.osd.enabled = true;
                        self.osd.inject = false;
                    }
                    "inject" => {
                        self.osd.enabled = true;
                        self.osd.inject = true;
                    }
                    _ => {}
                }
            }
            if let Some(layout) = osd.get("layout").and_then(Value::as_str) {
                self.osd.style = if layout == "column" {
                    OsdStyle::Vertical
                } else {
                    OsdStyle::Horizontal
                };
            }
            if let Some(pos) = osd.get("position") {
                if let Ok(p) = serde_json::from_value::<OsdPosition>(pos.clone()) {
                    self.osd.position = p;
                }
            }
            if let Some(metrics) = osd.get("metrics") {
                if let Ok(m) = serde_json::from_value::<Vec<String>>(metrics.clone()) {
                    self.osd.metrics = m;
                }
            }
            if let Some(scale) = osd.get("scale").and_then(Value::as_f64) {
                self.osd.scale = scale;
            }
            if let Some(bg) = osd.get("bg").and_then(Value::as_f64) {
                self.osd.opacity = bg;
            }
            if let Some(rounded) = osd.get("rounded").and_then(Value::as_bool) {
                self.osd.rounded = rounded;
            }
            if let Some(auto_games) = osd.get("autoGames").and_then(Value::as_bool) {
                self.osd.auto_games = auto_games;
            }
            if let Some(hotkey) = osd.get("hotkey").and_then(Value::as_str) {
                if !hotkey.trim().is_empty() {
                    self.osd.osd_hotkey = hotkey.trim().to_string();
                }
            }
            if let Some(allow) = osd.get("injectAllow") {
                if let Ok(list) = serde_json::from_value::<Vec<String>>(allow.clone()) {
                    self.osd.inject_allow = list;
                }
            }
            if let Some(targets) = osd.get("targets").and_then(Value::as_array) {
                let parsed: Vec<OsdTarget> = targets
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|name| OsdTarget {
                        name: name.to_string(),
                        list: ListKind::White,
                        config: None,
                    })
                    .collect();
                if !parsed.is_empty() {
                    self.osd_targets.targets = parsed;
                }
            }
        }
        if let Some(tb) = map.get("taskbar").and_then(Value::as_object) {
            if let Some(v) = tb.get("enabled").and_then(Value::as_bool) {
                self.osd.tb_enabled = v;
            }
            if let Some(v) = tb.get("singleLine").and_then(Value::as_bool) {
                self.osd.tb_single_line = v;
            }
            if let Some(v) = tb.get("barPosition").and_then(Value::as_str) {
                self.osd.tb_bar_position = v.to_string();
            }
            if let Some(v) = tb.get("offset").and_then(Value::as_i64) {
                self.osd.tb_offset = v as i32;
            }
            if let Some(v) = tb.get("size").and_then(Value::as_i64) {
                self.osd.tb_size = v as i32;
            }
            if let Some(v) = tb.get("bold").and_then(Value::as_bool) {
                self.osd.tb_bold = v;
            }
            if let Some(v) = tb.get("metrics") {
                if let Ok(m) = serde_json::from_value::<Vec<String>>(v.clone()) {
                    self.osd.tb_metrics = m;
                }
            }
            if let Some(v) = tb.get("themeFps").and_then(Value::as_str) {
                self.osd.tb_theme_fps = Some(v.to_string());
            }
            if let Some(v) = tb.get("themeCpu").and_then(Value::as_str) {
                self.osd.tb_theme_cpu = Some(v.to_string());
            }
            if let Some(v) = tb.get("themeGpu").and_then(Value::as_str) {
                self.osd.tb_theme_gpu = Some(v.to_string());
            }
            if let Some(v) = tb.get("themeMem").and_then(Value::as_str) {
                self.osd.tb_theme_mem = Some(v.to_string());
            }
            if let Some(v) = tb.get("themeDisk").and_then(Value::as_str) {
                self.osd.tb_theme_disk = Some(v.to_string());
            }
            if let Some(v) = tb.get("themeNet").and_then(Value::as_str) {
                self.osd.tb_theme_net = Some(v.to_string());
            }
        }
        self.cp_settings_base = Some(map);
    }

    /// Hydrate `cp.profiles` (v2) fields on top of this bundle, preserving the
    /// raw JSON map for lossless write-back.
    pub fn apply_cp_profiles_map(&mut self, map: serde_json::Map<String, Value>) {
        if let Some(opt) = map.get("optimizeOnStartup").and_then(Value::as_bool) {
            self.ui.optimize_on_startup = opt;
        }
        if let Some(tweaks_obj) = map.get("tweaks").and_then(Value::as_object) {
            self.tweaks.applied.clear();
            self.tweaks.snapshots.clear();
            for (id, snap_val) in tweaks_obj {
                let snap = snap_val.as_str().unwrap_or_default().to_string();
                self.tweaks.applied.insert(id.clone(), true);
                self.tweaks.snapshots.insert(id.clone(), snap);
            }
        }
        if let Some(groups_arr) = map.get("groups").and_then(Value::as_array) {
            let mut parsed = Vec::with_capacity(groups_arr.len());
            for item in groups_arr {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if id.is_empty() && name.is_empty() {
                    continue;
                }
                let hue = obj.get("hue").and_then(Value::as_f64).unwrap_or(182.0);
                let mask = obj
                    .get("mask")
                    .map(bigint_mask::value_to_mask)
                    .unwrap_or(0);
                let priority = obj
                    .get("priority")
                    .and_then(Value::as_u64)
                    .filter(|&p| p != 0)
                    .map(|p| p as u32);
                let patterns: Vec<String> = obj
                    .get("patterns")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(|s| s.to_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                parsed.push(GroupRule {
                    id,
                    name,
                    hue,
                    mask,
                    priority,
                    patterns,
                    builtin: None,
                });
            }
            if !parsed.is_empty() {
                self.groups.selected_id = self
                    .groups
                    .selected_id
                    .clone()
                    .filter(|sid| parsed.iter().any(|g| &g.id == sid))
                    .or_else(|| parsed.first().map(|g| g.id.clone()));
                self.groups.groups = parsed;
                self.groups.seeded = true;
            }
        }
        if let Some(gpu_obj) = map.get("gpu").and_then(Value::as_object) {
            if let Some(on_startup) = gpu_obj.get("onStartup").and_then(Value::as_bool) {
                self.gpu_profiles.apply_on_startup = on_startup;
            }
            if let Some(oc_val) = gpu_obj.get("oc") {
                if let Ok(oc) = serde_json::from_value::<GpuOcSettings>(oc_val.clone()) {
                    if oc != GpuOcSettings::default() {
                        if let Some(active_id) = self.gpu_profiles.active_id.clone() {
                            if let Some(p) = self
                                .gpu_profiles
                                .profiles
                                .iter_mut()
                                .find(|p| p.id == active_id)
                            {
                                p.settings = oc;
                            }
                        } else if let Some(first) = self.gpu_profiles.profiles.first_mut() {
                            first.settings = oc;
                            self.gpu_profiles.active_id = Some(first.id.clone());
                        } else {
                            let id = "cp-imported".to_string();
                            self.gpu_profiles.profiles.push(GpuProfile {
                                id: id.clone(),
                                name: "当前配置".into(),
                                settings: oc,
                            });
                            self.gpu_profiles.active_id = Some(id);
                        }
                    }
                }
            }
        }
        if let Some(fans_val) = map.get("fans") {
            if let Ok(fans) = serde_json::from_value::<HashMap<String, FanConfig>>(fans_val.clone())
            {
                if !fans.is_empty() {
                    self.fan_profiles.configs = fans;
                }
            }
        }
        if let Some(labels_val) = map.get("fanLabels") {
            if let Ok(labels) =
                serde_json::from_value::<HashMap<String, String>>(labels_val.clone())
            {
                if !labels.is_empty() {
                    self.fan_profiles.labels = labels;
                }
            }
        }
        if let Some(spun_val) = map.get("spun") {
            if let Ok(spun) = serde_json::from_value::<Vec<String>>(spun_val.clone()) {
                if !spun.is_empty() {
                    self.fan_profiles.spun_fans = spun;
                }
            }
        }
        if let Some(profiles_arr) = map.get("fanProfiles").and_then(Value::as_array) {
            let mut parsed = Vec::with_capacity(profiles_arr.len());
            for item in profiles_arr {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let configs = obj
                    .get("fans")
                    .or_else(|| obj.get("configs"))
                    .and_then(|v| serde_json::from_value::<HashMap<String, FanConfig>>(v.clone()).ok())
                    .unwrap_or_default();
                if !id.is_empty() {
                    parsed.push(FanProfile { id, name, configs });
                }
            }
            if !parsed.is_empty() {
                self.fan_profiles.profiles = parsed;
            }
        }
        if let Some(active) = map.get("fanActive") {
            self.fan_profiles.active_profile_id = active.as_str().map(String::from);
        }
        if let Some(pc_val) = map.get("presetCurves") {
            if let Ok(pc) =
                serde_json::from_value::<HashMap<String, Vec<CurvePoint>>>(pc_val.clone())
            {
                if !pc.is_empty() {
                    self.fan_profiles.preset_curves = pc;
                }
            }
        }
        if let Some(cals_val) = map.get("calibrations") {
            if let Ok(cals) = serde_json::from_value::<Vec<FanCalibration>>(cals_val.clone()) {
                if !cals.is_empty() {
                    self.fan_autotune.calibrations = cals;
                }
            }
        }
        if let Some(passive) = map.get("passive").and_then(Value::as_bool) {
            self.fan_autotune.passive_enabled = passive;
        }
        if let Some(tune_val) = map.get("tune") {
            if let Ok(Some(res)) = serde_json::from_value::<Option<AutoTuneResult>>(tune_val.clone())
            {
                self.fan_autotune.result = Some(res);
            }
        }
        self.cp_profiles_base = Some(map);
    }

    fn save_cp_settings_if_present(&self) -> Result<(), String> {
        let Some(mut map) = self.cp_settings_base.clone() else {
            return Ok(());
        };
        map.insert("lang".into(), Value::String(self.settings.language.clone()));
        map.insert("style".into(), Value::String(self.settings.theme_style.clone()));
        map.insert("glow".into(), Value::String(self.settings.glow.clone()));
        map.insert("reduceMotion".into(), Value::Bool(self.settings.reduce_motion));
        map.insert(
            "followSystemMotion".into(),
            Value::Bool(self.settings.follow_system_motion),
        );
        map.insert("gpuMode".into(), Value::String(self.settings.gpu_mode.clone()));
        map.insert("glass".into(), Value::Bool(self.settings.acrylic));
        if let Ok(v) = serde_json::to_value(&self.settings.proc_cols) {
            map.insert("procCols".into(), v);
        }
        map.insert("opacity".into(), Value::from(self.settings.window_opacity));
        map.insert("closeToTray".into(), Value::Bool(self.settings.close_to_tray));
        map.insert("pollMs".into(), Value::from(self.settings.poll_ms));
        map.insert("bgRecord".into(), Value::Bool(self.settings.bg_record));
        map.insert("autoShowReport".into(), Value::Bool(self.settings.auto_show_report));
        map.insert("gameNotify".into(), Value::Bool(self.settings.game_notify));
        map.insert("amdTuning".into(), Value::Bool(self.ui.amd_tuning_unlocked));
        map.insert("tuneAllowBusy".into(), Value::Bool(self.settings.tune_allow_busy));
        map.insert(
            "autoCheckUpdates".into(),
            Value::Bool(self.settings.auto_check_updates),
        );
        if let Ok(v) = serde_json::to_value(&self.settings.perf_cards) {
            map.insert("perfDevices".into(), v);
        }
        if let Ok(v) = serde_json::to_value(&self.settings.automation) {
            map.insert("automation".into(), v);
        }
        // Preserve any extra keys inside nested `recorder` object
        let mut rec = map
            .get("recorder")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        rec.insert("enabled".into(), Value::Bool(self.settings.perf_recording));
        let white: Vec<Value> = self
            .record_targets
            .targets
            .iter()
            .filter(|t| t.list == ListKind::White)
            .map(|t| Value::String(t.name.clone()))
            .collect();
        let black: Vec<Value> = self
            .record_targets
            .targets
            .iter()
            .filter(|t| t.list == ListKind::Black)
            .map(|t| Value::String(t.name.clone()))
            .collect();
        rec.insert("white".into(), Value::Array(white));
        rec.insert("black".into(), Value::Array(black));
        map.insert("recorder".into(), Value::Object(rec));

        // Preserve extra keys inside nested `osd` object (`injectAllow`, `hotkey`, `autoGames`)
        let mut osd = map
            .get("osd")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mode = if !self.osd.enabled {
            "off"
        } else if self.osd.inject {
            "inject"
        } else {
            "window"
        };
        osd.insert("mode".into(), Value::String(mode.into()));
        osd.insert(
            "layout".into(),
            Value::String(
                if self.osd.style == OsdStyle::Vertical {
                    "column"
                } else {
                    "row"
                }
                .into(),
            ),
        );
        if let Ok(p) = serde_json::to_value(self.osd.position) {
            osd.insert("position".into(), p);
        }
        if let Ok(m) = serde_json::to_value(&self.osd.metrics) {
            osd.insert("metrics".into(), m);
        }
        osd.insert("scale".into(), Value::from(self.osd.scale));
        osd.insert("bg".into(), Value::from(self.osd.opacity));
        osd.insert("rounded".into(), Value::Bool(self.osd.rounded));
        osd.insert("autoGames".into(), Value::Bool(self.osd.auto_games));
        osd.insert("hotkey".into(), Value::String(self.osd.osd_hotkey.clone()));
        if let Ok(allow) = serde_json::to_value(&self.osd.inject_allow) {
            osd.insert("injectAllow".into(), allow);
        }
        map.insert("osd".into(), Value::Object(osd));

        // Preserve extra keys inside nested `taskbar` object (`tbV3`, etc.)
        let mut tb = map
            .get("taskbar")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        tb.insert("enabled".into(), Value::Bool(self.osd.tb_enabled));
        tb.insert("singleLine".into(), Value::Bool(self.osd.tb_single_line));
        tb.insert(
            "barPosition".into(),
            Value::String(self.osd.tb_bar_position.clone()),
        );
        tb.insert("offset".into(), Value::from(self.osd.tb_offset));
        tb.insert("size".into(), Value::from(self.osd.tb_size));
        tb.insert("bold".into(), Value::Bool(self.osd.tb_bold));
        if let Ok(m) = serde_json::to_value(&self.osd.tb_metrics) {
            tb.insert("metrics".into(), m);
        }
        for (k, opt) in [
            ("themeFps", &self.osd.tb_theme_fps),
            ("themeCpu", &self.osd.tb_theme_cpu),
            ("themeGpu", &self.osd.tb_theme_gpu),
            ("themeMem", &self.osd.tb_theme_mem),
            ("themeDisk", &self.osd.tb_theme_disk),
            ("themeNet", &self.osd.tb_theme_net),
        ] {
            if let Some(c) = opt {
                tb.insert(k.into(), Value::String(c.clone()));
            } else {
                tb.remove(k);
            }
        }
        map.insert("taskbar".into(), Value::Object(tb));

        persist::persist_set_blocking(
            KEY_CP_SETTINGS.to_string(),
            encode_envelope(&Value::Object(map), VER_CP_SETTINGS)?,
        )
    }

    fn save_cp_profiles_if_present(&self) -> Result<(), String> {
        let Some(mut map) = self.cp_profiles_base.clone() else {
            return Ok(());
        };
        map.insert(
            "optimizeOnStartup".into(),
            Value::Bool(self.ui.optimize_on_startup),
        );
        // Tweaks: origin/main stores only currently-applied tweaks as `{ id: snapshot }`
        let mut tweaks_obj = serde_json::Map::new();
        for (id, &on) in &self.tweaks.applied {
            if on {
                let snap = self
                    .tweaks
                    .snapshots
                    .get(id)
                    .cloned()
                    .unwrap_or_default();
                tweaks_obj.insert(id.clone(), Value::String(snap));
            }
        }
        map.insert("tweaks".into(), Value::Object(tweaks_obj));

        // Groups (origin/main v2 schema: `mask` as decimal string)
        let groups_arr: Vec<Value> = self
            .groups
            .groups
            .iter()
            .map(|g| {
                serde_json::json!({
                    "id": g.id,
                    "name": g.name,
                    "hue": g.hue,
                    "mask": g.mask.to_string(),
                    "priority": g.priority.map(Value::from).unwrap_or(Value::Null),
                    "patterns": g.patterns,
                })
            })
            .collect();
        map.insert("groups".into(), Value::Array(groups_arr));

        // GPU OC
        let mut gpu = map
            .get("gpu")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        gpu.insert(
            "onStartup".into(),
            Value::Bool(self.gpu_profiles.apply_on_startup),
        );
        if let Some(active) = self
            .gpu_profiles
            .active_id
            .as_deref()
            .and_then(|id| self.gpu_profiles.profiles.iter().find(|p| p.id == id))
        {
            if let Ok(oc) = serde_json::to_value(&active.settings) {
                gpu.insert("oc".into(), oc);
            }
        }
        map.insert("gpu".into(), Value::Object(gpu));

        // Fans & passive autotune
        if let Ok(fans) = serde_json::to_value(&self.fan_profiles.configs) {
            map.insert("fans".into(), fans);
        }
        if let Ok(labels) = serde_json::to_value(&self.fan_profiles.labels) {
            map.insert("fanLabels".into(), labels);
        }
        if let Ok(spun) = serde_json::to_value(&self.fan_profiles.spun_fans) {
            map.insert("spun".into(), spun);
        }
        let fp_arr: Vec<Value> = self
            .fan_profiles
            .profiles
            .iter()
            .map(|p| {
                serde_json::json!({
                    "id": p.id,
                    "name": p.name,
                    "fans": p.configs,
                })
            })
            .collect();
        map.insert("fanProfiles".into(), Value::Array(fp_arr));
        map.insert(
            "fanActive".into(),
            self.fan_profiles
                .active_profile_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "passive".into(),
            Value::Bool(self.fan_autotune.passive_enabled),
        );
        if !self.fan_profiles.preset_curves.is_empty() {
            if let Ok(pc) = serde_json::to_value(&self.fan_profiles.preset_curves) {
                map.insert("presetCurves".into(), pc);
            }
        }
        if !self.fan_autotune.calibrations.is_empty() {
            if let Ok(cals) = serde_json::to_value(&self.fan_autotune.calibrations) {
                map.insert("calibrations".into(), cals);
            }
        }
        if let Some(ref res) = self.fan_autotune.result {
            if let Ok(tv) = serde_json::to_value(res) {
                map.insert("tune".into(), tv);
            }
        }

        persist::persist_set_blocking(
            KEY_CP_PROFILES.to_string(),
            encode_envelope(&Value::Object(map), VER_CP_PROFILES)?,
        )
    }

    /// Load every persisted store from `corepilot.store.json` via `persist.rs`,
    /// executing all schema migrations automatically and saving migrated blobs
    /// back atomically. Reads `cp.settings` (v3) and `cp.profiles` (v2) as
    /// primary when present on disk, falling back cleanly to `corepilot-*`.
    pub fn load_from_persist() -> Self {
        let mut bundle = Self::default();

        // 1. Settings (v1 -> v2 -> v3: Alabaster light default migration)
        if let Some(raw) = persist::persist_get_blocking(KEY_SETTINGS) {
            if let Some((s, ver)) = decode_envelope::<SettingsState>(&raw) {
                let (migrated, changed) = s.migrate(ver);
                bundle.settings = migrated;
                if changed {
                    let _ = bundle.save_settings();
                }
            }
        }

        // 2. Groups (v1 -> v2 -> v3)
        if let Some(raw) = persist::persist_get_blocking(KEY_GROUPS) {
            if let Some((g, ver)) = decode_envelope::<GroupsState>(&raw) {
                let (migrated, changed) = g.migrate(ver);
                bundle.groups = migrated;
                if changed {
                    let _ = bundle.save_groups();
                }
            }
        }

        // 3. OSD (v1..v3 -> v4)
        if let Some(raw) = persist::persist_get_blocking(KEY_OSD) {
            if let Some((o, ver)) = decode_envelope::<OsdConfig>(&raw) {
                let (migrated, changed) = o.migrate(ver);
                bundle.osd = migrated;
                if changed {
                    let _ = bundle.save_osd();
                }
            }
        }

        // 4. OSD targets (v1)
        if let Some(raw) = persist::persist_get_blocking(KEY_OSD_TARGETS) {
            if let Some((t, _)) = decode_envelope::<OsdTargetsState>(&raw) {
                bundle.osd_targets = t;
            }
        }

        // 5. Record targets (v0)
        if let Some(raw) = persist::persist_get_blocking(KEY_RECORD_TARGETS) {
            if let Some((t, _)) = decode_envelope::<RecordTargetsState>(&raw) {
                bundle.record_targets = t;
            }
        }

        // 6. Perf history (v1 -> v2 inline sample split + import self-contained origin/main disk sessions)
        if let Some(raw) = persist::persist_get_blocking(KEY_PERF_HISTORY) {
            if let Some((h, ver)) = decode_envelope::<PerfHistoryState>(&raw) {
                let (migrated, changed) = h.migrate_and_repair(ver);
                bundle.perf_history = migrated;
                if changed {
                    let _ = bundle.save_perf_history();
                }
            }
        }
        bundle.perf_history.import_disk_sessions();

        // 7. Fan profiles (v1)
        if let Some(raw) = persist::persist_get_blocking(KEY_FAN_PROFILES) {
            if let Some((f, _)) = decode_envelope::<FanProfilesState>(&raw) {
                bundle.fan_profiles = f;
            }
        }

        // 8. Fan autotune (v1)
        if let Some(raw) = persist::persist_get_blocking(KEY_FAN_AUTOTUNE) {
            if let Some((a, _)) = decode_envelope::<FanAutotuneState>(&raw) {
                bundle.fan_autotune = a;
            }
        }

        // 9. GPU profiles (v1)
        if let Some(raw) = persist::persist_get_blocking(KEY_GPU_PROFILES) {
            if let Some((g, _)) = decode_envelope::<GpuProfilesState>(&raw) {
                bundle.gpu_profiles = g;
            }
        }

        // 10. Tweaks (v1 -> v2)
        if let Some(raw) = persist::persist_get_blocking(KEY_TWEAKS) {
            if let Some((t, ver)) = decode_envelope::<TweaksState>(&raw) {
                bundle.tweaks = t;
                if ver < VER_TWEAKS {
                    let _ = bundle.save_tweaks();
                }
            }
        }

        // 11. UI persisted prefs (v1)
        if let Some(raw) = persist::persist_get_blocking(KEY_UI) {
            if let Some((u, _)) = decode_envelope::<UiPersistState>(&raw) {
                bundle.ui = u;
            }
        }

        // Primary unified `origin/main` stores (`cp.settings` v3 + `cp.profiles` v2).
        // Overlaid after legacy `corepilot-*` keys so the user's real live settings,
        // 5 Cron automation jobs, 13 tweak snapshots, groups, GPU OC, and fan profiles
        // take precedence while preserving all unknown keys losslessly on write-back.
        if let Some(raw) = persist::persist_get_blocking(KEY_CP_SETTINGS) {
            if let Some((Value::Object(map), _)) = decode_envelope::<Value>(&raw) {
                bundle.apply_cp_settings_map(map);
            }
        }
        if let Some(raw) = persist::persist_get_blocking(KEY_CP_PROFILES) {
            if let Some((Value::Object(map), _)) = decode_envelope::<Value>(&raw) {
                bundle.apply_cp_profiles_map(map);
            }
        }

        bundle
    }

    pub fn save_settings(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_SETTINGS.to_string(),
            encode_envelope(&self.settings, VER_SETTINGS)?,
        )?;
        self.save_cp_settings_if_present()
    }

    pub fn save_groups(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_GROUPS.to_string(),
            encode_envelope(&self.groups, VER_GROUPS)?,
        )?;
        self.save_cp_profiles_if_present()
    }

    pub fn save_osd(&self) -> Result<(), String> {
        persist::persist_set_blocking(KEY_OSD.to_string(), encode_envelope(&self.osd, VER_OSD)?)?;
        self.save_cp_settings_if_present()
    }

    pub fn save_osd_targets(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_OSD_TARGETS.to_string(),
            encode_envelope(&self.osd_targets, VER_OSD_TARGETS)?,
        )
    }

    pub fn save_record_targets(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_RECORD_TARGETS.to_string(),
            encode_envelope(&self.record_targets, VER_RECORD_TARGETS)?,
        )?;
        self.save_cp_settings_if_present()
    }

    pub fn save_perf_history(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_PERF_HISTORY.to_string(),
            encode_envelope(&self.perf_history, VER_PERF_HISTORY)?,
        )
    }

    pub fn save_fan_profiles(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_FAN_PROFILES.to_string(),
            encode_envelope(&self.fan_profiles, VER_FAN_PROFILES)?,
        )?;
        self.save_cp_profiles_if_present()
    }

    pub fn save_fan_autotune(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_FAN_AUTOTUNE.to_string(),
            encode_envelope(&self.fan_autotune, VER_FAN_AUTOTUNE)?,
        )?;
        self.save_cp_profiles_if_present()
    }

    pub fn save_gpu_profiles(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_GPU_PROFILES.to_string(),
            encode_envelope(&self.gpu_profiles, VER_GPU_PROFILES)?,
        )?;
        self.save_cp_profiles_if_present()
    }

    pub fn save_tweaks(&self) -> Result<(), String> {
        persist::persist_set_blocking(
            KEY_TWEAKS.to_string(),
            encode_envelope(&self.tweaks, VER_TWEAKS)?,
        )?;
        self.save_cp_profiles_if_present()
    }

    pub fn save_ui(&self) -> Result<(), String> {
        persist::persist_set_blocking(KEY_UI.to_string(), encode_envelope(&self.ui, VER_UI)?)?;
        let _ = self.save_cp_settings_if_present();
        self.save_cp_profiles_if_present()
    }
}

// =============================================================================
// Unit tests — proving 100% round-trip & migration parity with zustand JSON
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_v1_migrates_to_v3_alabaster_default_and_preserves_subsequent_dark_choice() {
        assert_eq!(SettingsState::default().theme, "light");

        let legacy_v1 = Value::String(
            r#"{"state":{"theme":"dark","themeStyle":"cyberpunk","windowOpacity":88,"language":"en","pollMs":2000},"version":1}"#
                .to_string(),
        );
        let (settings, ver) = decode_envelope::<SettingsState>(&legacy_v1).unwrap();
        assert_eq!(ver, 1);
        let (migrated, changed) = settings.migrate(ver);
        assert!(changed);
        assert_eq!(migrated.theme, "light");
        assert_eq!(migrated.theme_style, "cyberpunk");
        assert_eq!(migrated.window_opacity, 88);
        assert_eq!(migrated.language, "en");
        assert_eq!(migrated.poll_ms, 2000);
        // v2 defaults
        assert!(migrated.auto_check_updates);
        assert_eq!(migrated.skipped_version, None);
        assert_eq!(migrated.last_update_check, 0);
        // Additive defaults
        assert_eq!(migrated.fx_tier, FxTier::Tactical);
        assert!(!migrated.start_in_orbital);
        assert_eq!(migrated.hud_hotkey, "Ctrl+`");

        // Re-encode writes zustand string envelope with version 3
        let encoded = encode_envelope(&migrated, VER_SETTINGS).unwrap();
        let raw = encoded.as_str().expect("must serialize as JSON string");
        assert!(raw.contains(r#""version":3"#));
        assert!(raw.contains(r#""fxTier":"tactical""#));
        let (roundtrip, ver3) = decode_envelope::<SettingsState>(&encoded).unwrap();
        assert_eq!(ver3, 3);
        assert_eq!(roundtrip, migrated);

        // Explicit dark choice at v3 must NOT be overwritten on subsequent loads
        let v3_dark = Value::String(r#"{"state":{"theme":"dark"},"version":3}"#.to_string());
        let (s3, v3) = decode_envelope::<SettingsState>(&v3_dark).unwrap();
        let (migrated_dark, changed_dark) = s3.migrate(v3);
        assert!(!changed_dark);
        assert_eq!(migrated_dark.theme, "dark");
    }

    #[test]
    fn groups_bigint_mask_accepts_all_vintages_and_writes_bigint_tag() {
        // Test 64-bit mask exceeding 2^53 (e.g. CCD1 on a 64-thread CPU) plus legacy number & string
        let high_mask: u64 = 0xFFFF_FFFF_0000_0000;
        let payload = format!(
            r#"{{"state":{{"groups":[
                {{"id":"g1","name":"CCD1","hue":182,"mask":{{"$bigint":"{high_mask}"}},"priority":128,"patterns":["dcs.exe"]}},
                {{"id":"g2","name":"LegacyNum","hue":182,"mask":65535,"priority":32,"patterns":["obs64.exe"]}},
                {{"id":"g3","name":"LegacyStr","hue":55,"mask":"255","priority":32,"patterns":[]}}
            ],"selectedId":"g1","seeded":true}},"version":1}}"#
        );
        let (g, ver) = decode_envelope::<GroupsState>(&Value::String(payload)).unwrap();
        assert_eq!(ver, 1);
        assert_eq!(g.groups[0].mask, high_mask);
        assert_eq!(g.groups[1].mask, 65535);
        assert_eq!(g.groups[2].mask, 255);

        // v1 -> v2 migration resolves colliding hue 182 on g2
        let (migrated, changed) = g.migrate(ver);
        assert!(changed);
        assert_eq!(migrated.groups[0].hue, 182.0);
        assert!(
            hue_distance(migrated.groups[0].hue, migrated.groups[1].hue) >= 12.0,
            "colliding hue should be shifted"
        );

        // Serialized form MUST use `{"$bigint":"<dec>"}` for zustand rollback safety
        let encoded = encode_envelope(&migrated, VER_GROUPS).unwrap();
        let s = encoded.as_str().unwrap();
        assert!(s.contains(&format!(r#"{{"$bigint":"{high_mask}"}}"#)));
        assert!(s.contains(r#"{{"$bigint":"65535"}}"#) || s.contains(r#"{"$bigint":"65535"}"#));
        assert!(s.contains(r#""version":3"#));

        let (rt, rt_ver) = decode_envelope::<GroupsState>(&encoded).unwrap();
        assert_eq!(rt_ver, 3);
        assert_eq!(rt, migrated);
    }

    #[test]
    fn osd_v3_migrates_d2d2d2_to_dark_key_and_preserves_custom_bg() {
        let v3_default = Value::String(
            r##"{"state":{"enabled":true,"tbBg":"#D2D2D2","tbEnabled":true},"version":3}"##
                .to_string(),
        );
        let (o, ver) = decode_envelope::<OsdConfig>(&v3_default).unwrap();
        let (migrated, changed) = o.migrate(ver);
        assert!(changed);
        assert_eq!(migrated.tb_bg, "#0B0F16");
        assert!(migrated.enabled);
        assert!(migrated.tb_enabled);

        let v3_custom = Value::String(
            r##"{"state":{"enabled":false,"tbBg":"#112233"},"version":3}"##.to_string(),
        );
        let (o2, ver2) = decode_envelope::<OsdConfig>(&v3_custom).unwrap();
        let (migrated2, _) = o2.migrate(ver2);
        assert_eq!(migrated2.tb_bg, "#112233");
    }

    #[test]
    fn resolve_osd_respects_whitelist_blacklist_and_desktop_mode() {
        let mut global = OsdConfig {
            enabled: true,
            desktop_mode: false,
            ..Default::default()
        };
        let targets = vec![
            OsdTarget {
                name: "forced.exe".into(),
                list: ListKind::White,
                config: Some(OsdConfigPatch {
                    position: Some(OsdPosition::Br),
                    ..Default::default()
                }),
            },
            OsdTarget {
                name: "blocked.exe".into(),
                list: ListKind::Black,
                config: None,
            },
        ];

        // Whitelisted non-game still shows with its override
        let w = resolve_osd(&global, &targets, Some("FORCED.EXE"), false).unwrap();
        assert_eq!(w.position, OsdPosition::Br);

        // Blacklisted game hidden when desktopMode is off
        assert!(resolve_osd(&global, &targets, Some("blocked.exe"), true).is_none());

        // Blacklisted game STILL shows desktop OSD when desktopMode is on
        global.desktop_mode = true;
        assert!(resolve_osd(&global, &targets, Some("blocked.exe"), true).is_some());
    }

    #[test]
    fn layout_flags_and_palette_match_ipc_contract() {
        use corepilot_osd_ipc::{row, show};
        let metrics: Vec<String> = ["fps", "fps.low1", "cpu.temp", "gpu.vramPct", "net.down"]
            .into_iter()
            .map(String::from)
            .collect();
        let flags = layout_flags_from_metrics(&metrics);
        assert_eq!(
            flags,
            show::FPS | show::FRAMETIME | show::CPU | show::VRAM | show::NET
        );
        let pal = osd_row_colors_rgba("endfield");
        assert_eq!(pal.len(), row::COUNT);
        assert_eq!(pal[row::FPS], 0xFEEF_00FF);
        assert_eq!(pal[row::GPU], 0x00E5_FFFF);
    }

    #[test]
    fn settings_automation_roundtrip_and_partial_backfill() {
        // Exact origin/main store.ts JSON shape for `automation`
        let raw = Value::String(
            r#"{"state":{"theme":"dark","automation":[{"id":"trim_ws","task":"trim_ws","enabled":true,"everySecs":600,"cond":false,"freeMb":1024,"standbyMb":0,"skipInGame":true}]},"version":3}"#
                .to_string(),
        );
        let (s, ver) = decode_envelope::<SettingsState>(&raw).unwrap();
        assert_eq!(ver, 3);
        assert_eq!(s.automation.len(), 1);
        assert!(s.automation[0].enabled);
        assert_eq!(s.automation[0].every_secs, 600);

        let (migrated, changed) = s.migrate(ver);
        assert!(changed);
        assert_eq!(migrated.automation.len(), 5);
        // Preserves user's enabled trim_ws config
        let trim = migrated
            .automation
            .iter()
            .find(|j| j.task == "trim_ws")
            .unwrap();
        assert!(trim.enabled);
        assert_eq!(trim.every_secs, 600);
        // Backfills purge_standby with ISLC defaults
        let standby = migrated
            .automation
            .iter()
            .find(|j| j.task == "purge_standby")
            .unwrap();
        assert!(!standby.enabled);
        assert!(standby.cond);
        assert_eq!(standby.free_mb, 1024);
        assert_eq!(standby.standby_mb, 1024);

        let encoded = encode_envelope(&migrated, VER_SETTINGS).unwrap();
        let (rt, _) = decode_envelope::<SettingsState>(&encoded).unwrap();
        assert_eq!(rt.automation, migrated.automation);
    }

    #[test]
    fn cp_settings_and_cp_profiles_hydrate_primary_and_preserve_unknown_keys() {
        let mut bundle = StoreBundle::default();
        let cp_settings: serde_json::Map<String, Value> = serde_json::from_str(
            r#"{
                "lang": "zh",
                "style": "midnight",
                "procCols": ["pid", "cpu", "gpu"],
                "widgets": [{"id": "w1", "type": "cpu", "size": "m"}],
                "gpuMode": "auto",
                "glass": true,
                "amdTuning": true,
                "automation": [
                    {"id":"purge_standby","task":"purge_standby","enabled":true,"everySecs":1800,"cond":true,"freeMb":8192,"standbyMb":10240,"skipInGame":true},
                    {"id":"trim_ws","task":"trim_ws","enabled":true,"everySecs":600,"cond":false,"freeMb":1024,"standbyMb":0,"skipInGame":true}
                ]
            }"#,
        )
        .unwrap();
        bundle.apply_cp_settings_map(cp_settings);

        assert!(bundle.ui.amd_tuning_unlocked);
        assert_eq!(bundle.settings.automation.len(), 5);
        let ps = bundle
            .settings
            .automation
            .iter()
            .find(|j| j.task == "purge_standby")
            .unwrap();
        assert!(ps.enabled && ps.cond && ps.free_mb == 8192 && ps.standby_mb == 10240);
        let tw = bundle
            .settings
            .automation
            .iter()
            .find(|j| j.task == "trim_ws")
            .unwrap();
        assert!(tw.enabled && tw.every_secs == 600);
        assert!(bundle
            .cp_settings_base
            .as_ref()
            .unwrap()
            .contains_key("procCols"));

        let cp_profiles: serde_json::Map<String, Value> = serde_json::from_str(
            r#"{
                "optimizeOnStartup": true,
                "presetCurves": {"preset-silent": [{"tempC": 40.0, "duty": 25.0}]},
                "tweaks": {
                    "mmcss_gaming": "snap1",
                    "game_mode_on": "snap2"
                },
                "groups": [
                    {"id":"g1","name":"Game","hue":182,"mask":"65535","priority":128,"patterns":["dcs.exe"]}
                ],
                "gpu": {"oc": {"powerLimitW": 600, "coreOffsetMhz": 120}, "onStartup": true}
            }"#,
        )
        .unwrap();
        bundle.apply_cp_profiles_map(cp_profiles);

        assert!(bundle.ui.optimize_on_startup);
        assert_eq!(bundle.tweaks.applied.get("mmcss_gaming"), Some(&true));
        assert_eq!(bundle.tweaks.applied.get("game_mode_on"), Some(&true));
        assert_eq!(
            bundle.tweaks.snapshots.get("game_mode_on").map(String::as_str),
            Some("snap2")
        );
        assert_eq!(bundle.groups.groups.len(), 1);
        assert_eq!(bundle.groups.groups[0].mask, 65535);
        assert!(bundle.gpu_profiles.apply_on_startup);
        assert_eq!(
            bundle.gpu_profiles.profiles[0].settings.core_offset_mhz,
            Some(120)
        );
        assert!(bundle
            .cp_profiles_base
            .as_ref()
            .unwrap()
            .contains_key("presetCurves"));
    }
}
