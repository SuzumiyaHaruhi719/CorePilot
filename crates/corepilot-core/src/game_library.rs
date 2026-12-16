//! Installed-game library discovery (Steam / Epic / GOG).
//!
//! This is the "authoritative" half of game detection — the same approach NVIDIA
//! GeForce Experience / AMD Adrenalin / Discord use: rather than guess from a
//! runtime heuristic, enumerate what the storefronts have actually installed and
//! treat any foreground process whose EXE lives under a known game-install root as
//! a game (even at a menu / 0 FPS). The FPS + fullscreen heuristic in `fps.rs` is
//! then only the *fallback* for titles we don't recognise here.
//!
//! Discovery is filesystem-first (Steam library VDF + Epic manifests) and reads
//! the Windows Registry directly via native Win32 APIs (Steam path fallback +
//! GOG) — zero child `reg.exe` spawns. Results are cached and refreshed at most
//! every 30 minutes.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use serde::Serialize;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};

/// One installed game: a display name, its install directory (lowercased, no
/// trailing separator — what we prefix-match foreground EXE paths against), and
/// which storefront it came from.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameEntry {
    pub name: String,
    pub path: String,
    pub source: String,
}

struct Cache {
    at: Option<Instant>,
    games: Vec<GameEntry>,
    /// A rescan is running; others keep using the previous list meanwhile.
    scanning: bool,
}

static CACHE: Lazy<Mutex<Cache>> = Lazy::new(|| {
    Mutex::new(Cache {
        at: None,
        games: Vec::new(),
        scanning: false,
    })
});

/// Re-scan the storefronts at most this often (the install set rarely changes).
const REFRESH: Duration = Duration::from_secs(1800);

/// Number of games currently in the in-memory cache (does not trigger a scan).
pub fn cached_count() -> usize {
    CACHE.lock().ok().map(|c| c.games.len()).unwrap_or(0)
}

/// (Re)build the cache if it's missing or older than [`REFRESH`]. Scans OUTSIDE
/// the lock so a slow disk/registry walk never stalls the OSD poll. Single
/// flight once a list exists: every caller that hit the expiry used to run its
/// own full scan (`reg.exe` + manifest walks) — the recorder at 5 Hz plus the
/// OSD at 1 Hz, 24/7. Only the very first scan may run concurrently, so no
/// caller ever sees an empty library just because another is scanning.
///
/// When `skip_if_gaming` is true and a cached list already exists, periodic
/// 5-minute rescans are deferred while a game session is active so `reg.exe` /
/// disk walks never interrupt gameplay.
fn ensure_fresh_inner(skip_if_gaming: bool) {
    let claimed = match CACHE.lock() {
        Ok(mut c) => {
            let stale = c.at.map(|t| t.elapsed() > REFRESH).unwrap_or(true);
            if !stale || (c.scanning && c.at.is_some()) {
                return;
            }
            if skip_if_gaming
                && c.at.is_some()
                && crate::perf_recorder::active_session_count() > 0
            {
                return;
            }
            c.scanning = true;
            true
        }
        Err(_) => false,
    };
    if !claimed {
        return;
    }
    // Clears `scanning` even if a scan panics (callers catch_unwind), so the
    // library can't freeze at a stale list.
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            if let Ok(mut c) = CACHE.lock() {
                c.scanning = false;
            }
        }
    }
    let _release = Release;
    let mut games = scan_steam();
    games.extend(scan_epic());
    games.extend(scan_gog());
    if let Ok(mut c) = CACHE.lock() {
        c.games = games;
        c.at = Some(Instant::now());
    }
}

fn ensure_fresh() {
    ensure_fresh_inner(true);
}

/// True when `exe_path_lower` (a lowercased full EXE path) lives under any known
/// installed game's directory. This is the authoritative "is a game" signal.
pub fn is_game_path(exe_path_lower: &str) -> bool {
    // Fast path: if the existing cache already matches this exe, avoid triggering
    // a periodic 5-min storefront rescan during active gameplay!
    if let Ok(c) = CACHE.lock() {
        if c.at.is_some() && c.games.iter().any(|g| under(exe_path_lower, &g.path)) {
            return true;
        }
    }
    ensure_fresh_inner(true);
    CACHE
        .lock()
        .ok()
        .map(|c| c.games.iter().any(|g| under(exe_path_lower, &g.path)))
        .unwrap_or(false)
}

/// The discovered installed games (for the Games/OSD settings list).
/// Empty when nothing is found or no storefront is installed.
pub async fn game_library_list() -> Vec<GameEntry> {
    crate::win_util::run_blocking_default("game_library_list", || {
        ensure_fresh_inner(false);
        CACHE
            .lock()
            .ok()
            .map(|c| c.games.clone())
            .unwrap_or_default()
    })
    .await
}

/// True if `exe` is inside the directory `root` (prefix match on a path boundary,
/// so `…\Doom` does not match `…\Doom2\…`). Both must already be lowercased.
fn under(exe: &str, root: &str) -> bool {
    let root = root.trim_end_matches('\\');
    !root.is_empty()
        && exe
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('\\'))
}

