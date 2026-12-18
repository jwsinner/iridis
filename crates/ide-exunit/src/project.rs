//! The project's own ExUnit formatters, found statically (ADR 0093).
//!
//! `mix test --formatter X` replaces the formatter list: Mix re-applies the command-line
//! options after `test_helper.exs` runs, so a project's
//! `ExUnit.start(formatters: [...])` would be lost when the IDE adds its formatter. The
//! host therefore reads the project's list and passes it back with `--formatter`, so Mix
//! starts exactly the formatters a plain `mix test` would.
//!
//! Recognized, in precedence order (later code wins at run time):
//! 1. `test/test_helper.exs`: a top-level `ExUnit.start(...)` or `ExUnit.configure(...)`
//!    call (starting in column 0) with `formatters: [Alias, ...]`;
//! 2. `config/test.exs`, then `config/config.exs`: a top-level
//!    `config :ex_unit, formatters: [...]` (umbrella apps: the root's `config/`).
//!
//! Anything else that mentions `formatters:` (inside an `if`, a variable, a function call)
//! is reported as [`FormatterSource::Dynamic`]: the IDE then uses `ExUnit.CLIFormatter`,
//! so console output is kept, and the UI can say why the project's own formatters did
//! not run. Nothing here executes project code (works for untrusted projects too).

use std::path::{Path, PathBuf};

/// ExUnit's default formatter.
pub const CLI_FORMATTER: &str = "ExUnit.CLIFormatter";

/// Where the formatter list came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatterSource {
    /// Nothing configured: ExUnit's default.
    Default,
    /// The run's own `--formatter` arguments.
    Arguments,
    /// A literal list in this file at this line.
    File(PathBuf, u32),
    /// Configured in a way that cannot be read without running the project's code; the
    /// IDE falls back to `ExUnit.CLIFormatter`.
    Dynamic(PathBuf, u32),
}

/// The formatters a plain `mix test` would start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFormatters {
    /// Module names, in order.
    pub formatters: Vec<String>,
    /// Where they came from.
    pub source: FormatterSource,
}

/// Finds the formatters a plain `mix test` with `args` would use in `app_dir`. `config_dir`
/// is the project's `config/` (an umbrella app's is usually `../../config`); `None` reads
/// `app_dir/config`.
pub fn detect(app_dir: &Path, config_dir: Option<&Path>, args: &[String]) -> ProjectFormatters {
    let from_args: Vec<String> = args
        .windows(2)
        .filter(|w| w[0] == "--formatter")
        .map(|w| w[1].clone())
        .chain(
            args.iter()
                .filter_map(|a| a.strip_prefix("--formatter=").map(str::to_owned)),
        )
        .collect();
    if !from_args.is_empty() {
        return ProjectFormatters {
            formatters: from_args,
            source: FormatterSource::Arguments,
        };
    }
    let config = config_dir.map_or_else(|| app_dir.join("config"), Path::to_owned);
    let candidates = [
        (app_dir.join("test").join("test_helper.exs"), Kind::Helper),
        (config.join("test.exs"), Kind::Config),
        (config.join("config.exs"), Kind::Config),
    ];
    for (path, kind) in candidates {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(found) = scan(&text, kind) {
            return match found {
                Found::Literal(list, line) => ProjectFormatters {
                    formatters: list,
                    source: FormatterSource::File(path, line),
                },
                Found::Dynamic(line) => ProjectFormatters {
                    formatters: vec![CLI_FORMATTER.to_owned()],
                    source: FormatterSource::Dynamic(path, line),
                },
            };
        }
    }
    ProjectFormatters {
        formatters: vec![CLI_FORMATTER.to_owned()],
        source: FormatterSource::Default,
    }
}

/// For an umbrella run from the root: the union of every app's formatters (Mix applies one
/// command line to all apps; a formatter module missing from an app is skipped by ExUnit).
pub fn detect_umbrella(root: &Path, apps: &[PathBuf], args: &[String]) -> ProjectFormatters {
    let mut out: Option<ProjectFormatters> = None;
    for app in apps {
        let f = detect(app, Some(&root.join("config")), args);
        match &mut out {
            None => out = Some(f),
            Some(acc) => {
                for m in f.formatters {
                    if !acc.formatters.contains(&m) {
                        acc.formatters.push(m);
                    }
                }
                if matches!(acc.source, FormatterSource::Default) {
                    acc.source = f.source;
                }
            }
        }
    }
    out.unwrap_or_else(|| detect(root, None, args))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Helper,
    Config,
}

enum Found {
    Literal(Vec<String>, u32),
    Dynamic(u32),
}

