//! **Crash-safe replacement for `tauri-plugin-store` IO** on the one shared
//! zustand persistence file (`corepilot.store.json`).
//!
//! Why the plugin had to go: its `save()` is a plain `fs::write` —
//! truncate-then-write, NOT atomic — and the frontend saves on every store
//! change. This machine hard-resets at random (Kernel-Power 41); a reset
//! landing mid-write truncates the JSON, the next launch fails to parse it,
//! every zustand store silently falls back to defaults, and the first
//! auto-save overwrites the file — i.e. the recurring "all my profiles/groups
//! vanished" total-wipe. Same failure class as the historical hand-edit wipe.
//!
//! This module keeps the exact same file, path and format (a flat JSON object
//! keyed by zustand persist name → JSON-string value) so existing data loads
//! unchanged, and fixes the IO:
//!
//! * **Atomic writes** — serialize to `corepilot.store.json.tmp`, fsync, then
//!   rename over the live file (`MoveFileEx(REPLACE_EXISTING)` on Windows).
//!   Power loss leaves either the old or the new file, never a truncated one.
//! * **Quarantine, never overwrite, on corruption** — if the live file exists
//!   but doesn't parse, it is renamed to `corepilot.store.corrupt-<epoch>.json`
//!   (kept as evidence / manual recovery) instead of being clobbered.
//! * **Rolling last-known-good backup + auto-restore** — after every
//!   successful non-empty load the state is copied to
//!   `corepilot.store.json.bak`; when the live file is corrupt or missing, the
//!   backup is restored automatically. Worst-case loss is one run's changes,
//!   not everything.
//!
//! The frontend talks to this via three tiny commands (`persist_get` /
//! `persist_set` / `persist_delete`) wired into `src/lib/persist.ts`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use once_cell::sync::OnceCell;
use serde_json::{Map, Value};

/// The shared store file name — identical to the old `LazyStore` path so all
/// existing user data is picked up as-is.
const FILE: &str = "corepilot.store.json";

/// In-memory state: resolved file path + the parsed key→value map. Loaded once
/// (with recovery) on first command, then kept authoritative for the process
/// lifetime — every mutation updates the authoritative map immediately and a
/// coalescing writer persists it atomically shortly afterward.
struct WriteSignal {
    /// `(wake, shutdown)`
    state: Mutex<(bool, bool)>,
    cv: Condvar,
}

struct Persist {
    path: PathBuf,
    map: Map<String, Value>,
    dirty: bool,
    signal: Arc<WriteSignal>,
}

static STATE: OnceCell<Mutex<Persist>> = OnceCell::new();
/// Serializes disk writes (`write_atomic`) independently of `STATE` so UI callers
/// invoking `persist_set_blocking` / `persist_get_blocking` NEVER block behind
/// an NTFS `fsync` (0 ms UI stall).
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Serialize `map` and atomically replace `path` with it: write + fsync a
/// sibling `.tmp`, then rename over the target. Rename on the same volume is
/// atomic on NTFS, so a crash/power-cut leaves the previous file intact.
pub(crate) fn write_atomic_bytes(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?; // data on disk BEFORE the rename makes it live
    }
    fs::rename(&tmp, path)
}

fn write_atomic(path: &PathBuf, map: &Map<String, Value>) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&Value::Object(map.clone()))?;
    write_atomic_bytes(path, &bytes)
}

