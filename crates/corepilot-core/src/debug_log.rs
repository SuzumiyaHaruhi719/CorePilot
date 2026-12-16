//! Full-session debug logging.
//!
//! [`TeeWriter`] is installed as the tracing subscriber's writer, so every
//! formatted log line is mirrored to stderr *and* an in-memory 4 MB ring buffer
//! that keeps the 64 KB startup head and the newest tail.
//!
//! [`write_disk_log`] additionally mirrors WARN/ERROR records to a rolling
//! 1 MB file (`corepilot.warn.log`), and [`init_logging`] installs a panic hook
//! with 1 MB `crash.log` rotation and 60s repeat-panic suppression.

use crate::error::{CoreError, CoreResult};
use once_cell::sync::Lazy;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

/// Hard cap so a long-running session can't grow the in-memory log without bound.
const MAX_LOG_BYTES: usize = 4 * 1024 * 1024;
/// Startup lines kept forever (version, init, first errors).
const HEAD_KEEP: usize = 64 * 1024;
/// How much of the middle is dropped at once when the cap is hit.
const DROP_CHUNK: usize = 1024 * 1024;
const GAP_MARK: &[u8] = b"\n[... older log lines dropped (4 MB ring) ...]\n";

/// Keep post-crash evidence bounded independently of the user-data store.
const DISK_LOG_MAX_BYTES: u64 = 1024 * 1024;
const DISK_LOG_NAME: &str = "corepilot.warn.log";
const DISK_LOG_OLD_NAME: &str = "corepilot.warn.log.1";

/// Complete capture of the tracing stream since process start (bounded ring).
static LOG_BUFFER: Lazy<Mutex<Vec<u8>>> = Lazy::new(|| Mutex::new(Vec::with_capacity(256 * 1024)));

/// Location + time of the last panic written to `crash.log` (repeat suppression).
type LastPanic = (Option<String>, Instant);
static LAST_PANIC: Lazy<parking_lot::Mutex<Option<LastPanic>>> =
    Lazy::new(|| parking_lot::Mutex::new(None));

struct DiskSink {
    path: PathBuf,
    file: BufWriter<File>,
    bytes: u64,
}

struct DiskSinkState {
    sink: Option<DiskSink>,
    attempted: bool,
}

static DISK_SINK: Lazy<Mutex<DiskSinkState>> = Lazy::new(|| {
    Mutex::new(DiskSinkState {
        sink: None,
        attempted: false,
    })
});

fn is_warn_or_error(buf: &[u8]) -> bool {
    buf.windows(6).any(|w| w == b" WARN ") || buf.windows(7).any(|w| w == b" ERROR ")
}

fn disk_sink_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|appdata| {
        PathBuf::from(appdata)
            .join("com.corepilot.app")
            .join("logs")
    })
}

fn rotate_disk_sink(sink: &mut DiskSink) -> std::io::Result<()> {
    sink.file.flush()?;
    let old_path = sink.path.with_file_name(DISK_LOG_OLD_NAME);
    let _ = std::fs::remove_file(&old_path);
    std::fs::rename(&sink.path, &old_path)?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&sink.path)?;
    sink.file = BufWriter::new(file);
    sink.bytes = 0;
    Ok(())
}

fn open_disk_sink() -> Option<DiskSink> {
    let dir = disk_sink_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(DISK_LOG_NAME);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    let mut sink = DiskSink {
        bytes: file.metadata().ok()?.len(),
        path,
        file: BufWriter::new(file),
    };
    if sink.bytes >= DISK_LOG_MAX_BYTES {
        rotate_disk_sink(&mut sink).ok()?;
    }
    Some(sink)
}

fn write_disk_log(buf: &[u8]) {
    if !is_warn_or_error(buf) {
        return;
    }
    let Ok(mut state) = DISK_SINK.lock() else {
        return;
    };
    if state.sink.is_none() && !state.attempted {
        state.attempted = true;
        state.sink = open_disk_sink();
    }
    let Some(sink) = state.sink.as_mut() else {
        return;
    };
    if sink.bytes + buf.len() as u64 > DISK_LOG_MAX_BYTES && rotate_disk_sink(sink).is_err() {
        return;
    }
    if sink.file.write_all(buf).is_ok() {
        sink.bytes += buf.len() as u64;
        let _ = sink.file.flush();
    }
}

/// Append to the bounded ring buffer: keep the startup head and the newest tail.
fn push_ring(b: &mut Vec<u8>, buf: &[u8]) {
    if b.len() + buf.len() > MAX_LOG_BYTES && b.len() > HEAD_KEEP {
        let head_end = b[..HEAD_KEEP]
            .iter()
            .rposition(|&c| c == b'\n')
            .map_or(HEAD_KEEP, |i| i + 1);
        let want = (b.len() + buf.len() - MAX_LOG_BYTES).max(DROP_CHUNK);
        let mut cut = (head_end + want).min(b.len());
        if let Some(nl) = b[cut..].iter().position(|&c| c == b'\n') {
            cut += nl + 1;
        }
        b.splice(head_end..cut, GAP_MARK.iter().copied());
    }
    b.extend_from_slice(buf);
}

