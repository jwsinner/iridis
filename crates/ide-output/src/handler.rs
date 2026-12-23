//! Records from the helper's Logger handler (instrumented runs; ADRs 0797–0799), in the
//! form [`Output::push_record`](crate::Output::push_record) matches against lines.

use ide_runtime::helper::TermPart;
use ide_runtime::helper::log::LogRecord;

use crate::entry::Level;

/// One Logger event as the console printed it.
#[derive(Clone, Debug)]
pub struct Record {
    /// The first line, cleaned like the console's (ANSI dropped, tabs expanded).
    pub first: String,
    /// The number of lines.
    pub lines: u32,
    /// The level.
    pub level: Level,
    /// `request_id` metadata.
    pub request_id: Option<String>,
    /// `application` metadata.
    pub application: Option<String>,
    /// `mfa`'s module, as Elixir writes it (`Shop.Cart`).
    pub module: Option<String>,
    /// `file` and `line` metadata.
    pub file: Option<(String, u32)>,
    /// The process, as text.
    pub pid: Option<String>,
    /// A crash report's state (bounded, masked by the helper).
    pub state: Option<TermPart>,
    /// A crash report's last message.
    pub last_message: Option<TermPart>,
}

impl Record {
    /// A record from the helper's answer.
    pub fn from_log(r: LogRecord) -> Record {
        let mut first = String::new();
        let mut s = crate::clean::Splitter::new();
        s.push(r.first.as_bytes(), |l| first = l.to_owned());
        if let Some(l) = s.finish() {
            first = l;
        }
        Record {
            first,
            lines: r.lines.max(1),
            level: Level::parse(&r.level).unwrap_or(Level::Info),
            request_id: r.request_id,
            application: r.application,
            module: r
                .module
                .map(|m| m.strip_prefix("Elixir.").map(str::to_owned).unwrap_or(m)),
            file: r.file,
            pid: r.pid,
            state: r.state,
            last_message: r.last_message,
        }
    }

    /// A record for tests: first line, line count, level.
    pub fn new(first: &str, lines: u32, level: Level) -> Record {
        Record {
            first: first.to_owned(),
            lines,
            level,
            request_id: None,
            application: None,
            module: None,
            file: None,
            pid: None,
            state: None,
            last_message: None,
        }
    }
}