/// Parse `path` as the flat store object. `None` when missing, unreadable, or
/// not a JSON object (empty/truncated files land here).
fn read_map(path: &PathBuf) -> Option<Map<String, Value>> {
    let bytes = fs::read(path).ok()?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// Load the store with corruption recovery (see module docs): live file →
/// else quarantine it and restore the backup → else start empty. On any
/// successful **non-empty** load the backup is refreshed; an empty live map is
/// never allowed to clobber a non-empty backup (that is exactly the post-wipe
/// signature this module exists to prevent).
fn load(path: PathBuf) -> Persist {
    let bak = path.with_extension("json.bak");
    let live = read_map(&path);

    if live.is_none() && path.exists() {
        // Present but unparseable — a truncated/corrupt file. Keep it for
        // forensics under a timestamped name; never write over it.
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let quarantine = path.with_file_name(format!("corepilot.store.corrupt-{ts}.json"));
        match fs::rename(&path, &quarantine) {
            Ok(()) => tracing::error!(
                "persist: {FILE} is corrupt — quarantined to {:?}, attempting backup restore",
                quarantine.file_name().unwrap_or_default()
            ),
            Err(e) => tracing::error!("persist: {FILE} is corrupt and quarantine failed: {e}"),
        }
    }

    let map = match live {
        Some(m) => m,
        None => match read_map(&bak) {
            Some(m) => {
                tracing::warn!("persist: restored {} keys from backup", m.len());
                let _ = write_atomic(&path, &m);
                m
            }
            None => Map::new(), // genuinely fresh install (or both files lost)
        },
    };

    let signal = Arc::new(WriteSignal {
        state: Mutex::new((false, false)),
        cv: Condvar::new(),
    });
    if !map.is_empty() {
        // Backup refresh is deliberately detached: first paint only needs the live file
        // parsed; fsyncing the evidence copy here caused avoidable startup stalls.
        //
        // The handle is kept (not dropped on the floor) purely so tests can join it.
        // Detaching it there made `corrupt_live_restores_backup` racy: the test writes
        // a store, loads it, then truncates the live file and expects the SECOND load
        // to restore from the backup — but whether that backup exists yet depended on
        // an unsynchronised thread, so the test passed alone and failed under full-suite
        // scheduling. A flaky test in the one module whose entire job is not losing the
        // user's data is worse than no test: it teaches you to ignore a red run.
        let backup = bak.clone();
        let snapshot = map.clone();
        let handle = std::thread::spawn(move || {
            if let Err(e) = write_atomic(&backup, &snapshot) {
                tracing::warn!("persist: backup refresh failed: {e}");
            }
        });
        #[cfg(test)]
        let _ = handle.join();
        #[cfg(not(test))]
        drop(handle);
    }
    Persist {
        path,
        map,
        dirty: false,
        signal,
    }
}

/// Resolve (and on first use, load) the shared state.
fn state() -> &'static Mutex<Persist> {
    STATE.get_or_init(|| {
        let dir = crate::win_util::app_data_dir();
        let persist = load(dir.join(FILE));
        let signal = persist.signal.clone();
        std::thread::Builder::new()
            .name("corepilot-persist".into())
            .spawn(move || writer_loop(signal))
            .expect("persist writer thread");
        Mutex::new(persist)
    })
}

fn writer_loop(signal: Arc<WriteSignal>) {
    loop {
        let mut guard = signal.state.lock().expect("persist signal poisoned");
        while !guard.0 && !guard.1 && !crate::SHUTTING_DOWN.load(Ordering::Acquire) {
            guard = signal.cv.wait(guard).expect("persist signal poisoned");
        }
        let exiting = guard.1 || crate::SHUTTING_DOWN.load(Ordering::Acquire);
        guard.0 = false;

        if !exiting {
            // Reset the quiet-period deadline whenever another set arrives; otherwise a
            // slider drag still emits one fsync per condvar wake instead of one latest-wins write.
            let mut deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
            loop {
                if guard.1 || crate::SHUTTING_DOWN.load(Ordering::Acquire) {
                    break;
                }
                let now = std::time::Instant::now();
                if now >= deadline {
                    break;
                }
                let (next, timeout) = signal
                    .cv
                    .wait_timeout(guard, deadline - now)
                    .expect("persist signal poisoned");
                guard = next;
                if timeout.timed_out() {
                    break;
                }
                if guard.0 {
                    guard.0 = false;
                    deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
                }
            }
        }
        let should_exit = guard.1 || crate::SHUTTING_DOWN.load(Ordering::Acquire);
        drop(guard);

        if let Some(mutex) = STATE.get() {
            if let Err(e) = flush_off_lock(mutex) {
                tracing::error!("persist: deferred write failed: {e}");
            }
        }
        if should_exit {
            break;
        }
    }
}

