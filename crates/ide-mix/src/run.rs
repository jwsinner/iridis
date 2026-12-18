//! Running a short toolchain command through `ide-proc` (so the audit log records it) and
//! capturing its output with a deadline.

use std::io::Read;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ide_proc::{CommandSpec, ExitInfo, StdioMode, StopOptions, Supervisor};

use crate::trust::TrustedProject;

/// Output is capped per stream; toolchain commands print a few hundred bytes.
const MAX_OUTPUT: u64 = 1 << 20;

/// A finished command.
#[derive(Debug)]
pub(crate) struct Captured {
    pub exit: Option<ExitInfo>,
    pub stdout: String,
    pub stderr: String,
}

impl Captured {
    pub(crate) fn success(&self) -> bool {
        self.exit == Some(ExitInfo::Code(0))
    }
}

/// Why a command produced no result.
#[derive(Debug)]
pub(crate) enum RunError {
    /// It could not be started.
    Spawn(std::io::Error),
    /// It did not finish in time and was stopped.
    TimedOut(Duration),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "could not start: {e}"),
            Self::TimedOut(d) => write!(f, "timed out after {:.1} s", d.as_secs_f64()),
        }
    }
}

fn reader<R: Read + Send + 'static>(r: Option<R>, cap: u64) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    if let Some(r) = r {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.take(cap).read_to_end(&mut buf);
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        });
    } else {
        let _ = tx.send(String::new());
    }
    rx
}

/// Runs `spec` (stdin null, stdout/stderr piped) and waits at most `timeout` for it to exit;
/// on timeout the owned tree is stopped at once. With `grant`, the spawn goes through it
/// (refused after revocation, and recorded for [`crate::trust::Revocation`]). Blocking:
/// call off the UI thread.
pub(crate) fn capture(
    sup: &Supervisor,
    grant: Option<&TrustedProject>,
    spec: CommandSpec,
    timeout: Duration,
) -> Result<Captured, RunError> {
    capture_input(sup, grant, spec, None, MAX_OUTPUT, timeout)
}

/// [`capture`] with `input` written to stdin (then closed) from a thread of its own, so a
/// child that writes before it has read everything never deadlocks against the IDE, and
/// stdout capped at `stdout_cap` bytes (stderr at the usual 1 MiB).
pub(crate) fn capture_input(
    sup: &Supervisor,
    grant: Option<&TrustedProject>,
    spec: CommandSpec,
    input: Option<String>,
    stdout_cap: u64,
    timeout: Duration,
) -> Result<Captured, RunError> {
    let spec = spec
        .stdin(if input.is_some() {
            StdioMode::Piped
        } else {
            StdioMode::Null
        })
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Piped);
    let spawned = match grant {
        Some(g) => g.spawn(sup, &spec),
        None => sup.spawn(&spec),
    };
    let mut p = spawned.map_err(RunError::Spawn)?;
    let deadline = Instant::now() + timeout;
    if let (Some(text), Some(mut stdin)) = (input, p.take_stdin()) {
        std::thread::spawn(move || {
            use std::io::Write;
            // A child that exits without reading (an error before the format) closes the
            // pipe: the write fails, which is fine.
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let out = reader(p.take_stdout(), stdout_cap);
    let err = reader(p.take_stderr(), MAX_OUTPUT);
    // End of stdout normally coincides with the exit: block on it rather than poll the
    // process (ide-proc's poll backs off to 32 ms, which would add ~16 ms on average to
    // every short command; ADR 0133). A process that exits while something it started
    // still holds stdout (a background job of a login shell) is noticed within 50 ms.
    let mut early = None;
    let exit = loop {
        let now = Instant::now();
        if now >= deadline {
            break None;
        }
        match out.recv_timeout((deadline - now).min(Duration::from_millis(50))) {
            Ok(s) => {
                early = Some(s);
                let left = deadline.saturating_duration_since(Instant::now());
                break p.wait_timeout(left).ok().flatten();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(Some(e)) = p.try_wait() {
                    break Some(e);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let left = deadline.saturating_duration_since(Instant::now());
                break p.wait_timeout(left).ok().flatten();
            }
        }
    };
    // Ends the job record; stops stragglers (grace 0: nothing graceful is owed here).
    let _ = p.stop(StopOptions::with_grace(Duration::ZERO));
    if exit.is_none() {
        return Err(RunError::TimedOut(timeout));
    }
    // The tree is gone, so the pipes close; a short bound guards against a leaked writer.
    let left = Duration::from_secs(2);
    let stdout = early.unwrap_or_else(|| out.recv_timeout(left).unwrap_or_default());
    let stderr = err.recv_timeout(left).unwrap_or_default();
    Ok(Captured {
        exit,
        stdout,
        stderr,
    })
}

/// Last non-empty lines of `s`, at most `n`, for messages.
pub(crate) fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn captures_and_times_out() {
        let sup = Supervisor::new();
        let c = capture(
            &sup,
            None,
            CommandSpec::new("/bin/sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(c.stdout.trim(), "out");
        assert_eq!(c.stderr.trim(), "err");
        assert_eq!(c.exit, Some(ExitInfo::Code(3)));
        let e = capture(
            &sup,
            None,
            CommandSpec::new("/bin/sh").args(["-c", "sleep 30"]),
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(matches!(e, RunError::TimedOut(_)));
        assert_eq!(sup.spawn_attempts(), 2);
        assert!(matches!(
            capture(
                &sup,
                None,
                CommandSpec::new("/nonexistent/x"),
                Duration::from_secs(1)
            ),
            Err(RunError::Spawn(_))
        ));
    }

    #[test]
    fn exit_is_noticed_while_a_detached_child_holds_stdout() {
        let sup = Supervisor::new();
        let t0 = std::time::Instant::now();
        // The child leaves its own process group (not owned) and keeps stdout open.
        let c = capture(
            &sup,
            None,
            CommandSpec::new("/bin/sh").args(["-c", "echo hi; (set -m; sleep 3 &) ; exit 0"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(c.exit, Some(ExitInfo::Code(0)));
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    }

    #[test]
    fn tails() {
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
    }
}