// ----------------------------------------------------------------------------
// Steam: <steam>\steamapps\libraryfolders.vdf -> library roots; each
// <root>\steamapps\*.acf -> "name" + "installdir" (game at common\<installdir>).
// ----------------------------------------------------------------------------

fn scan_steam() -> Vec<GameEntry> {
    let Some(steam) = steam_root() else {
        return Vec::new();
    };
    // The Steam root is itself a library; libraryfolders.vdf lists the others.
    let mut roots = vec![steam.clone()];
    let vdf = std::fs::read_to_string(format!("{steam}\\steamapps\\libraryfolders.vdf"))
        .unwrap_or_default();
    roots.extend(vdf_values(&vdf, "path"));
    // The main library shows up both as the Steam root and inside the VDF — dedupe
    // (case-insensitively) so its games aren't scanned/listed twice.
    let mut seen = std::collections::HashSet::new();
    roots.retain(|r| seen.insert(r.to_lowercase()));

    let mut out = Vec::new();
    for root in roots {
        let apps = format!("{root}\\steamapps");
        let Ok(entries) = std::fs::read_dir(&apps) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("acf") {
                continue;
            }
            let Ok(acf) = std::fs::read_to_string(&p) else {
                continue;
            };
            let installdir = vdf_values(&acf, "installdir").into_iter().next();
            let Some(installdir) = installdir.filter(|s| !s.is_empty()) else {
                continue;
            };
            let name = vdf_values(&acf, "name")
                .into_iter()
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| installdir.clone());
            out.push(GameEntry {
                name,
                path: format!("{apps}\\common\\{installdir}").to_lowercase(),
                source: "Steam".into(),
            });
        }
    }
    out
}

/// Locate the Steam install root: default folders first, then the registry.
fn steam_root() -> Option<String> {
    for env in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(pf) = std::env::var(env) {
            let p = format!("{pf}\\Steam");
            if std::path::Path::new(&format!("{p}\\steamapps")).exists() {
                return Some(p);
            }
        }
    }
    // Registry fallback — SteamPath is stored with forward slashes.
    if let Some(val) = reg_read_sz(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath") {
        let val = val.trim().replace('/', "\\");
        if !val.is_empty() && std::path::Path::new(&val).exists() {
            return Some(val);
        }
    }
    None
}

/// Extract every value paired with `"key"` from VDF text (Valve's key/value
/// format), un-escaping the `\\` Steam writes in paths. Minimal but sufficient
/// for the few flat keys we read ("path", "installdir", "name").
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&needle) {
        rest = &rest[i + needle.len()..];
        let Some(q1) = rest.find('"') else { break };
        let after = &rest[q1 + 1..];
        let Some(q2) = after.find('"') else { break };
        out.push(after[..q2].replace("\\\\", "\\"));
        rest = &after[q2 + 1..];
    }
    out
}

// ----------------------------------------------------------------------------
// Epic: %ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item (JSON) ->
// "InstallLocation" + "DisplayName".
// ----------------------------------------------------------------------------

fn scan_epic() -> Vec<GameEntry> {
    let Ok(pd) = std::env::var("ProgramData") else {
        return Vec::new();
    };
    let dir = format!("{pd}\\Epic\\EpicGamesLauncher\\Data\\Manifests");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("item") {
            continue;
        }
        let Ok(txt) = std::fs::read_to_string(&p) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
            continue;
        };
        let loc = v
            .get("InstallLocation")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if loc.is_empty() {
            continue;
        }
        let name = v.get("DisplayName").and_then(|x| x.as_str()).unwrap_or(loc);
        out.push(GameEntry {
            name: name.to_string(),
            path: loc.to_lowercase(),
            source: "Epic".into(),
        });
    }
    out
}

// ----------------------------------------------------------------------------
// GOG: HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<id> -> "path" + "gameName".
// Enumerated directly via Win32 Registry APIs (zero `reg.exe` child spawns).
// ----------------------------------------------------------------------------

fn scan_gog() -> Vec<GameEntry> {
    let mut out = Vec::new();
    for sub in reg_enum_subkeys(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\GOG.com\Games") {
        let key_path = format!(r"SOFTWARE\WOW6432Node\GOG.com\Games\{sub}");
        let Some(path) = reg_read_sz(HKEY_LOCAL_MACHINE, &key_path, "path") else {
            continue;
        };
        let path = path.trim();
        if path.is_empty() {
            continue;
        }
        let name = reg_read_sz(HKEY_LOCAL_MACHINE, &key_path, "gameName")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "GOG game".into());
        out.push(GameEntry {
            name,
            path: path.to_lowercase(),
            source: "GOG".into(),
        });
    }
    out
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct RegKeyGuard(HKEY);
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Read a `REG_SZ` / `REG_EXPAND_SZ` string value directly via Win32 Registry
/// APIs (no `reg.exe` child process spawn).
fn reg_read_sz(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = to_wide_nul(subkey);
    let value_w = to_wide_nul(value_name);
    let mut hkey = HKEY::default();
    let status =
        unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), Some(0), KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let _guard = RegKeyGuard(hkey);

    let mut ty = REG_VALUE_TYPE::default();
    let mut len: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS || len == 0 || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
        return None;
    }
    let words: Vec<u16> = buf[..(len as usize & !1)]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let nul = words.iter().position(|&w| w == 0).unwrap_or(words.len());
    Some(String::from_utf16_lossy(&words[..nul]))
}

