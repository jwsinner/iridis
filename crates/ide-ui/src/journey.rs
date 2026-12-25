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

/// Journeys only (the driver build): with `IRIDIS_JOURNEY_LATE_FOCUS_CHECK=1` the focus
/// check after the editor area's view changes runs when the next file becomes active,
/// before that file is drawn, instead of at the next frame. That is the order a loaded host
/// gave it at random (the `new-project` journey's Go to File over the fetch panel; ADR
/// 1231), made certain.
#[cfg(feature = "driver")]
pub fn late_focus_check() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("IRIDIS_JOURNEY_LATE_FOCUS_CHECK").is_some_and(|v| v == "1")
    })
}

#[cfg(not(feature = "driver"))]
#[inline]
pub fn late_focus_check() -> bool {
    false
}

/// Journeys only (the driver build): with `IRIDIS_JOURNEY_SLOW_OPEN_MS=<ms>` every file
/// opened in a tab is read that much later, as on a loaded host: the read then lands after
/// the frames that follow the open (the `new-project` journey: mix.exs opened behind the
/// fetch panel, ADR 1264). Called on the background thread that reads the file.
#[cfg(feature = "driver")]
pub fn slow_open() {
    static MS: OnceLock<u64> = OnceLock::new();
    let ms = *MS.get_or_init(|| {
        std::env::var("IRIDIS_JOURNEY_SLOW_OPEN_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    });
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

#[cfg(not(feature = "driver"))]
#[inline]
pub fn slow_open() {}

/// Crash cases only (the driver build): with `IRIDIS_JOURNEY_STALL_END=<at>` a system end
/// stalls for [`STALL`] at `at`: `keep` (before any snapshot is written, as a keep stuck on
/// a hung disk) or `settle` (after the text is kept, as a save in flight hung on a network
/// mount). The 4 s budget must end Iridis all the same (ADR 1365).
#[cfg(feature = "driver")]
pub fn stall_end(at: &str) {
    const STALL: std::time::Duration = std::time::Duration::from_secs(20);
    if std::env::var("IRIDIS_JOURNEY_STALL_END").is_ok_and(|v| v == at) {
        log::info!("journey: the system end stalls at {at}");
        std::thread::sleep(STALL);
    }
}

#[cfg(not(feature = "driver"))]
#[inline]
pub fn stall_end(_at: &str) {}

/// Crash cases only (the driver build): with `IRIDIS_JOURNEY_SLOW_SAVE_MS=<ms>` every save
/// of `path` is held that long inside its write, after its conflict check and with the
/// temporary file complete, just before the rename, while it holds the document's save lock
/// (an `ide-write` fault hook): a system end or a move comes while the save is mid-write, and
/// the system end's settle must wait for it (ADRs 1361, 1383). Called on the save's thread.
///
/// With `IRIDIS_JOURNEY_MOVE_IN_SAVE=<path>` too, the first held save's file is moved there
/// at the start of its hold, as another program (`git mv`, a file manager) would: the move
/// lands inside the write, a short hold apart from the save's rename (ADR 1402).
#[cfg(feature = "driver")]
pub fn slow_save(path: &Path) {
    use ide_write::fault::{self, Fault};
    static MS: OnceLock<u64> = OnceLock::new();
    static HELD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static MOVE_TO: OnceLock<Option<PathBuf>> = OnceLock::new();
    static MOVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let ms = *MS.get_or_init(|| {
        std::env::var("IRIDIS_JOURNEY_SLOW_SAVE_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    });
    if ms == 0 {
        return;
    }
    let Ok(target) = ide_write::resolve(path) else {
        return;
    };
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if held.contains(&target) {
        return;
    }
    held.push(target.clone());
    let move_to = MOVE_TO
        .get_or_init(|| std::env::var_os("IRIDIS_JOURNEY_MOVE_IN_SAVE").map(PathBuf::from))
        .clone();
    let from = target.clone();
    fault::inject(
        &target,
        Fault::BeforeRename(std::sync::Arc::new(move || {
            if let Some(to) = &move_to
                && !MOVED.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                match std::fs::rename(&from, to) {
                    Ok(()) => log::info!("journey: another program moved the file inside its save"),
                    Err(e) => log::warn!("journey: the move inside the save failed: {e}"),
                }
            }
            log::info!("journey: a save is held {ms} ms inside its write");
            std::thread::sleep(std::time::Duration::from_millis(ms));
            log::info!("journey: the held save goes on");
        })),
    );
}

#[cfg(not(feature = "driver"))]
#[inline]
pub fn slow_save(_path: &Path) {}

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

/// What a dialog or sheet last showed, by kind (`keys_sheet`, `confirm`), for views the
/// probe cannot read otherwise (a dialog's title and text live in its builder closure).
/// Hardening batch B (ADR 0950).
static SHOWN: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

/// Records that a dialog of `kind` showed `text` (only with the probe on).
pub fn shown(kind: &'static str, text: &str) {
    if !active() {
        return;
    }
    let mut s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    s.retain(|(k, _)| *k != kind);
    s.push((kind, text.to_owned()));
}

/// The recorded dialogs, by kind.
pub fn shown_json() -> serde_json::Value {
    let s = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    serde_json::Value::Object(
        s.iter()
            .map(|(k, t)| ((*k).to_owned(), serde_json::Value::String(t.clone())))
            .collect(),
    )
}

/// Driver commands for what gpui-kit's driver cannot reach (ADR 1170; `--features driver`
/// only): the harness writes lines to `<state file>.cmd` (by rename), the probe loop takes
/// the file and runs each line on the UI thread, and the next snapshot's `driver_cmds`
/// counts what ran and names the last failure.
#[cfg(feature = "driver")]
pub fn take_commands() -> Vec<String> {
    let Some(p) = path() else {
        return Vec::new();
    };
    let cmd = p.with_extension("cmd");
    let taken = p.with_extension("cmd.taken");
    if std::fs::rename(&cmd, &taken).is_err() {
        return Vec::new();
    }
    let text = std::fs::read_to_string(&taken).unwrap_or_default();
    let _ = std::fs::remove_file(&taken);
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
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
/// elsewhere `None`; the harness samples other platforms from outside). On glibc also the
/// bytes malloc has handed out and not had back (`heap_kib`): RSS growing while it stays
/// flat is memory the allocator keeps, not a leak (ADR 0625).
pub fn self_usage() -> serde_json::Value {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let field = |name: &str| {
            status
                .lines()
                .find(|l| l.starts_with(name))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        };
        let rss_kib = field("VmRSS:");
        // Anonymous pages only: without the binary's and libraries' text, which the
        // kernel can evict and fault back in (ADR 0625).
        let anon_kib = field("RssAnon:");
        let fds = std::fs::read_dir("/proc/self/fd").map(|d| d.count()).ok();
        let threads = std::fs::read_dir("/proc/self/task").map(|d| d.count()).ok();
        // The bytes malloc has handed out: small blocks in its arenas plus mmapped large ones.
        #[cfg(target_env = "gnu")]
        let heap_kib = Some({
            // SAFETY: mallinfo2 takes no arguments and only reads the allocator's counters.
            let m = unsafe { libc::mallinfo2() };
            (m.uordblks + m.hblkhd) / 1024
        });
        #[cfg(not(target_env = "gnu"))]
        let heap_kib: Option<usize> = None;
        serde_json::json!({
            "rss_kib": rss_kib,
            "anon_kib": anon_kib,
            "heap_kib": heap_kib,
            "fds": fds,
            "threads": threads,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        serde_json::Value::Null
    }
}