fn mark_dirty(st: &mut Persist) {
    st.dirty = true;
    if let Ok(mut guard) = st.signal.state.lock() {
        guard.0 = true;
        st.signal.cv.notify_one();
    }
}

fn set_value(st: &mut Persist, name: String, value: Value) -> bool {
    if st.map.get(&name) == Some(&value) {
        return false;
    }
    st.map.insert(name, value);
    mark_dirty(st);
    true
}

/// Snapshot `(path, map)` under a brief `STATE` lock, clear `dirty`, release
/// `STATE`, and execute `write_atomic` (serialize + fsync + rename) under
/// `WRITE_LOCK` only so foreground callers NEVER stall behind disk IO.
fn flush_off_lock(mutex: &Mutex<Persist>) -> std::io::Result<()> {
    let _write_guard = WRITE_LOCK.lock().expect("persist write lock poisoned");
    let snapshot = {
        let mut st = mutex.lock().expect("persist state poisoned");
        if !st.dirty {
            return Ok(());
        }
        st.dirty = false;
        (st.path.clone(), st.map.clone())
    };
    let result = write_atomic(&snapshot.0, &snapshot.1);
    if result.is_err() {
        if let Ok(mut st) = mutex.lock() {
            st.dirty = true;
        }
    }
    result
}

pub fn flush() {
    if let Some(mutex) = STATE.get() {
        if let Err(e) = flush_off_lock(mutex) {
            tracing::error!("persist: flush failed: {e}");
        }
        // Wake the coalescing writer if we are shutting down so the thread exits cleanly.
        if crate::SHUTTING_DOWN.load(Ordering::Acquire) {
            if let Ok(st) = mutex.lock() {
                if let Ok(mut guard) = st.signal.state.lock() {
                    guard.1 = true;
                    st.signal.cv.notify_one();
                }
            }
        }
    }
}

/// Signal the background `corepilot-persist` writer thread to flush any pending
/// changes and exit cleanly during process shutdown.
pub fn shutdown() {
    if let Some(mutex) = STATE.get() {
        if let Ok(st) = mutex.lock() {
            if let Ok(mut guard) = st.signal.state.lock() {
                guard.1 = true;
                st.signal.cv.notify_one();
            }
        }
        if let Err(e) = flush_off_lock(mutex) {
            tracing::error!("persist: shutdown flush failed: {e}");
        }
    }
}

/// Synchronous read of one persisted value (for background init/store load).
pub fn persist_get_blocking(name: &str) -> Option<Value> {
    state().lock().ok()?.map.get(name).cloned()
}

/// Synchronous set of one persisted value (coalesced 200ms atomic writer;
/// never blocks behind NTFS `fsync`).
pub fn persist_set_blocking(name: String, value: Value) -> Result<(), String> {
    let mut st = state().lock().map_err(|e| e.to_string())?;
    set_value(&mut st, name, value);
    Ok(())
}

/// Synchronous delete of one persisted key + immediate off-lock atomic flush.
pub fn persist_delete_blocking(name: &str) -> Result<(), String> {
    {
        let mut st = state().lock().map_err(|e| e.to_string())?;
        if st.map.remove(name).is_some() {
            mark_dirty(&mut st);
        }
    }
    flush_off_lock(state()).map_err(|e| e.to_string())
}

/// Read one persisted value (the JSON-string zustand wrote), `None` if absent.
pub async fn persist_get(name: String) -> Option<Value> {
    crate::win_util::run_blocking_default("persist_get", move || persist_get_blocking(&name)).await
}

/// Set one value and schedule an atomic rewrite of the store file.
pub async fn persist_set(name: String, value: Value) -> Result<(), String> {
    crate::win_util::run_blocking_err("persist_set", move || persist_set_blocking(name, value))
        .await
}

/// Delete one key and atomically rewrite the file.
pub async fn persist_delete(name: String) -> Result<(), String> {
    crate::win_util::run_blocking_err("persist_delete", move || persist_delete_blocking(&name))
        .await
}

