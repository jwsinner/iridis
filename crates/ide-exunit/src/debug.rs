//! "Debug test" runs (DBG-08; ADRs 0610-0612).
//!
//! A debug run is the same `mix test` as a run, with three differences, all in the
//! environment and arguments the runner builds:
//!
//! - the VM starts with `+D` (the debugger, OTP 29+) and the runtime helper
//!   (`-s iridis_helper start`, its channel variables), so a
//!   [`DebugSession`](../../ide_debug/session/struct.DebugSession.html) attaches as to any
//!   debugged VM;
//! - `IRIDIS_EXUNIT_DEBUG` names the run's test files: the formatter's boot installs a
//!   compiler tracer that keeps the bytecode of the test modules compiled from them (they
//!   have no `.beam`) and its `init` holds the run until the IDE's breakpoints are armed
//!   (ADRs 0610, 0611);
//! - `--trace`, which turns ExUnit's per-test timeout off while a test is paused
//!   (ADR 0612).
//!
//! The IDE's flags go after the user's `ERL_AFLAGS` (`+D` first); both boot hooks restore the
//! user's value, so processes the tests start do not inherit any of it.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use ide_runtime::helper::{self as helper, HelperDist};

use crate::formatter::{self, InjectError};

/// The variable naming a debug run's test files (one per line, as the command names them).
pub const FILES_VAR: &str = "IRIDIS_EXUNIT_DEBUG";

/// What a debug run adds to a run ([`RunOptions::debug`](crate::RunOptions::debug)).
#[derive(Clone, Debug)]
pub struct DebugRun {
    /// The runtime helper to load (`HelperDist::install`).
    pub helper: HelperDist,
    /// The helper channel's variables (`RuntimeListener::env_vars`): the IDE accepts the
    /// helper's connection on that listener and binds a debug session to it in test-run
    /// mode (`DebugSession::bind_test_run`).
    pub channel_env: Vec<(String, String)>,
}

/// The test files a `mix test` argument list names (locations without their `:line`
/// suffixes), in order, without duplicates. Options and their values are skipped.
pub fn test_files(args: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut skip_value = false;
    for a in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if a.starts_with('-') {
            // `--only x`, `--seed 1`, …: the next argument is the option's value unless
            // the option is a flag or carries it (`--seed=1`).
            skip_value = takes_value(a);
            continue;
        }
        let file = strip_lines(a);
        if file.ends_with(".exs") && !out.iter().any(|f| f == file) {
            out.push(file.to_owned());
        }
    }
    out
}

/// `path:1:2` → `path` (only all-digit suffixes go, so `C:\x.exs` keeps its drive).
fn strip_lines(a: &str) -> &str {
    let mut s = a;
    while let Some(i) = s.rfind(':') {
        let tail = &s[i + 1..];
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            s = &s[..i];
        } else {
            break;
        }
    }
    s
}

fn takes_value(opt: &str) -> bool {
    if opt.contains('=') {
        return false;
    }
    matches!(
        opt,
        "--only"
            | "--exclude"
            | "--include"
            | "--seed"
            | "--timeout"
            | "--max-cases"
            | "--max-failures"
            | "--max-requires"
            | "--formatter"
            | "--partitions"
            | "--slowest"
            | "--slowest-modules"
            | "--repeat-until-failure"
            | "--name-pattern"
            | "--warnings-as-errors-exit-status"
            | "--color-scheme"
            | "--export-coverage"
            | "--cover-dir"
    )
}

/// `args` with `--trace` added once (ExUnit's timeouts are off under `--trace`).
pub fn with_trace(args: &mut Vec<String>) {
    if !args.iter().any(|a| a == "--trace") {
        args.push("--trace".to_owned());
    }
}

