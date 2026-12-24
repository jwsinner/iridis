//! Minimal `log` backend: stderr in debug builds, a file in the app-data directory in release
//! builds (Windows release builds have no console). `RUST_LOG=debug|info|warn|error` sets the
//! level for Iridis; dependencies log at `warn` and above unless `RUST_LOG=trace`.
//!
//! Without a log file (debug builds, or no writable app-data directory) the last
//! [`RECENT_LINES`] lines are also kept in memory, so Help → Export Diagnostics has a log to
//! offer (F-05a, ADR 0631).

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Lines kept in memory when there is no log file.
pub const RECENT_LINES: usize = 2000;

static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// The in-memory log (oldest first), when logs go to stderr; `None` with a log file.
pub fn recent() -> Option<String> {
    if LOG_PATH.get().is_some() {
        return None;
    }
    let r = RECENT.lock().ok()?;
    Some(r.iter().map(String::as_str).collect())
}

struct Logger {
    level: log::LevelFilter,
}

/// The release builds' log file, once [`init`] opened it.
static FILE: std::sync::OnceLock<Mutex<File>> = std::sync::OnceLock::new();

static LOG_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Where release builds write their log, once [`init`] ran.
pub fn log_path() -> Option<&'static PathBuf> {
    LOG_PATH.get()
}

impl log::Log for Logger {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        let ours = meta.target().starts_with("iridis") || meta.target().starts_with("ide_");
        if ours || self.level >= log::LevelFilter::Trace {
            meta.level() <= self.level
        } else {
            meta.level() <= log::Level::Warn
        }
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let elapsed = crate::perf::get_elapsed_ms();
        let line = format!(
            "[{elapsed:>9.1}ms {:<5} {}] {}\n",
            record.level(),
            record.target(),
            record.args()
        );
        match FILE.get() {
            Some(f) => {
                if let Ok(mut f) = f.lock() {
                    let _ = f.write_all(line.as_bytes());
                }
            }
            None => {
                let _ = std::io::stderr().write_all(line.as_bytes());
                if let Ok(mut r) = RECENT.lock() {
                    if r.len() >= RECENT_LINES {
                        r.pop_front();
                    }
                    r.push_back(line);
                }
            }
        }
    }

    fn flush(&self) {
        if let Some(f) = FILE.get()
            && let Ok(mut f) = f.lock()
        {
            let _ = f.flush();
        }
    }
}

/// Install the logger. Never fails: without a writable app-data dir, logs go to stderr.
pub fn init() {
    let level = match std::env::var("RUST_LOG")
        .ok()
        .as_deref()
        .map(str::to_ascii_lowercase)
    {
        Some(ref s) if s.contains("trace") => log::LevelFilter::Trace,
        Some(ref s) if s.contains("debug") => log::LevelFilter::Debug,
        Some(ref s) if s.contains("warn") => log::LevelFilter::Warn,
        Some(ref s) if s.contains("error") => log::LevelFilter::Error,
        _ => log::LevelFilter::Info,
    };
    let file = if cfg!(debug_assertions) {
        None
    } else {
        open_log_file()
    };
    if let Some(f) = file {
        let _ = FILE.set(Mutex::new(f));
    }
    let logger = Logger { level };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(level);
    }
}

fn open_log_file() -> Option<File> {
    let dir = crate::paths::data_dir()?.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("iridis.log");
    // Keep the previous run's log next to it.
    let _ = std::fs::rename(&path, dir.join("iridis.previous.log"));
    let f = File::create(&path).ok()?;
    let _ = LOG_PATH.set(path);
    Some(f)
}

/// Writes `msg` as a warning without waiting for any lock the logger takes (ADR 1366): the
/// log file only if nobody holds it (`try_lock`), else nothing; with no log file, straight to
/// file descriptor 2 on Unix, past `std::io::stderr`'s lock. For the last word before
/// `_exit`, when a thread may be stuck in a log write (a debug build piped into a paused
/// pager, a stuck log disk). The write itself can still block on what is behind the file:
/// call it where that does not matter (`system_end` gives it a moment on a thread of its
/// own).
pub fn write_now(msg: &str) {
    let elapsed = crate::perf::get_elapsed_ms();
    let line = format!("[{elapsed:>9.1}ms WARN  iridis] {msg}\n");
    if let Some(f) = FILE.get() {
        if let Ok(mut f) = f.try_lock() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
        return;
    }
    #[cfg(unix)]
    {
        let mut b = line.as_bytes();
        while !b.is_empty() {
            // SAFETY: `b` is a valid, initialised buffer of `b.len()` bytes; fd 2 is stderr
            // (a bad descriptor only makes the write fail).
            let n = unsafe { libc::write(2, b.as_ptr().cast(), b.len()) };
            if n <= 0 {
                break;
            }
            b = &b[n as usize..];
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}
