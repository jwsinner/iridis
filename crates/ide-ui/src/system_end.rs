//! The system ends Iridis (ADR 1300): a logout or shutdown, `kill <pid>`, a container stop,
//! the terminal that started Iridis closing. Nobody can answer a question then, so nothing
//! is asked; the fast part of quitting runs and Iridis exits:
//!
//! 1. every window's session and place are written;
//! 2. every dirty document's text is written to its recovery snapshot now, not at the next
//!    tick, and kept: the next start offers it back (ADR 0152); tabs kept after a Move to
//!    Trash keep their text in `held/` (ADR 1180). One deadline ([`SNAPSHOTS`]) for every
//!    window (ADR 1333);
//! 3. settings changes still queued are written (bounded);
//! 4. a save in flight finishes (after the text is kept: a hung one cannot lose it), and the
//!    snapshots it made stale are written again with the saved file's stamp (ADR 1361);
//!    clean documents' snapshots go;
//! 5. GPUI's quit runs, and with it every quit hook that stops Iridis's processes
//!    (terminals, the app, Expert, test runs), as Quit does.
//!
//! **Bounded, whatever ends Iridis** (ADR 1365): the first signal, or the start of a system
//! end that came with none, arms [`BUDGET`]; when it runs out (a stuck UI thread, a hung
//! disk, a save hung on a network mount) Iridis exits at once. Neither that exit nor Ctrl+C
//! pressed again waits for the logger's lock (ADR 1366). The crash reaper then ends what
//! Iridis owned (ADR 0211).
//!
//! **Unix** (Linux, macOS): `SIGTERM` (logind, `kill`, `docker stop`), `SIGHUP` (the
//! terminal closed) and `SIGINT` (Ctrl+C in it). The handler only writes to signal-hook's
//! self-pipe (async-signal-safe); a thread reading it wakes the app, which quits on its
//! next turn. A signal ignored when Iridis started (`nohup`, a background job) stays
//! ignored. Once Iridis is ending, only Ctrl+C pressed again, [`AGAIN`] or more after the
//! first signal, exits at once (ADR 1330): a closed terminal sends `SIGHUP` twice (the
//! shell, then the kernel, milliseconds apart) and a logout may send `SIGTERM` then
//! `SIGHUP`, and those are ignored.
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

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui_kit::App;

/// From the start of a system end (the first signal, or GPUI's quit when no signal came) to
/// the exit, at most: well inside Docker's 10 s and logind's 90 s, and Windows' few seconds
/// after `WM_ENDSESSION`; past it Iridis exits at once (ADR 1365).
const BUDGET: Duration = Duration::from_secs(4);

/// The exit code when [`BUDGET`] runs out at a system end that came with no signal.
const BUDGET_EXIT: i32 = 1;

/// The recovery snapshots' share of [`BUDGET`], for every window together.
const SNAPSHOTS: Duration = Duration::from_millis(1500);

/// Ctrl+C pressed again this long after the first signal exits at once (ADR 1330); sooner,
/// it is the same press delivered twice (a wrapper forwarding it to its group).
#[cfg(unix)]
const AGAIN: Duration = Duration::from_secs(1);

/// The settings writer's share of [`BUDGET`] (another Iridis may hold `settings.lock`).
const SETTINGS: Duration = Duration::from_millis(500);

/// How long the last word before an exit at once may take (written on a thread of its
/// own: the write itself may block on a full pipe or a stuck disk, ADR 1366).
const LAST_WORD: Duration = Duration::from_millis(200);

/// Set once a signal ends Iridis.
static ENDING: AtomicBool = AtomicBool::new(false);