/// Enumerate immediate subkey names of `root\subkey` via `RegEnumKeyExW`.
fn reg_enum_subkeys(root: HKEY, subkey: &str) -> Vec<String> {
    let subkey_w = to_wide_nul(subkey);
    let mut hkey = HKEY::default();
    let status =
        unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), Some(0), KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    let _guard = RegKeyGuard(hkey);

    let mut out = Vec::new();
    let mut name_buf = [0u16; 260];
    let mut idx: u32 = 0;
    loop {
        let mut name_len = name_buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status == ERROR_SUCCESS {
            out.push(String::from_utf16_lossy(&name_buf[..name_len as usize]));
        } else if status != ERROR_MORE_DATA {
            break;
        }
        idx += 1;
    }
    out
}

/// The name a person calls this game: the storefront's title when the exe lives
/// in a known library ("War Thunder", "HEAVEN BURNS RED"), else the exe's own
/// ProductName / FileDescription with engine boilerplate dropped ("DCS World"),
/// else a tidied exe name. Never empty.
pub fn display_name(path: Option<&str>, exe: &str) -> String {
    if let Some(p) = path.filter(|p| !p.is_empty()) {
        let lower = p.to_lowercase();
        ensure_fresh();
        let hit = CACHE.lock().ok().and_then(|c| {
            c.games
                .iter()
                .find(|g| under(&lower, &g.path))
                .map(|g| g.name.clone())
        });
        if let Some(name) = hit.filter(|n| !n.trim().is_empty()) {
            return name;
        }
        let pb = std::path::Path::new(p);
        for key in ["ProductName", "FileDescription"] {
            if let Some(n) =
                crate::process::exe_version_string(pb, key).and_then(|v| clean_name(&v))
            {
                return n;
            }
        }
    }
    pretty_exe(exe)
}

/// Version-resource text → a game name, or `None` when it's engine/vendor
/// boilerplate ("Unreal Engine", "UE4 Game") rather than the title.
fn clean_name(v: &str) -> Option<String> {
    let mut s = v.trim().trim_matches('\0').to_string();
    let lower = s.to_lowercase();
    const GENERIC: &[&str] = &[
        "unreal engine",
        "ue4",
        "ue5",
        "unity",
        "game",
        "launcher",
        "bootstrappackagedgame",
        "epic games",
        "microsoft® windows® operating system",
        "application",
    ];
    if s.is_empty()
        || s.chars().count() > 60
        || GENERIC.contains(&lower.as_str())
        || lower.starts_with("unreal engine")
        || lower.starts_with("ue4")
    {
        return None;
    }
    for suffix in [
        " Client",
        " (64-bit)",
        " 64-bit",
        " x64",
        " Launcher",
        " Shipping",
    ] {
        if s.ends_with(suffix) {
            s.truncate(s.len() - suffix.len());
        }
    }
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// "aces.exe" → "Aces", "Wukong-Win64-Shipping.exe" → "Wukong".
fn pretty_exe(exe: &str) -> String {
    let stem = exe.trim();
    let stem = stem
        .strip_suffix(".exe")
        .or_else(|| stem.strip_suffix(".EXE"))
        .unwrap_or(stem);
    let lower = stem.to_lowercase();
    let mut cut = stem.len();
    for tail in [
        "-win64-shipping",
        "-wingdk-shipping",
        "_dx12",
        "_dx11",
        "-dx12",
        "-dx11",
        "_x64",
        "64",
    ] {
        if lower.ends_with(tail) && lower.len() > tail.len() + 2 {
            cut = cut.min(stem.len() - tail.len());
        }
    }
    let base = &stem[..cut];
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => exe.to_string(),
    }
}

/// Async display-name helper for a recorded game (old reports carry only the exe).
pub async fn game_display_name(exe: String, path: Option<String>) -> String {
    crate::win_util::run_blocking_default("game_display_name", move || {
        display_name(path.as_deref(), &exe)
    })
    .await
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(
            clean_name("War Thunder Client").as_deref(),
            Some("War Thunder")
        );
        assert_eq!(clean_name("DCS World").as_deref(), Some("DCS World"));
        assert_eq!(clean_name("Unreal Engine"), None);
        assert_eq!(clean_name("UE4 Game"), None);
        assert_eq!(pretty_exe("aces.exe"), "Aces");
        assert_eq!(pretty_exe("Wukong-Win64-Shipping.exe"), "Wukong");
        assert_eq!(display_name(None, "heavenburnsred.exe"), "Heavenburnsred");
    }
}
