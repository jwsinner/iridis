//! The system ends Iridis (ADR 1300): a logout or shutdown, `kill <pid>`, a container stop,
//! the terminal that started Iridis closing. Nobody can answer a question then, so nothing
//! is asked; the fast part of quitting runs and Iridis exits:
//!
//! 1. every window's session and place are written, and a save in flight finishes;
//! 2. every dirty document's text is written to its recovery snapshot now, not at the next
//!    tick, and kept: the next start offers it back (ADR 0152); clean documents' snapshots
//!    go; tabs kept after a Move to Trash keep their text in `held/` (ADR 1180);
//! 3. settings changes still queued are written (bounded);
//! 4. GPUI's quit runs, and with it every quit hook that stops Iridis's processes
//!    (terminals, the app, Expert, test runs), as Quit does.
//!
//! **Unix** (Linux, macOS): `SIGTERM` (logind, `kill`, `docker stop`), `SIGHUP` (the
//! terminal closed) and `SIGINT` (Ctrl+C in it). The handler only sets flags and wakes a
//! thread (signal-hook's self-pipe; async-signal-safe); that thread wakes the app, which
//! quits on its next turn. A signal ignored when Iridis started (`nohup`, a background job)
//! stays ignored. A second signal, or [`BUDGET`] running out (a stuck UI thread, a hung
//! disk), exits at once: the crash reaper then ends what Iridis owned (ADR 0211).
//!
//! **A quit GPUI starts by itself** is a system end too: Windows' `WM_ENDSESSION` (GPUI
//! answers `WM_QUERYENDSESSION` itself and runs its quit hooks), the display connection
//! going away at a Linux logout, AppKit ending Iridis without asking it. Every quit Iridis
//! starts goes through [`quit`] and is marked, so this module's hook, the first quit hook
//! (installed before any window), tells the two apart.
//!
//! An ordinary Quit is unchanged: its question and `shut_down` run as before, and the hook
//! returns at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::App;

/// From the signal to the exit, at most (well inside Docker's 10 s and logind's 90 s); past
/// it Iridis exits at once. Unix only: Windows' end of a session has its own bound.
#[cfg(unix)]
const BUDGET: Duration = Duration::from_secs(4);

/// The recovery snapshots' share of [`BUDGET`].
const SNAPSHOTS: Duration = Duration::from_millis(1500);

/// The settings writer's share of [`BUDGET`] (another Iridis may hold `settings.lock`).
const SETTINGS: Duration = Duration::from_millis(500);

/// Set once a signal ends Iridis.
static ENDING: AtomicBool = AtomicBool::new(false);

/// Set when Iridis itself starts the quit.
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Iridis quits: every quit Iridis starts goes through here (a test keeps it so), so a quit
/// GPUI starts by itself is known for a system end.
pub(crate) fn quit(cx: &mut App) {
    quit_requested();
    cx.quit();
}

/// Marks the quit under way as Iridis's own (macOS: AppKit told yes to a quit it waited
/// on, ADR 1280).
pub(crate) fn quit_requested() {
    REQUESTED.store(true, Ordering::SeqCst);
}

/// Why the quit under way is a system end, if it is: a signal, or a quit Iridis did not
/// start.
fn system_end(signal: bool, requested: bool) -> Option<&'static str> {
    if signal {
        Some("a signal")
    } else if !requested {
        Some("a quit Iridis did not start (the session or the display is ending)")
    } else {
        None
    }
}

