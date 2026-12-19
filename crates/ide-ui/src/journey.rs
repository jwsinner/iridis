//! The journey probe (F-03a; ADR 0620): with `IRIDIS_JOURNEY_STATE=<file>` the window writes
//! a JSON snapshot of what a user would see (status bar items, tabs and their unsaved state,
//! the active text, the view in the editor area, recent notices, the run, owned processes)
//! to `<file>` about four times a second, when it changed. `cargo xtask journeys`, `soak`
//! and `crash` read it to wait for the app and to check its state, while their input goes
//! through gpui-kit's driver (`GPUI_KIT_DRIVER=stdin`) as a user's would.
//!
//! Off by default: nothing is built, kept or written unless the variable is set (one
//! `OnceLock` read per notice). Debug and release builds alike (the soak runs a release
//! build). The file is written by rename from a background thread, never on the UI thread.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Where the probe writes, when it is on.
pub fn path() -> Option<&'static Path> {
    static P: OnceLock<Option<PathBuf>> = OnceLock::new();
    P.get_or_init(|| {
        std::env::var_os("IRIDIS_JOURNEY_STATE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
    .as_deref()
}

/// The probe is on.
pub fn active() -> bool {
    path().is_some()
}

/// The last notices shown in the status bar (they disappear after a few seconds; a
/// journey that looks a moment later still sees them here).
static NOTICES: Mutex<VecDeque<(u64, String)>> = Mutex::new(VecDeque::new());
const NOTICES_KEPT: usize = 32;

/// Records a status bar notice (only with the probe on).
pub fn notice(text: &str) {
    if !active() {
        return;
    }
    let mut n = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    let seq = n.back().map_or(1, |(s, _)| s + 1);
    n.push_back((seq, text.to_owned()));
    while n.len() > NOTICES_KEPT {
        n.pop_front();
    }
}

/// The recorded notices, oldest first, with their sequence numbers.
pub fn notices() -> serde_json::Value {
    let n = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    serde_json::Value::Array(
        n.iter()
            .map(|(s, t)| serde_json::json!({ "seq": s, "text": t }))
            .collect(),
    )
}

/// Writes `json` to the probe file by rename (blocking: call from a background thread).
pub fn write(json: &str) {
    let Some(p) = path() else { return };
    let tmp = p.with_extension("tmp");
    let ok = std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, p));
    if let Err(e) = ok {
        log::warn!("journey: cannot write {}: {e}", p.display());
    }
}

/// The resident set size and open handles of this process, for the soak (Linux: `/proc`;
/// elsewhere `None`; the harness samples other platforms from outside).
pub fn self_usage() -> serde_json::Value {
    #[cfg(target_os = "linux")]
    {
        let rss_kib = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmRSS:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|v| v.parse::<u64>().ok())
            });
        let fds = std::fs::read_dir("/proc/self/fd").map(|d| d.count()).ok();
        let threads = std::fs::read_dir("/proc/self/task").map(|d| d.count()).ok();
        serde_json::json!({ "rss_kib": rss_kib, "fds": fds, "threads": threads })
    }
    #[cfg(not(target_os = "linux"))]
    {
        serde_json::Value::Null
    }
}
