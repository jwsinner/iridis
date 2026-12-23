//! Readable output's Logger handler (ticket O-01; ADRs 0797–0799).
//!
//! Requests `0x03E0..=0x03EF` ([`CAP_LOG`]) to any VM the IDE started with the helper. The
//! helper side is `helper/src/iridis_helper_log.erl`: a Logger handler with the default
//! handler's level, filters and formatter, so each record says how the console's text of
//! one event begins and how many lines it has, with metadata the format may leave out and,
//! for a crash report, the state and last message as bounded, masked terms.
//!
//! [`RuntimeClient::log_start`] installs it; [`RuntimeClient::log_read`] long-polls the
//! records after a sequence number; [`RuntimeClient::log_stop`] removes it. Events
//! `0x04E0..=0x04EF` are reserved and not sent. Nothing here logs record contents.

use std::sync::Arc;
use std::time::Duration;

use super::protocol::{CAP_LOG, TermPart, field, method, text, uint};
use super::session::{PendingReply, RuntimeClient};
use super::term::{DecodeError, EtfWriter, NodeId, Term, TermTree};
use crate::channel::Message;

/// Extra time the host waits beyond the helper's own deadline.
const MARGIN: Duration = Duration::from_millis(1500);

/// One log event as the console printed it (ANSI escapes in `first` as written).
#[derive(Clone, Debug)]
pub struct LogRecord {
    /// The helper's sequence number.
    pub seq: u64,
    /// The formatted text's first line.
    pub first: String,
    /// How many lines the formatted text has.
    pub lines: u32,
    /// The level (`error`, `info`, …).
    pub level: String,
    /// `request_id` metadata.
    pub request_id: Option<String>,
    /// `application` metadata.
    pub application: Option<String>,
    /// `mfa` metadata's module (`Elixir.Shop.Cart`).
    pub module: Option<String>,
    /// `file` and `line` metadata.
    pub file: Option<(String, u32)>,
    /// `pid` metadata, as text.
    pub pid: Option<String>,
    /// What kind of report it is (`gen_server_terminate`, `crash_report`,
    /// `supervisor_report`, `task_terminate`), for reports.
    pub report: Option<String>,
    /// A GenServer crash's registered name.
    pub name: Option<String>,
    /// A GenServer crash's state, bounded and masked.
    pub state: Option<TermPart>,
    /// A GenServer crash's last message, bounded and masked.
    pub last_message: Option<TermPart>,
}

/// A LOG_READ answer.
#[derive(Clone, Debug, Default)]
pub struct LogPage {
    /// Records after the requested sequence number, oldest first.
    pub records: Vec<LogRecord>,
    /// The sequence number to read after next.
    pub next: u64,
    /// Records the helper dropped (its ring or queue was full).
    pub dropped: u64,
    /// The collector runs (`false`: start it again).
    pub running: bool,
}

/// The LOG_READ payload.
pub fn encode_log_read(after: u64, limit: u32, wait: Duration) -> Vec<u8> {
    let mut w = EtfWriter::new();
    w.map(3);
    w.atom("after").int(after.min(i64::MAX as u64) as i64);
    w.atom("limit").int(i64::from(limit));
    w.atom("wait").int(wait.as_millis().min(60_000) as i64);
    w.finish()
}

fn opt_text(t: &TermTree, n: Option<NodeId>) -> Option<String> {
    let n = n?;
    match t.get(n) {
        Term::Binary { .. } => Some(text(t, n)),
        Term::Atom(a) => Some(t.atom(a).to_owned()),
        _ => None,
    }
}

fn record(tree: &Arc<TermTree>, n: NodeId) -> Result<LogRecord, DecodeError> {
    let t = &**tree;
    let part = |k: &str| {
        t.map_get(n, k)
            .and_then(|m| TermPart::from_map(tree.clone(), m).ok())
    };
    Ok(LogRecord {
        seq: uint(t, field(t, n, "seq")?, "seq")?,
        first: text(t, field(t, n, "first")?),
        lines: uint(t, field(t, n, "lines")?, "lines")?.min(u64::from(u32::MAX)) as u32,
        level: opt_text(t, t.map_get(n, "level")).unwrap_or_default(),
        request_id: opt_text(t, t.map_get(n, "request_id")),
        application: opt_text(t, t.map_get(n, "application")),
        module: opt_text(t, t.map_get(n, "module")),
        file: match (opt_text(t, t.map_get(n, "file")), t.map_get(n, "line")) {
            (Some(f), Some(l)) => t
                .as_int(l)
                .and_then(|l| u32::try_from(l).ok())
                .map(|l| (f, l)),
            _ => None,
        },
        pid: opt_text(t, t.map_get(n, "pid")),
        report: opt_text(t, t.map_get(n, "report")),
        name: opt_text(t, t.map_get(n, "name")),
        state: part("state"),
        last_message: part("last_message"),
    })
}