// ---------------------------------------------------------------------------
// Per-session perf-sample files
// ---------------------------------------------------------------------------

/// Directory (under the app data dir) holding one JSON file per session.
const PERF_DIR: &str = "perf-sessions";

fn perf_dir() -> PathBuf {
    crate::win_util::app_data_dir().join(PERF_DIR)
}

/// Session ids come from UUID v4 and are used verbatim as a PATH COMPONENT,
/// so they are validated against `^[0-9a-f-]{36}$` **before** anything touches
/// the filesystem. This rejects `..`, separators, drive letters, ADS colons and
/// every other traversal shape by construction.
pub fn valid_session_id(id: &str) -> bool {
    id.len() == 36
        && id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
}

fn session_path(id: &str) -> PathBuf {
    perf_dir().join(format!("{id}.json"))
}

pub fn perf_session_save_blocking(id: &str, json: &str) -> Result<(), String> {
    if !valid_session_id(id) {
        return Err(format!("invalid session id: {id}"));
    }
    write_atomic_bytes(&session_path(id), json.as_bytes()).map_err(|e| e.to_string())
}

pub fn perf_session_load_blocking(id: &str) -> Option<String> {
    if !valid_session_id(id) {
        return None;
    }
    fs::read_to_string(session_path(id)).ok()
}

