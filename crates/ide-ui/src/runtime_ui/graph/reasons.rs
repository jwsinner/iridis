//! Exit reasons for the graph's crashed and restarted nodes (E-06; ADR 0727), read from
//! the run's console rather than asked of the VM: Elixir's Logger prints
//! `GenServer OtpLab.Config terminating` and the next line `** (RuntimeError) boom` for a
//! crash, and the same for tasks, state machines and processes that raised.
//!
//! The scan reads only the lines added since the last one (bounded), keeps the latest
//! reason per process name or PID (bounded), and is a best effort: a process killed with
//! `:kill`, or one that exits `:normal` or `:shutdown`, prints nothing.

use std::collections::HashMap;
use std::time::Instant;

/// Reasons kept.
const KEEP: usize = 256;
/// Lines read per scan (the rest of a flood is skipped).
const SCAN: usize = 4_000;
/// Characters of a reason kept.
const REASON_CHARS: usize = 200;

/// Latest exit reasons by process: a registered name in Elixir notation (`OtpLab.Config`)
/// or a PID (`<0.123.0>`).
#[derive(Debug, Default)]
pub struct Reasons {
    by_name: HashMap<String, (String, Instant)>,
    /// Console line number (counting dropped ones) the next scan starts at.
    next: u64,
    /// The last "terminating" line's subject, waiting for its `** (…)` line.
    pending: Option<String>,
}

impl Reasons {
    /// The reason recorded for `name` (registered name or PID text).
    pub fn get(&self, name: &str) -> Option<&(String, Instant)> {
        self.by_name.get(name)
    }

    /// Records `reason` for `name` now (the graph's own Kill, for one).
    pub fn note(&mut self, name: String, reason: String) {
        if self.by_name.len() >= KEEP
            && let Some(oldest) = self
                .by_name
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| k.clone())
        {
            self.by_name.remove(&oldest);
        }
        self.by_name.insert(name, (reason, Instant::now()));
    }

    /// Reads the lines `first..first + lines.len()` of the console (`first` counts lines
    /// dropped from its front); earlier lines were read already.
    pub fn scan<'a>(&mut self, first: u64, len: u64, line: impl Fn(usize) -> &'a str) {
        let start = self
            .next
            .max(first)
            .max((first + len).saturating_sub(SCAN as u64));
        if start > self.next {
            self.pending = None;
        }
        for n in start..first + len {
            let l = line((n - first) as usize);
            if let Some(name) = self.pending.take()
                && let Some(i) = l.find("** (")
            {
                let r: String = l[i + 3..].trim().chars().take(REASON_CHARS).collect();
                self.note(name, r);
                continue;
            }
            self.pending = subject(l);
        }
        self.next = first + len;
    }
}

/// The process a Logger "terminating" or "raised" line is about.
fn subject(l: &str) -> Option<String> {
    for (lead, tail) in [
        ("GenServer ", " terminating"),
        ("State machine ", " terminating"),
        ("Task ", " started from"),
        ("Process ", " raised an exception"),
        ("Process ", " terminating"),
    ] {
        let Some(a) = l.find(lead) else { continue };
        let rest = &l[a + lead.len()..];
        let Some(b) = rest.find(tail) else { continue };
        return Some(name_text(rest[..b].trim()));
    }
    None
}

/// `#PID<0.1.0>` → `<0.1.0>`; `{:global, x}` and other names as printed.
fn name_text(s: &str) -> String {
    match s.strip_prefix("#PID") {
        Some(p) => p.to_owned(),
        None => s.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn crashes_are_read_from_logger_lines() {
        let lines = [
            "12:00:01.000 [info] started",
            "12:00:02.120 [error] GenServer OtpLab.Config terminating",
            "** (RuntimeError) boom",
            "    (otp_lab 0.1.0) lib/otp_lab/config.ex:12: OtpLab.Config.handle_call/3",
            "12:00:03.000 [error] Task #PID<0.300.0> started from OtpLab.Supervisor terminating",
            "** (ArithmeticError) bad argument in arithmetic expression",
        ];
        let mut r = Reasons::default();
        r.scan(0, lines.len() as u64, |i| lines[i]);
        assert_eq!(r.get("OtpLab.Config").unwrap().0, "(RuntimeError) boom");
        assert_eq!(
            r.get("<0.300.0>").unwrap().0,
            "(ArithmeticError) bad argument in arithmetic expression"
        );
        // A second scan reads only new lines.
        let more = [
            lines[0],
            lines[1],
            lines[2],
            lines[3],
            lines[4],
            lines[5],
            "12:00:04.000 [error] GenServer OtpLab.Config terminating",
            "** (KeyError) key :port not found",
        ];
        r.scan(0, more.len() as u64, |i| more[i]);
        assert_eq!(
            r.get("OtpLab.Config").unwrap().0,
            "(KeyError) key :port not found"
        );
        // Lines dropped from the console's front are counted.
        r.scan(10, 0, |_| "");
        assert!(r.get("nothing").is_none());
    }
}