/// The environment of a debug run: `ERL_AFLAGS` with `+D`, the helper and the formatter
/// after the user's flags (`existing`), both restore variables holding the user's value,
/// and [`FILES_VAR`]. Add the formatter's and the helper's channel variables separately.
pub fn injection_env(
    helper_dist: &HelperDist,
    formatter_ebin: &Path,
    existing: Option<&OsStr>,
    files: &[String],
) -> Result<Vec<(OsString, OsString)>, InjectError> {
    let user = match existing {
        Some(v) if !v.is_empty() => Some(v.to_str().ok_or(InjectError::NotUnicode)?),
        _ => None,
    };
    let mut flags = String::with_capacity(64);
    if !user.is_some_and(|u| u.split_whitespace().any(|f| f == "+D")) {
        flags.push_str("+D");
    }
    if let Some(u) = user {
        if !flags.is_empty() {
            flags.push(' ');
        }
        flags.push_str(u);
    }
    let with_helper =
        helper::injection_env(helper_dist, Some(OsStr::new(&flags))).map_err(|e| match e {
            helper::InjectError::Unquotable(p) => InjectError::Unquotable(p),
            helper::InjectError::NotUnicode => InjectError::NotUnicode,
        })?;
    let mut env = formatter::injection_env(formatter_ebin, Some(&with_helper[0].1))?;
    // Both boot hooks put the user's own value back (or unset it).
    let restore: OsString = match user {
        Some(u) => {
            let mut r = String::with_capacity(u.len() + 1);
            r.push('1');
            r.push_str(u);
            r.into()
        }
        None => "0".into(),
    };
    for (k, v) in env.iter_mut() {
        if k == formatter::RESTORE_VAR {
            *v = restore.clone();
        }
    }
    env.push((helper::RESTORE_VAR.into(), restore));
    env.push((FILES_VAR.into(), files.join("\n").into()));
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn files_of_locations_and_options() {
        assert_eq!(
            test_files(&s(&[
                "test/a_test.exs:12",
                "--only",
                "x.exs",
                "test/b_test.exs:3:9",
                "--seed=0",
                "test/a_test.exs",
                "test/support",
                "C:\\p\\c_test.exs:4",
                "--trace",
                "test/d_test.exs",
            ])),
            s(&[
                "test/a_test.exs",
                "test/b_test.exs",
                "C:\\p\\c_test.exs",
                "test/d_test.exs"
            ])
        );
    }

    #[test]
    fn trace_once() {
        let mut a = s(&["t.exs:1"]);
        with_trace(&mut a);
        with_trace(&mut a);
        assert_eq!(a, s(&["t.exs:1", "--trace"]));
    }

    #[test]
    fn env_puts_d_first_and_restores_the_users_value() {
        let h = HelperDist::from_ebin("/h/ebin");
        let files = s(&["test/a_test.exs", "test/b_test.exs"]);
        let env = injection_env(&h, Path::new("/f/ebin"), None, &files).unwrap();
        let get = |k: &str| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.to_str().unwrap().to_owned())
                .unwrap()
        };
        assert_eq!(
            get("ERL_AFLAGS"),
            "+D -pa \"/h/ebin\" -s iridis_helper start -pa \"/f/ebin\" \
             -s Elixir.Iridis.ExUnit.Boot start"
        );
        assert_eq!(get(formatter::RESTORE_VAR), "0");
        assert_eq!(get(helper::RESTORE_VAR), "0");
        assert_eq!(get(FILES_VAR), "test/a_test.exs\ntest/b_test.exs");

        let env = injection_env(
            &h,
            Path::new("/f/ebin"),
            Some(OsStr::new("+S 2")),
            &files[..1],
        )
        .unwrap();
        let get = |k: &str| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.to_str().unwrap().to_owned())
                .unwrap()
        };
        assert!(get("ERL_AFLAGS").starts_with("+D +S 2 -pa "));
        assert_eq!(get(formatter::RESTORE_VAR), "1+S 2");
        assert_eq!(get(helper::RESTORE_VAR), "1+S 2");

        // `+D` already there: not twice.
        let env = injection_env(&h, Path::new("/f"), Some(OsStr::new("+D")), &[]).unwrap();
        assert!(env[0].1.to_str().unwrap().starts_with("+D -pa \"/h/ebin\""));
    }
}
