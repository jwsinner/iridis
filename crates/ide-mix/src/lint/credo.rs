//! Credo's JSON output (`mix credo --format json`; Credo 1.7's
//! `Credo.CLI.Output.Formatter.JSON`, MIT: read for the field names only).
//!
//! The JSON is one pretty-printed object, `{"issues": [{check, category, filename,
//! line_no, column, column_end, trigger, message, priority, scope}]}`, printed after
//! whatever Mix printed first (compiling dependencies on a first run). [`parse`] finds the
//! object at the start of a line and reads it; anything else on stdout is ignored.

use std::path::Path;

use serde::Deserialize;

use super::{Issue, IssueKind, Level, absolute};

/// Credo's categories (`mix credo categories`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Consistency: the same thing done the same way across the code.
    Consistency,
    /// Software design: abstractions, FIXME/TODO tags.
    Design,
    /// Code readability.
    Readability,
    /// Refactoring opportunities.
    Refactor,
    /// Warnings: likely bugs.
    Warning,
    /// A category this version does not know (a custom check's).
    Other,
}

impl Category {
    /// Every category, in Credo's order.
    pub const ALL: [Category; 6] = [
        Category::Consistency,
        Category::Design,
        Category::Readability,
        Category::Refactor,
        Category::Warning,
        Category::Other,
    ];

    /// From Credo's name.
    pub fn from_name(s: &str) -> Category {
        match s {
            "consistency" => Category::Consistency,
            "design" => Category::Design,
            "readability" => Category::Readability,
            "refactor" => Category::Refactor,
            "warning" => Category::Warning,
            _ => Category::Other,
        }
    }

    /// The label in Problems' filter (Title Case).
    pub fn label(self) -> &'static str {
        match self {
            Category::Consistency => "Consistency",
            Category::Design => "Design",
            Category::Readability => "Readability",
            Category::Refactor => "Refactor",
            Category::Warning => "Warning",
            Category::Other => "Other",
        }
    }
}

/// Credo's priority names (`Credo.Priority.to_atom/1`: above 19 `higher`, 10–19 `high`,
/// 0–9 `normal`, −10 to −1 `low`, below −10 `ignore`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Above 19.
    Higher,
    /// 10 to 19.
    High,
    /// 0 to 9.
    Normal,
    /// −10 to −1.
    Low,
    /// Below −10 (shown only when `.credo.exs` asks for everything).
    Ignore,
}

impl Priority {
    /// Every priority, highest first.
    pub const ALL: [Priority; 5] = [
        Priority::Higher,
        Priority::High,
        Priority::Normal,
        Priority::Low,
        Priority::Ignore,
    ];

    /// The name of Credo's number.
    pub fn of(n: i32) -> Priority {
        match n {
            20.. => Priority::Higher,
            10..=19 => Priority::High,
            0..=9 => Priority::Normal,
            -10..=-1 => Priority::Low,
            _ => Priority::Ignore,
        }
    }

    /// The label (Title Case).
    pub fn label(self) -> &'static str {
        match self {
            Priority::Higher => "Higher",
            Priority::High => "High",
            Priority::Normal => "Normal",
            Priority::Low => "Low",
            Priority::Ignore => "Ignore",
        }
    }
}

/// Why Credo's output could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredoError {
    /// No JSON object with `issues` on stdout (Credo failed before printing it: a broken
    /// `.credo.exs`, a compile error in a dependency).
    NoResult,
    /// The output did not fit the retained buffer.
    Truncated,
    /// The JSON did not have the expected shape.
    Decode(String),
}

impl std::fmt::Display for CredoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoResult => f.write_str("Credo printed no result"),
            Self::Truncated => f.write_str("Credo's output was too large to read"),
            Self::Decode(e) => write!(f, "unexpected Credo output: {e}"),
        }
    }
}

impl std::error::Error for CredoError {}

#[derive(Deserialize)]
struct Out {
    issues: Vec<OutIssue>,
}

#[derive(Deserialize)]
struct OutIssue {
    check: String,
    #[serde(default)]
    category: String,
    filename: String,
    line_no: Option<u32>,
    column: Option<u32>,
    column_end: Option<u32>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    priority: Option<serde_json::Number>,
}

/// The issues in Credo's stdout, files made absolute against `cwd` (where it ran).
pub fn parse(stdout: &[u8], cwd: &Path) -> Result<Vec<Issue>, CredoError> {
    let mut last_err = None;
    for start in object_starts(stdout) {
        let mut it = serde_json::Deserializer::from_slice(&stdout[start..]).into_iter::<Out>();
        match it.next() {
            Some(Ok(out)) => return Ok(out.issues.into_iter().map(|i| issue(i, cwd)).collect()),
            Some(Err(e)) if e.is_data() => last_err = Some(CredoError::Decode(e.to_string())),
            Some(Err(e)) if e.is_eof() => last_err = Some(CredoError::Truncated),
            _ => {}
        }
    }
    Err(last_err.unwrap_or(CredoError::NoResult))
}

/// Offsets of lines that start with `{` and mention `"issues"` soon after.
fn object_starts(b: &[u8]) -> impl Iterator<Item = usize> + '_ {
    (0..b.len()).filter(move |&i| {
        b[i] == b'{'
            && (i == 0 || b[i - 1] == b'\n')
            && b[i..b.len().min(i + 64)]
                .windows(8)
                .any(|w| w == b"\"issues\"")
    })
}

fn issue(i: OutIssue, cwd: &Path) -> Issue {
    let category = Category::from_name(&i.category);
    let priority = i
        .priority
        .as_ref()
        .and_then(|n| n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)))
        .unwrap_or(0)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    let level = if category == Category::Warning || priority >= 10 {
        Level::Warning
    } else {
        Level::Info
    };
    Issue {
        path: absolute(cwd, &i.filename),
        line: i.line_no.unwrap_or(1).max(1),
        column: i.column.filter(|&c| c > 0),
        column_end: i.column_end.filter(|&c| c > 0),
        span: None,
        offsets: None,
        message: i.message,
        level,
        kind: IssueKind::Credo {
            check: i.check.trim_start_matches("Elixir.").to_owned(),
            category,
            priority,
        },
        fixes: Vec::new(),
    }
}