/// Decodes a LOG_READ answer.
pub fn decode_log_page(payload: &[u8]) -> Result<LogPage, DecodeError> {
    let tree = Arc::new(TermTree::decode(payload)?);
    let t = &*tree;
    let r = t.root();
    let u = |k: &'static str| -> Result<u64, DecodeError> {
        match t.map_get(r, k) {
            Some(n) => uint(t, n, k),
            None => Ok(0),
        }
    };
    let records = match t.map_get(r, "records") {
        Some(l) => t
            .list(l)
            .iter()
            .map(|n| record(&tree, *n))
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    Ok(LogPage {
        records,
        next: u("next")?,
        dropped: u("dropped")?,
        running: t
            .map_get(r, "running")
            .and_then(|n| t.as_atom(n))
            .is_none_or(|a| a == "true"),
    })
}

impl RuntimeClient {
    /// Installs the Logger handler (ADR 0797). The answer says whether it was installed.
    pub fn log_start(&self) -> Result<PendingReply<bool>, RuntimeError> {
        self.require(CAP_LOG, "readable output")?;
        let mut w = EtfWriter::new();
        w.map(0);
        let p = w.finish();
        self.send(
            method::LOG_START,
            &p,
            Duration::from_secs(5) + MARGIN,
            |m: &Message| {
                let t = TermTree::decode(&m.payload)?;
                Ok(t.map_get(t.root(), "installed")
                    .and_then(|n| t.as_atom(n))
                    .is_some_and(|a| a == "true"))
            },
        )
    }

    /// Records after `after` (at most `limit`); with none yet, the helper answers within
    /// `wait` (≤ 10 s), 20 ms after the first new one.
    pub fn log_read(
        &self,
        after: u64,
        limit: u32,
        wait: Duration,
    ) -> Result<PendingReply<LogPage>, RuntimeError> {
        self.require(CAP_LOG, "readable output")?;
        let wait = wait.min(Duration::from_secs(10));
        let p = encode_log_read(after, limit, wait);
        self.send(
            method::LOG_READ,
            &p,
            wait + Duration::from_secs(3) + MARGIN,
            |m: &Message| Ok(decode_log_page(&m.payload)?),
        )
    }

    /// Removes the handler.
    pub fn log_stop(&self) -> Result<PendingReply<()>, RuntimeError> {
        self.require(CAP_LOG, "readable output")?;
        let mut w = EtfWriter::new();
        w.map(0);
        let p = w.finish();
        self.send(
            method::LOG_STOP,
            &p,
            Duration::from_secs(5) + MARGIN,
            |_: &Message| Ok(()),
        )
    }
}

use super::protocol::RuntimeError;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_page() {
        let mut w = EtfWriter::new();
        w.map(4);
        w.atom("records").list(1);
        w.map(5);
        w.atom("seq").int(7);
        w.atom("first")
            .binary(b"05:41:45.287 [error] GenServer Shop.Cart terminating");
        w.atom("lines").int(9);
        w.atom("level").atom("error");
        w.atom("state");
        w.map(2);
        w.atom("value").map(1).atom("password");
        w.tuple(3).atom("$iridis").atom("masked").atom("binary");
        w.atom("masked").int(1);
        w.nil();
        w.atom("next").int(7);
        w.atom("dropped").int(0);
        w.atom("running").bool(true);
        let page = decode_log_page(&w.finish()).unwrap();
        assert_eq!(page.next, 7);
        assert!(page.running);
        let r = &page.records[0];
        assert_eq!(r.lines, 9);
        assert_eq!(r.level, "error");
        assert_eq!(r.state.as_ref().map(|s| s.masked), Some(1));
        assert!(encode_log_read(3, 10, Duration::from_millis(500)).len() > 10);
    }
}
