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

fn reader<R: Read + Send + 'static>(r: Option<R>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    if let Some(r) = r {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.take(MAX_OUTPUT).read_to_end(&mut buf);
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
    let spec = spec
        .stdin(StdioMode::Null)
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Piped);
    let spawned = match grant {
        Some(g) => g.spawn(sup, &spec),
        None => sup.spawn(&spec),
    };
    let mut p = spawned.map_err(RunError::Spawn)?;
    let deadline = Instant::now() + timeout;
    let out = reader(p.take_stdout());
    let err = reader(p.take_stderr());
    // End of stdout normally coincides with the exit: block on it rather than poll the
    // process (ide-proc's poll backs off to 32 ms, which would add ~16 ms on average to
    // every short command; ADR 0133). Then collect the exit, at once in the common case.
    let early = out.recv_timeout(timeout).ok();
    let exit = p
        .wait_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
        .flatten();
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
    fn tails() {
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
    }
}