/// The signals that end Iridis, waiting for the app to listen.
pub(crate) struct Signals(#[cfg(unix)] async_channel::Receiver<i32>);

/// Starts listening for the signals that end Iridis (Unix; nothing elsewhere). Call from
/// `main` before the app runs.
pub(crate) fn install() -> Option<Signals> {
    #[cfg(unix)]
    {
        unix::install().map(Signals)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// In the app, first thing: the hook that keeps the work when the system ends Iridis (it
/// must run before the hooks that stop processes, which may take seconds), and the
/// listener that quits on a signal.
pub(crate) fn init(signals: Option<Signals>, cx: &mut App) {
    cx.on_app_quit(|cx| {
        on_quit(cx);
        async {}
    })
    .detach();
    #[cfg(unix)]
    if let Some(Signals(rx)) = signals {
        cx.spawn(async move |cx| {
            if let Ok(sig) = rx.recv().await {
                log::info!(
                    "system end: {} received: keeping the work and quitting",
                    unix::name(sig)
                );
                ENDING.store(true, Ordering::SeqCst);
                // A quit from outside Iridis waiting for its answer (macOS, ADR 1280) is
                // told yes, so AppKit is not left waiting; otherwise GPUI quits.
                cx.update(crate::workspace::quit_app);
            }
        })
        .detach();
    }
    #[cfg(not(unix))]
    let _ = signals;
}

/// GPUI's quit, before the other hooks: when the system ends Iridis, keeps every window's
/// work (steps 1–3 above).
fn on_quit(cx: &mut App) {
    let Some(why) = system_end(
        ENDING.load(Ordering::SeqCst),
        REQUESTED.load(Ordering::SeqCst),
    ) else {
        return;
    };
    log::info!("system end: {why}: keeping the work");
    let t0 = Instant::now();
    let mut kept = 0;
    let mut written = true;
    for handle in cx.windows() {
        let r = handle.update(cx, |_, window, cx| {
            let ws = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<crate::workspace::Workspace>()
                .ok();
            ws.map(|ws| ws.update(cx, |ws, cx| ws.keep_for_system_end(SNAPSHOTS, window, cx)))
        });
        if let Ok(Some((n, ok))) = r {
            kept += n;
            written &= ok;
        }
    }
    let settings = crate::settings::flush(SETTINGS);
    log::info!(
        "system end: {kept} unsaved file(s) kept for the next start{}, session written, \
         settings {} in {} ms",
        if written {
            ""
        } else {
            " (some snapshots not written in time)"
        },
        if settings {
            "written"
        } else {
            "not written in time"
        },
        t0.elapsed().as_millis()
    );
}

#[cfg(unix)]
mod unix {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

    /// The signals that end Iridis.
    const SIGNALS: [i32; 3] = [SIGTERM, SIGHUP, SIGINT];

    pub(super) fn name(sig: i32) -> &'static str {
        match sig {
            SIGTERM => "SIGTERM",
            SIGHUP => "SIGHUP",
            SIGINT => "SIGINT",
            _ => "a signal",
        }
    }

    /// Whether `sig` was ignored when Iridis started (`nohup`, a shell's background job).
    fn ignored(sig: i32) -> bool {
        let mut old = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
        // SAFETY: a query only (no new action); `old` is a valid, writable sigaction.
        let r = unsafe { libc::sigaction(sig, std::ptr::null(), old.as_mut_ptr()) };
        // SAFETY: sigaction filled `old` when it returned 0.
        r == 0 && unsafe { old.assume_init() }.sa_sigaction == libc::SIG_IGN
    }

    /// Which of [`SIGNALS`] to handle: those not ignored at start.
    pub(super) fn wanted(ignored: impl Fn(i32) -> bool) -> Vec<i32> {
        SIGNALS.into_iter().filter(|&s| !ignored(s)).collect()
    }

    pub(super) fn install() -> Option<async_channel::Receiver<i32>> {
        let sigs = wanted(ignored);
        if sigs.is_empty() {
            return None;
        }
        // A second signal exits at once: the shutdown action goes first, and the first
        // signal arms it (signal-hook's documented double Ctrl+C order).
        let armed = Arc::new(AtomicBool::new(false));
        for &s in &sigs {
            let r = signal_hook::flag::register_conditional_shutdown(s, 128 + s, armed.clone())
                .and_then(|_| signal_hook::flag::register(s, armed.clone()));
            if let Err(e) = r {
                log::warn!("system end: cannot handle {}: {e}", name(s));
                return None;
            }
        }
        let mut signals = match signal_hook::iterator::Signals::new(&sigs) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("system end: cannot listen for signals: {e}");
                return None;
            }
        };
        let (tx, rx) = async_channel::bounded(1);
        let spawned = std::thread::Builder::new()
            .name("iridis-signals".into())
            .spawn(move || {
                let Some(sig) = signals.forever().next() else {
                    return;
                };
                let _ = tx.try_send(sig);
                // The app quits on its next turn; if it has not exited by then (a stuck UI
                // thread, a hung disk), exit now.
                std::thread::sleep(super::BUDGET);
                log::warn!(
                    "system end: still running {} s after {}: exiting now",
                    super::BUDGET.as_secs(),
                    name(sig)
                );
                log::logger().flush();
                // SAFETY: `_exit` ends the process at once; nothing runs after it.
                unsafe { libc::_exit(128 + sig) };
            });
        if let Err(e) = spawned {
            log::warn!("system end: no signal thread: {e}");
            return None;
        }
        Some(rx)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_signal_ignored_at_start_stays_ignored() {
            assert_eq!(wanted(|_| false), vec![SIGTERM, SIGHUP, SIGINT]);
            // `nohup iridis`: SIGHUP was ignored, and is left so.
            assert_eq!(wanted(|s| s == SIGHUP), vec![SIGTERM, SIGINT]);
            assert!(wanted(|_| true).is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::system_end;

    #[test]
    fn only_a_signal_or_a_quit_iridis_did_not_start_is_a_system_end() {
        assert_eq!(system_end(false, true), None, "Iridis's own quit");
        assert!(
            system_end(true, true).is_some(),
            "a signal, then Iridis's quit"
        );
        assert!(
            system_end(false, false).is_some(),
            "WM_ENDSESSION, the display gone"
        );
    }

    /// Every quit Iridis starts is marked (ADR 1300): a `cx.quit()` anywhere else would
    /// look like a system end, and its dirty tabs' text would be offered at the next start.
    #[test]
    fn every_quit_goes_through_system_end() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("system_end.rs")
                {
                    let text = std::fs::read_to_string(&p).unwrap();
                    for (n, line) in text.lines().enumerate() {
                        let code = line.split("//").next().unwrap_or("");
                        if code.contains("cx.quit()") {
                            out.push(format!("{}:{}", p.display(), n + 1));
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.is_empty(), "use system_end::quit: {found:?}");
    }
}