/// Set when Iridis itself starts the quit.
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Arms the budget's thread: the exit code, and what started the end.
static BUDGET_ARM: OnceLock<mpsc::Sender<(i32, &'static str)>> = OnceLock::new();

/// Set once the budget is armed.
static ARMED: AtomicBool = AtomicBool::new(false);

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

/// Starts the budget's thread (idle until a system end) and listens for the signals that
/// end Iridis (Unix; nothing elsewhere). Call from `main` before the app runs.
pub(crate) fn install() -> Option<Signals> {
    match spawn_budget(BUDGET) {
        Ok(tx) => {
            let _ = BUDGET_ARM.set(tx);
        }
        Err(e) => log::warn!("system end: no budget thread: {e}"),
    }
    #[cfg(unix)]
    {
        unix::install().map(Signals)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The budget's thread: once armed, it waits `budget`, then exits with the code it was armed
/// with. Started before any system end, so arming it needs no thread then.
fn spawn_budget(budget: Duration) -> std::io::Result<mpsc::Sender<(i32, &'static str)>> {
    let (tx, rx) = mpsc::channel::<(i32, &'static str)>();
    std::thread::Builder::new()
        .name("iridis-end-budget".into())
        .spawn(move || {
            let Ok((code, what)) = rx.recv() else { return };
            std::thread::sleep(budget);
            give_up(
                code,
                format!(
                    "system end: still running {:.1} s after {what}: exiting now",
                    budget.as_secs_f64()
                ),
            );
        })?;
    Ok(tx)
}

/// Arms the budget, once: Iridis exits with `code` [`BUDGET`] from now if it has not by then
/// (ADR 1365). `what` started the end, for the log.
fn arm_budget(code: i32, what: &'static str) {
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(tx) = BUDGET_ARM.get() {
        let _ = tx.send((code, what));
    }
}

/// Exits at once with `code`, after writing `msg` where it can be written without waiting
/// for the logger's lock (ADR 1366), on a thread of its own and for at most [`LAST_WORD`]:
/// a thread stuck in a log write must not keep Iridis from ending.
fn give_up(code: i32, msg: String) -> ! {
    let (tx, rx) = mpsc::channel::<()>();
    let said = std::thread::Builder::new()
        .name("iridis-end-last-word".into())
        .spawn(move || {
            crate::logging::write_now(&msg);
            let _ = tx.send(());
        });
    if said.is_ok() {
        let _ = rx.recv_timeout(LAST_WORD);
    }
    exit_now(code)
}

/// Ends the process now with `code` (no destructors, no quit hooks; the crash reaper ends
/// what Iridis owned).
///
/// On Windows that is `TerminateProcess` on Iridis itself, the counterpart of `_exit`, and
/// never `ExitProcess` (what `std::process::exit` calls): `ExitProcess` ends the other
/// threads and then runs every DLL's process-detach under the loader lock, which can wait
/// for ever on a lock a killed thread held (a graphics driver's, mid-frame), the very hang
/// the budget is there to end (ADR 1381).
fn exit_now(code: i32) -> ! {
    #[cfg(unix)]
    {
        // SAFETY: `_exit` ends the process at once; nothing runs after it.
        unsafe { libc::_exit(code) }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // SAFETY: the pseudo-handle of the current process needs no closing; terminating
        // it ends every thread, this one included, with no DLL notifications.
        unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
        // Only if Windows refused: end without process-detach all the same.
        std::process::abort()
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::process::exit(code)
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
    // Bounded whatever ended Iridis (ADR 1365); a signal armed it already.
    arm_budget(BUDGET_EXIT, why);
    log::info!("system end: {why}: keeping the work");
    crate::journey::stall_end("keep");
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
    let mut under_way = Vec::new();
    for (handle, ws) in &workspaces {
        let r = handle.update(cx, |_, window, cx| {
            ws.update(cx, |ws, cx| ws.keep_for_system_end(deadline, window, cx))
        });
        match r {
            Ok(u) => under_way.push((ws.clone(), u)),
            // That window's store still writes to the folder.
            Err(_) => joined = false,
        }
    }
    let settings = crate::settings::flush(SETTINGS);
    // The saves in flight finish, then the snapshots they made stale are written again and
    // each window's store closes (ADR 1361).
    for (ws, u) in under_way {
        let k = ws.update(cx, |ws, cx| ws.finish_system_end(u, deadline, cx));
        kept += k.kept;
        unwritten += k.unwritten;
        joined &= k.joined;
    }
    // Once, after every window: their stores share the folder (ADR 1332).
    if joined {
        crate::recovery::release_instance_dir();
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
        // The signal thread never logs itself: a thread stuck in a log write would keep it
        // from reading Ctrl+C pressed again (ADR 1366). Its notes go through this one.
        let (note, notes) = std::sync::mpsc::channel::<String>();
        let _ = std::thread::Builder::new()
            .name("iridis-signal-notes".into())
            .spawn(move || {
                for n in notes {
                    log::info!("{n}");
                }
            });
        let spawned = std::thread::Builder::new()
            .name("iridis-signals".into())
            .spawn(move || {
                let mut first: Option<std::time::Instant> = None;
                for sig in signals.forever() {
                    let Some(t0) = first else {
                        first = Some(std::time::Instant::now());
                        super::arm_budget(128 + sig, name(sig));
                        let _ = tx.try_send(sig);
                        continue;
                    };
                    let since = t0.elapsed();
                    match again(sig, since) {
                        Again::Exit => super::give_up(
                            128 + sig,
                            format!("system end: {} again: exiting now", name(sig)),
                        ),
                        Again::Ignore => {
                            let _ = note.send(format!(
                                "system end: {} {} ms after the first signal: already ending",
                                name(sig),
                                since.as_millis()
                            ));
                        }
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

        const CHILD: &str = "IRIDIS_TEST_END_BUDGET_CHILD";

        /// The budget exits even while another thread is stuck in a log write holding the
        /// logger's lock (a debug build piped into a paused pager; ADR 1366). Its exit
        /// logged first, through that lock, so it waited with the stuck thread and only
        /// `SIGKILL` ended Iridis. Run in a child process, which the budget ends.
        #[test]
        fn the_budget_exits_while_a_log_write_is_stuck() {
            use std::time::{Duration, Instant};
            if std::env::var_os(CHILD).is_some() {
                crate::logging::init();
                let (held, holding) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    // A log write stuck with stderr's lock held (logs go to stderr in debug
                    // builds; a release build's log file is a lock of the same kind).
                    let _stuck = std::io::stderr().lock();
                    let _ = held.send(());
                    loop {
                        std::thread::park();
                    }
                });
                holding.recv().unwrap();
                let arm = super::super::spawn_budget(Duration::from_millis(100)).unwrap();
                arm.send((42, "a test")).unwrap();
                std::thread::sleep(Duration::from_secs(30));
                std::process::exit(0);
            }
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "system_end::unix::tests::the_budget_exits_while_a_log_write_is_stuck",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let t0 = Instant::now();
            let status = loop {
                if let Some(st) = child.try_wait().unwrap() {
                    break Some(st);
                }
                if t0.elapsed() > Duration::from_secs(10) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            let status =
                status.expect("the budget did not exit in 10 s while a log write was stuck");
            assert_eq!(status.code(), Some(42), "{status}");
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
    /// receiver's `.quit()` (split across lines too) and `quit` named after any path are
    /// found (ADRs 1334, 1367), whatever the spacing, outside comments and literals.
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

    /// Receivers whose `.quit()` is not GPUI's (none is used today; ADR 1367).
    const NOT_APP: &[&str] = &["terminal"];

    /// `text` with its comments (line, block, nested) and its string, raw string and
    /// character literals blanked; newlines are kept, so lines keep their numbers.
    fn code_only(text: &str) -> String {
        let b: Vec<char> = text.chars().collect();
        let ident = |c: char| c.is_alphanumeric() || c == '_';
        let blank = |c: char| if c == '\n' { '\n' } else { ' ' };
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            let next = b.get(i + 1).copied();
            if c == '/' && next == Some('/') {
                while i < b.len() && b[i] != '\n' {
                    out.push(' ');
                    i += 1;
                }
            } else if c == '/' && next == Some('*') {
                let mut depth = 0usize;
                while i < b.len() {
                    if b[i] == '/' && b.get(i + 1) == Some(&'*') {
                        depth += 1;
                        out.push_str("  ");
                        i += 2;
                    } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        out.push_str("  ");
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        out.push(blank(b[i]));
                        i += 1;
                    }
                }
            } else if c == 'r'
                && (i == 0
                    || !ident(b[i - 1])
                    || (matches!(b[i - 1], 'b' | 'c') && (i == 1 || !ident(b[i - 2]))))
                && {
                    let mut j = i + 1;
                    while b.get(j) == Some(&'#') {
                        j += 1;
                    }
                    b.get(j) == Some(&'"')
                }
            {
                // A raw string: `r"…"`, `r#"…"#`, and the byte and C ones after a `b` or `c`
                // (`br"…"`, `cr#"…"#`), where a `\` is no escape (ADR 1384).
                let mut j = i + 1;
                while b[j] == '#' {
                    j += 1;
                }
                let hashes = j - i - 1;
                out.push_str(&" ".repeat(j + 1 - i));
                i = j + 1;
                while i < b.len() {
                    if b[i] == '"' && (1..=hashes).all(|k| b.get(i + k) == Some(&'#')) {
                        out.push_str(&" ".repeat(hashes + 1));
                        i += hashes + 1;
                        break;
                    }
                    out.push(blank(b[i]));
                    i += 1;
                }
            } else if c == '"' {
                out.push(' ');
                i += 1;
                while i < b.len() && b[i] != '"' {
                    if b[i] == '\\' {
                        out.push(' ');
                        i += 1;
                    }
                    if i < b.len() {
                        out.push(blank(b[i]));
                        i += 1;
                    }
                }
                out.push(' ');
                i += 1;
            } else if c == '\'' && next == Some('\\') {
                // A character literal with an escape: `'\n'`, `'\''`, `'\u{..}'`.
                out.push_str("  ");
                i += 2;
                if i < b.len() {
                    out.push(' ');
                    i += 1;
                }
                while i < b.len() && b[i] != '\'' {
                    out.push(' ');
                    i += 1;
                }
                out.push(' ');
                i += 1;
            } else if c == '\'' && b.get(i + 2) == Some(&'\'') {
                out.push_str("   ");
                i += 3;
            } else {
                // Code, or a lifetime's quote.
                out.push(c);
                i += 1;
            }
        }
        out
    }

    /// The lines (1-based) of `text` that quit GPUI some other way than `system_end::quit`,
    /// and what was found: `.quit(` on any receiver but [`NOT_APP`]'s, and `quit` named
    /// after any path (`App::quit`, an alias's `A::quit`, `<App>::quit`) but
    /// `system_end::quit`. Comments and literals are left out; code is joined with its
    /// whitespace removed, so a call split over lines is seen, and every match on a line
    /// counts.
    fn quits(text: &str) -> Vec<(usize, &'static str)> {
        let mut code: Vec<char> = Vec::new();
        let mut line_of = Vec::new();
        for (n, line) in code_only(text).lines().enumerate() {
            for c in line.chars() {
                if !c.is_whitespace() {
                    code.push(c);
                    line_of.push(n + 1);
                }
            }
        }
        let ident = |c: char| c.is_alphanumeric() || c == '_';
        let word_before = |at: usize| {
            let mut s = at;
            while s > 0 && ident(code[s - 1]) {
                s -= 1;
            }
            code[s..at].iter().collect::<String>()
        };
        let at = |i: usize, pat: &str| {
            pat.chars()
                .enumerate()
                .all(|(k, p)| code.get(i + k) == Some(&p))
        };
        let mut out = Vec::new();
        for (i, &line) in line_of.iter().enumerate() {
            if at(i, ".quit(") {
                if !NOT_APP.contains(&word_before(i).as_str()) {
                    out.push((line, ".quit()"));
                }
            } else if at(i, "::quit")
                && !code.get(i + 6).is_some_and(|&c| ident(c))
                && word_before(i) != "system_end"
            {
                out.push((line, "::quit"));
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
        // Hardening batch AI (ADR 1367).
        assert_eq!(
            found("cx.open_url(\"https://example.com\"); cx.quit();"),
            1,
            "a URL's // is not a comment"
        );
        assert_eq!(
            found("use gpui_kit::App as A; let f = A::quit;"),
            1,
            "an alias"
        );
        assert_eq!(found("cx.update(<App>::quit);"), 1);
        assert_eq!(found("cx.quit(); app.quit();"), 2, "every quit on a line");
        assert_eq!(found("let c = '\"'; cx.quit();"), 1, "a quote in a char");
        assert_eq!(found("fn f<'a>(x: &'a X) { cx.quit(); }"), 1, "lifetimes");
        assert_eq!(found("/* cx.quit() */"), 0, "a block comment");
        assert_eq!(found("/* a /* nested */ cx.quit() */"), 0, "a nested one");
        assert_eq!(found("let s = \"press q to cx.quit()\";"), 0, "a string");
        assert_eq!(
            found("let s = \"a \\\" cx.quit()\";"),
            0,
            "an escaped quote"
        );
        assert_eq!(
            found("let s = r#\"cx.quit() \" A::quit\"#;"),
            0,
            "a raw string"
        );
        // Hardening batch AK (ADR 1384): byte and C raw strings, where `\` escapes nothing.
        assert_eq!(
            found("let s = br\"\\\"; cx.quit();"),
            1,
            "a byte raw string"
        );
        assert_eq!(
            found("let s = br#\"x\\\"#; cx.quit();"),
            1,
            "a byte raw string with hashes"
        );
        assert_eq!(found("let s = cr\"\\\"; cx.quit();"), 1, "a C raw string");
        assert_eq!(
            found("let s = br\"cx.quit()\";"),
            0,
            "inside a byte raw string"
        );
        assert_eq!(found("let s = b\"cx.quit()\";"), 0, "inside a byte string");
        assert_eq!(found("let br = 1; cx.quit();"), 1, "a name ending in br");
        assert_eq!(found("let abr = r\"x\"; cx.quit();"), 1);
        assert_eq!(found("self.terminal.quit();"), 0, "not GPUI's");
        assert_eq!(found("fn quit(cx: &mut App) {}"), 0, "a definition");
    }
}
