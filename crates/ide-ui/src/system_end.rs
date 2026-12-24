//! The system ends Iridis (ADR 1300): a logout or shutdown, `kill <pid>`, a container stop,
//! the terminal that started Iridis closing. Nobody can answer a question then, so nothing
//! is asked; the fast part of quitting runs and Iridis exits:
//!
//! 1. every window's session and place are written;
//! 2. every dirty document's text is written to its recovery snapshot now, not at the next
//!    tick, and kept: the next start offers it back (ADR 0152); clean documents' snapshots
//!    go; tabs kept after a Move to Trash keep their text in `held/` (ADR 1180). One
//!    deadline ([`SNAPSHOTS`]) for every window (ADR 1333);
//! 3. settings changes still queued are written (bounded);
//! 4. a save in flight finishes (after the text is kept: a hung one cannot lose it);
//! 5. GPUI's quit runs, and with it every quit hook that stops Iridis's processes
//!    (terminals, the app, Expert, test runs), as Quit does.
//!
//! **Unix** (Linux, macOS): `SIGTERM` (logind, `kill`, `docker stop`), `SIGHUP` (the
//! terminal closed) and `SIGINT` (Ctrl+C in it). The handler only writes to signal-hook's
//! self-pipe (async-signal-safe); a thread reading it wakes the app, which quits on its
//! next turn. A signal ignored when Iridis started (`nohup`, a background job) stays
//! ignored. Once Iridis is ending, only Ctrl+C pressed again, [`AGAIN`] or more after the
//! first signal, exits at once (ADR 1330): a closed terminal sends `SIGHUP` twice (the
//! shell, then the kernel, milliseconds apart) and a logout may send `SIGTERM` then
//! `SIGHUP`, and those are ignored. [`BUDGET`] running out (a stuck UI thread, a hung disk)
//! exits at once too. The crash reaper then ends what Iridis owned (ADR 0211).
//!
//! **A quit GPUI starts by itself** is a system end too: Windows' `WM_ENDSESSION` (GPUI
//! answers `WM_QUERYENDSESSION` itself and runs its quit hooks), the display connection
//! going away at a Linux logout, AppKit ending Iridis without asking it. Every quit Iridis
//! starts goes through [`quit`] and is marked, so this module's hook, the first quit hook
//! (installed before any window), tells the two apart. The gpui-kit driver's own quit (its
//! `quit` command, or its input ending; automated runs only) cannot be marked and counts as
//! a system end: such a run keeps its dirty tabs' text, the safe side (ADR 1334). The
//! journeys quit through Iridis's Quit.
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

/// The recovery snapshots' share of [`BUDGET`], for every window together.
const SNAPSHOTS: Duration = Duration::from_millis(1500);