pub fn perf_session_delete_blocking(id: &str) -> Result<(), String> {
    if !valid_session_id(id) {
        return Err(format!("invalid session id: {id}"));
    }
    match fs::remove_file(session_path(id)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn perf_session_delete_all_blocking() -> Result<(), String> {
    match fs::remove_dir_all(perf_dir()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub fn perf_session_ids_blocking() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(perf_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".json") {
                if valid_session_id(id) && !is_recent(&entry) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

/// Return ALL valid session IDs currently stored under `perf-sessions/`,
/// including recently recorded files (unlike `perf_session_ids_blocking` which
/// skips `< 1h` files). Used to import `origin/main` self-contained sessions.
pub fn perf_session_all_ids_blocking() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(perf_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".json") {
                if valid_session_id(id) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

/// Write one session's sample array atomically on the blocking pool.
pub async fn perf_session_save(id: String, json: String) -> Result<(), String> {
    crate::win_util::run_blocking_err("perf_session_save", move || {
        perf_session_save_blocking(&id, &json)
    })
    .await
}

/// Read one session's sample array back as raw JSON, `None` when missing/unreadable.
pub async fn perf_session_load(id: String) -> Option<String> {
    crate::win_util::run_blocking_default("perf_session_load", move || {
        perf_session_load_blocking(&id)
    })
    .await
}

/// Delete one session's sample file (missing is success).
pub async fn perf_session_delete(id: String) -> Result<(), String> {
    crate::win_util::run_blocking_err("perf_session_delete", move || {
        perf_session_delete_blocking(&id)
    })
    .await
}

/// Drop every sample file (history "清空"). Missing directory is success.
pub async fn perf_session_delete_all() -> Result<(), String> {
    crate::win_util::run_blocking_err("perf_session_delete_all", perf_session_delete_all_blocking)
        .await
}

/// Ids of every non-recent sample file on disk, for the orphan sweep.
pub async fn perf_session_ids() -> Vec<String> {
    crate::win_util::run_blocking_default("perf_session_ids", perf_session_ids_blocking).await
}

/// Grace period before a sample file may be reported to the orphan sweep.
///
/// The ONLY consumer of [`perf_session_ids`] is the frontend's orphan sweep, and
/// a file is legitimately row-less for a while: the recorder writes samples
/// first and adds the history row after, precisely so a crash leaves a harmless
/// orphan instead of a row that charts nothing. Anything younger than this is
/// therefore assumed to be mid-handoff rather than abandoned. This is the one
/// check that makes every orphan-deletion race safe, including races with a
/// future second writer that no in-process bookkeeping could see.
///
/// Orphans are tiny and rare; leaving one on disk for an hour costs nothing,
/// deleting a live one costs the user a run.
const PERF_SWEEP_GRACE: Duration = Duration::from_secs(60 * 60);

fn is_recent(entry: &fs::DirEntry) -> bool {
    // Unreadable mtime, or a file stamped in the future (clock step, so
    // `elapsed` errors): treat it as recent. Failing toward "keep the file" is
    // the whole point of this check.
    let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
        return true;
    };
    modified
        .elapsed()
        .map(|age| age < PERF_SWEEP_GRACE)
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Session ids are path components: only a lowercase-hex/dash 36-char
    /// `crypto.randomUUID()` shape may reach the filesystem.
    #[test]
    fn session_ids_reject_path_traversal() {
        assert!(valid_session_id("0189f3a1-2b4c-4d5e-8f90-1a2b3c4d5e6f"));
        assert!(!valid_session_id("../../corepilot.store.json"));
        assert!(!valid_session_id("0189F3A1-2B4C-4D5E-8F90-1A2B3C4D5E6F")); // uppercase
        assert!(!valid_session_id("0189f3a1-2b4c-4d5e-8f90-1a2b3c4d5e6")); // 35 chars
        assert!(!valid_session_id("0189f3a1-2b4c-4d5e-8f90-1a2b3c4d5e6fg")); // 37 chars
        assert!(!valid_session_id("0189f3a1/2b4c/4d5e/8f90/1a2b3c4d5e6f"));
        assert!(!valid_session_id(r"..\..\..\windows\system32\evil.js"));
        assert!(!valid_session_id(""));
    }

    /// End-to-end recovery check: corrupt live file is quarantined and the
    /// backup restored; a valid live file wins and refreshes the backup.
    #[test]
    fn persist_set_skips_identical_values() {
        let signal = Arc::new(WriteSignal {
            state: Mutex::new((false, false)),
            cv: Condvar::new(),
        });
        let mut st = Persist {
            path: PathBuf::from("unused"),
            map: Map::new(),
            dirty: false,
            signal,
        };
        st.map
            .insert("settings".into(), Value::String("same".into()));

        assert!(!set_value(
            &mut st,
            "settings".into(),
            Value::String("same".into())
        ));
        assert!(
            !st.dirty,
            "identical zustand writes must not wake the disk writer"
        );
    }

    #[test]
    fn flush_writes_dirty_map_immediately() {
        let dir = std::env::temp_dir().join(format!("cp-persist-flush-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let signal = Arc::new(WriteSignal {
            state: Mutex::new((false, false)),
            cv: Condvar::new(),
        });
        let st_mutex = Mutex::new(Persist {
            path: path.clone(),
            map: Map::new(),
            dirty: false,
            signal,
        });
        {
            let mut st = st_mutex.lock().unwrap();
            assert!(set_value(
                &mut st,
                "settings".into(),
                Value::String("new".into())
            ));
        }
        flush_off_lock(&st_mutex).unwrap();
        assert!(!st_mutex.lock().unwrap().dirty);
        assert_eq!(
            read_map(&path).unwrap()["settings"],
            Value::String("new".into())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_live_restores_backup() {
        let dir = std::env::temp_dir().join(format!("cp-persist-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let bak = path.with_extension("json.bak");

        // Seed a valid store via the atomic writer, which also lets `load`
        // refresh the backup.
        let mut m = Map::new();
        m.insert(
            "corepilot-settings".into(),
            Value::String("{\"a\":1}".into()),
        );
        write_atomic(&path, &m).unwrap();
        let p = load(path.clone());
        assert_eq!(p.map.len(), 1);
        for _ in 0..50 {
            if bak.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(bak.exists(), "backup refreshed on good load");

        // Truncate the live file the way a hard reset would.
        fs::write(&path, "{\"corepilot-set").unwrap();
        let p = load(path.clone());
        assert_eq!(
            p.map.get("corepilot-settings"),
            Some(&Value::String("{\"a\":1}".into())),
            "restored from backup"
        );
        assert!(
            fs::read_dir(&dir).unwrap().flatten().any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with("corepilot.store.corrupt-")),
            "corrupt file quarantined"
        );
        // Live file rewritten valid.
        assert!(read_map(&path).is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