/// The last `formatters:` occurrence in `text` that is not in a comment or string, as a
/// literal list if it is in a recognized top-level statement.
fn scan(text: &str, kind: Kind) -> Option<Found> {
    let mut found = None;
    let mut statement_start: Option<(usize, bool)> = None; // (byte offset, recognized)
    let mut line_no = 1u32;
    let mut at_line_start = true;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if at_line_start && b != b'\n' {
            at_line_start = false;
            if !b.is_ascii_whitespace() && b != b'#' && b != b')' && b != b']' && b != b'}' {
                // A new top-level statement starts in column 0.
                let rest = &text[i..];
                let recognized = match kind {
                    Kind::Helper => {
                        rest.starts_with("ExUnit.start(") || rest.starts_with("ExUnit.configure(")
                    }
                    Kind::Config => rest.starts_with("config :ex_unit,"),
                };
                statement_start = Some((i, recognized));
            }
        }
        match b {
            b'\n' => {
                line_no += 1;
                at_line_start = true;
                i += 1;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b'\n' {
                        line_no += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'f' if text[i..].starts_with("formatters:") && (i == 0 || !is_ident(bytes[i - 1])) => {
                let recognized = statement_start.is_some_and(|(_, r)| r);
                let list = if recognized {
                    literal_list(&text[i + "formatters:".len()..])
                } else {
                    None
                };
                found = Some(match list {
                    Some(l) => Found::Literal(l, line_no),
                    None => Found::Dynamic(line_no),
                });
                i += "formatters:".len();
            }
            _ => i += 1,
        }
    }
    found
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `[A.B, C]` (whitespace, newlines and a trailing comma allowed) → `["A.B", "C"]`.
fn literal_list(s: &str) -> Option<Vec<String>> {
    let s = s.trim_start();
    let inner = s.strip_prefix('[')?;
    let end = inner.find(']')?;
    let mut out = Vec::new();
    for item in inner[..end].split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let alias = item.split('.').all(|seg| {
            let mut c = seg.chars();
            c.next().is_some_and(|f| f.is_ascii_uppercase())
                && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        });
        if !alias {
            return None;
        }
        out.push(item.to_owned());
    }
    if out.is_empty() { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(text: &str, kind: Kind) -> Option<Vec<String>> {
        match scan(text, kind)? {
            Found::Literal(l, _) => Some(l),
            Found::Dynamic(_) => None,
        }
    }

    #[test]
    fn literal_lists_in_top_level_calls() {
        let h = "ExUnit.start(\n  formatters: [ExUnit.CLIFormatter, Notify.CountingFormatter],\n  exclude: [:x]\n)\n";
        assert_eq!(
            lit(h, Kind::Helper).unwrap(),
            vec!["ExUnit.CLIFormatter", "Notify.CountingFormatter"]
        );
        let h2 = "ExUnit.start()\nExUnit.configure(formatters: [JUnitFormatter,\n ExUnit.CLIFormatter,])\n";
        assert_eq!(
            lit(h2, Kind::Helper).unwrap(),
            vec!["JUnitFormatter", "ExUnit.CLIFormatter"]
        );
        let c = "import Config\nconfig :ex_unit, formatters: [A.B]\n";
        assert_eq!(lit(c, Kind::Config).unwrap(), vec!["A.B"]);
    }

    #[test]
    fn conditional_or_computed_lists_are_dynamic() {
        for h in [
            "if System.get_env(\"CI\") do\n  ExUnit.configure(formatters: [JUnitFormatter])\nend\nExUnit.start()\n",
            "if ci?, do: ExUnit.configure(formatters: [JUnitFormatter])\n",
            "ExUnit.start(formatters: formatters())\n",
        ] {
            assert!(
                matches!(scan(h, Kind::Helper), Some(Found::Dynamic(_))),
                "{h}"
            );
        }
    }

    #[test]
    fn comments_and_strings_are_ignored() {
        let h = "# ExUnit.start(formatters: [X])\nIO.puts(\"formatters: [Y]\")\nExUnit.start()\n";
        assert!(scan(h, Kind::Helper).is_none());
    }

    #[test]
    fn arguments_win() {
        let f = detect(
            Path::new("/nonexistent"),
            None,
            &["--formatter".into(), "A".into(), "--formatter=B".into()],
        );
        assert_eq!(f.formatters, vec!["A", "B"]);
        assert_eq!(f.source, FormatterSource::Arguments);
        let d = detect(Path::new("/nonexistent"), None, &[]);
        assert_eq!(d.formatters, vec![CLI_FORMATTER]);
        assert_eq!(d.source, FormatterSource::Default);
    }
}