/// Ctrl+C pressed again this long after the first signal exits at once (ADR 1330); sooner,
/// it is the same press delivered twice (a wrapper forwarding it to its group).
#[cfg(unix)]
const AGAIN: Duration = Duration::from_secs(1);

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
/// work (steps 1–4 above).
fn on_quit(cx: &mut App) {
    let Some(why) = system_end(
        ENDING.load(Ordering::SeqCst),
        REQUESTED.load(Ordering::SeqCst),
    ) else {
        return;
    };
    log::info!("system end: {why}: keeping the work");
    let t0 = Instant::now();
    let deadline = t0 + SNAPSHOTS;
    let mut workspaces = Vec::new();
    for handle in cx.windows() {
        let r = handle.update(cx, |_, window, cx| {
            gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<crate::workspace::Workspace>()
                .ok()
        });
        if let Ok(Some(ws)) = r {
            workspaces.push((handle, ws));
        }
    }
    let (mut kept, mut unwritten, mut joined) = (0, 0, true);
    for (handle, ws) in &workspaces {
        let r = handle.update(cx, |_, window, cx| {
            ws.update(cx, |ws, cx| ws.keep_for_system_end(deadline, window, cx))
        });
        match r {
            Ok(k) => {
                kept += k.kept;
                unwritten += k.unwritten;
                joined &= k.joined;
            }
            // That window's store still writes to the folder.
            Err(_) => joined = false,
        }
    }
    // Once, after every window: their stores share the folder (ADR 1332).
    if joined {
        crate::recovery::release_instance_dir();
    }
    let settings = crate::settings::flush(SETTINGS);
    for (_, ws) in &workspaces {
        ws.update(cx, |ws, cx| ws.settle_saves_for_system_end(cx));
    }
    log::info!(
        "system end: {kept} unsaved file(s) kept for the next start{}, session written, \
         settings {} in {} ms",
        if unwritten == 0 {
            String::new()
        } else {
            format!(" ({unwritten} not written in time)")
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

    /// What a signal does once Iridis is ending, `since` the first one.
    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum Again {
        /// Ctrl+C pressed again: exit now.
        Exit,
        /// The same end said twice (a closed terminal's two `SIGHUP`s, a logout's `SIGTERM`
        /// and `SIGHUP`, a wrapper forwarding Ctrl+C): the end under way goes on.
        Ignore,
    }

    pub(super) fn again(sig: i32, since: std::time::Duration) -> Again {
        if sig == SIGINT && since >= super::AGAIN {
            Again::Exit
        } else {
            Again::Ignore
        }
    }

    /// Exits at once with the shell's code for `sig` (the crash reaper ends what Iridis
    /// owned).
    fn exit_now(sig: i32) -> ! {
        log::logger().flush();
        // SAFETY: `_exit` ends the process at once; nothing runs after it.
        unsafe { libc::_exit(128 + sig) }
    }

    pub(super) fn install() -> Option<async_channel::Receiver<i32>> {
        let sigs = wanted(ignored);
        if sigs.is_empty() {
            return None;
        }
        let mut signals = match signal_hook::iterator::Signals::new(&sigs) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("system end: cannot listen for signals: {e}");
                return None;
            }
        };
        let (tx, rx) = async_channel::bounded(1);
        // The budget: started by the first signal; if the app has not exited by then (a
        // stuck UI thread, a hung disk), exit.
        let (start, started) = std::sync::mpsc::channel::<i32>();
        let budget = std::thread::Builder::new()
            .name("iridis-end-budget".into())
            .spawn(move || {
                let Ok(sig) = started.recv() else { return };
                std::thread::sleep(super::BUDGET);
                log::warn!(
                    "system end: still running {} s after {}: exiting now",
                    super::BUDGET.as_secs(),
                    name(sig)
                );
                exit_now(sig);
            });
        if let Err(e) = budget {
            log::warn!("system end: no budget thread: {e}");
            return None;
        }
        let spawned = std::thread::Builder::new()
            .name("iridis-signals".into())
            .spawn(move || {
                let mut first: Option<std::time::Instant> = None;
                for sig in signals.forever() {
                    let Some(t0) = first else {
                        first = Some(std::time::Instant::now());
                        let _ = tx.try_send(sig);
                        let _ = start.send(sig);
                        continue;
                    };
                    let since = t0.elapsed();
                    match again(sig, since) {
                        Again::Exit => {
                            log::warn!("system end: {} again: exiting now", name(sig));
                            exit_now(sig);
                        }
                        Again::Ignore => log::info!(
                            "system end: {} {} ms after the first signal: already ending",
                            name(sig),
                            since.as_millis()
                        ),
                    }
                }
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

        /// Closing the terminal Iridis started from sends `SIGHUP` twice, milliseconds
        /// apart (bash's hangup of its jobs, then the kernel's when bash exits); a logout
        /// may send `SIGTERM` then `SIGHUP`. Neither may cut the end short (ADR 1330); Ctrl+C
        /// pressed again does.
        #[test]
        fn only_ctrl_c_pressed_again_exits_at_once() {
            use std::time::Duration;
            let ms = Duration::from_millis;
            assert_eq!(again(SIGHUP, ms(2)), Again::Ignore);
            assert_eq!(again(SIGHUP, ms(3000)), Again::Ignore);
            assert_eq!(again(SIGTERM, ms(2)), Again::Ignore);
            assert_eq!(
                again(SIGINT, ms(5)),
                Again::Ignore,
                "one press delivered twice"
            );
            assert_eq!(again(SIGINT, ms(1000)), Again::Exit);
            assert_eq!(again(SIGINT, ms(2500)), Again::Exit);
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

    /// Every quit Iridis starts is marked (ADR 1300): a quit anywhere else would look like
    /// a system end, and its dirty tabs' text would be offered at the next start. Any
    /// receiver's `.quit()` (split across lines too) and `App::quit` as a function are
    /// found (ADR 1334), whatever the spacing.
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
                    for (n, at) in quits(&text) {
                        out.push(format!("{}:{}: {at}", p.display(), n));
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

    /// The lines (1-based) of `text` that quit GPUI some other way than `system_end::quit`,
    /// and what was found. Comments are left out; code is joined with its whitespace removed,
    /// so a call split over lines is seen.
    fn quits(text: &str) -> Vec<(usize, &'static str)> {
        let mut code = String::new();
        let mut line_of = Vec::new();
        for (n, line) in text.lines().enumerate() {
            for c in line.split("//").next().unwrap_or("").chars() {
                if !c.is_whitespace() {
                    code.push(c);
                    line_of.push(n + 1);
                }
            }
        }
        let mut out = Vec::new();
        for pat in [".quit()", "App::quit"] {
            for (i, _) in code.match_indices(pat) {
                out.push((line_of[i], pat));
            }
        }
        out
    }

    #[test]
    fn the_quit_guard_sees_every_spelling() {
        let found = |t: &str| quits(t).len();
        assert_eq!(found("cx.quit();"), 1);
        assert_eq!(found("app.quit();"), 1);
        assert_eq!(found("cx\n    .quit();"), 1, "split over lines");
        assert_eq!(found("cx . quit ( );"), 1);
        assert_eq!(found("cx.update(App::quit);"), 1);
        assert_eq!(found("cx.update(gpui_kit::App::quit);"), 1);
        assert_eq!(found("// cx.quit()"), 0, "a comment");
        assert_eq!(found("crate::system_end::quit(cx);"), 0);
        assert_eq!(found("cx.update(crate::system_end::quit);"), 0);
        assert_eq!(found("leave_flow::quit_app(cx);"), 0);
    }
}