/// Tracing writer that tees output to stderr and the in-memory [`LOG_BUFFER`].
pub struct TeeWriter;

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        write_disk_log(buf);
        if let Ok(mut b) = LOG_BUFFER.lock() {
            push_ring(&mut b, buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

fn log_snapshot() -> String {
    LOG_BUFFER
        .lock()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn system_info(folder: &str) -> String {
    format!(
        "CorePilot {ver}\n\
         target: {os} {arch}\n\
         export folder: {folder}\n\
         \n\
         corepilot.log contains the session log ring buffer (64 KB startup head +\n\
         most recent events up to 4 MB, plus every warning, error and panic).\n\
         Attach the whole folder when reporting an issue.\n",
        ver = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
    )
}

/// Initialize process-wide tracing (`TeeWriter` → stderr + 4 MB RAM ring +
/// rolling `corepilot.warn.log`) and install the bounded `crash.log` panic
/// hook. Idempotent — safe to call once at startup.
pub fn init_logging() {
    // Default to `info` in production (never `trace` on hot paths — overridable via RUST_LOG).
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("info,corepilot=info,corepilot_core=info,corepilot_ui=info")
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(|| TeeWriter)
        .try_init();

    static HOOK_INSTALLED: std::sync::Once = std::sync::Once::new();
    HOOK_INSTALLED.call_once(|| {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            tracing::error!("PANIC: {info}");
            let epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let location = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()));
            let repeat = {
                let mut last = LAST_PANIC.lock();
                let now = Instant::now();
                let is_repeat = last.as_ref().is_some_and(|(loc, at)| {
                    *loc == location && now.duration_since(*at).as_secs() < 60
                });
                if !is_repeat {
                    *last = Some((location, now));
                }
                is_repeat
            };
            let dir = crate::win_util::app_data_dir();
            let _ = std::fs::create_dir_all(&dir);
            let log = dir.join("crash.log");
            if std::fs::metadata(&log).is_ok_and(|m| m.len() > DISK_LOG_MAX_BYTES) {
                let old = dir.join("crash.log.1");
                let _ = std::fs::remove_file(&old);
                let _ = std::fs::rename(&log, old);
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log) {
                let ver = env!("CARGO_PKG_VERSION");
                if repeat {
                    let _ = writeln!(f, "[epoch {epoch}] CorePilot {ver} PANIC (repeat): {info}\n---");
                } else {
                    let bt = std::backtrace::Backtrace::force_capture();
                    let _ = writeln!(f, "[epoch {epoch}] CorePilot {ver} PANIC: {info}\n{bt}\n---");
                }
            }
            default_hook(info);
        }));
    });
}

/// Async wrapper: writes the full session log to disk off the UI thread.
pub async fn export_debug_logs(folder_name: String) -> CoreResult<String> {
    crate::win_util::run_blocking("export_debug_logs", move || {
        export_debug_logs_impl(folder_name)
    })
    .await
}

/// Dump the session log ring to a fresh folder under the user's Downloads directory.
pub fn export_debug_logs_impl(folder_name: String) -> CoreResult<String> {
    let safe: String = folder_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let safe = if safe.is_empty() {
        "CorePilot_Debug".to_string()
    } else {
        safe
    };

    let downloads = crate::win_util::downloads_dir()?;
    let mut dir = downloads.join(&safe);
    let mut n = 2;
    while dir.exists() {
        dir = downloads.join(format!("{safe}_{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&dir).map_err(|e| CoreError::Msg(format!("创建文件夹失败: {e}")))?;

    std::fs::write(dir.join("corepilot.log"), log_snapshot().as_bytes())
        .map_err(|e| CoreError::Msg(format!("写入日志失败: {e}")))?;
    let _ = std::fs::write(dir.join("system_info.txt"), system_info(&safe));
    let _ = std::fs::write(
        dir.join("compositor_report.txt"),
        crate::compositor_health::format_report(&crate::compositor_health::capture(
            std::time::Duration::from_secs(5),
        )),
    );

    let path = dir.to_string_lossy().into_owned();
    tracing::info!("exported debug logs to {path}");
    Ok(path)
}

#[cfg(test)]
mod ring_tests {
    use super::*;

    #[test]
    fn ring_keeps_the_head_and_the_newest_lines() {
        let mut b = Vec::new();
        push_ring(&mut b, b"START\n");
        let line = vec![b'x'; 99];
        for i in 0..60_000u32 {
            let mut l = format!("{i:06} ").into_bytes();
            l.extend_from_slice(&line);
            l.push(b'\n');
            push_ring(&mut b, &l);
        }
        assert!(b.len() <= MAX_LOG_BYTES);
        assert!(b.starts_with(b"START\n"));
        let text = String::from_utf8_lossy(&b);
        assert!(text.contains("059999 "), "newest line kept");
        assert!(text.contains("\n000100 "), "startup head kept");
        assert!(!text.contains("\n010000 "), "old middle dropped");
        assert_eq!(text.matches("older log lines dropped").count(), 1);
    }
}
