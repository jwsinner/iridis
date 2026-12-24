//! ZED-36: what a terminal tab's processes inherit from the IDE. The IDE is often started
//! from a shell (`SHLVL=1` or more) and with Iridis's own settings (`IRIDIS_*`); a tab's
//! shell must start as a top-level shell with none of them, as a terminal emulator started
//! from the desktop does. The user's other variables are kept.
#![cfg(unix)]
// HOT-OK: test code, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::io::Read;
use std::time::Duration;

use ide_proc::{CommandSpec, StdioMode, Supervisor};
use ide_term::shell;

/// Runs in a child test process started by [`terminal_children_start_without_shlvl_or_ide_settings`]
/// with the IDE-like environment; prints what `env` in a terminal saw.
#[test]
#[ignore = "helper process for terminal_children_start_without_shlvl_or_ide_settings"]
fn terminal_env_helper() {
    if std::env::var_os("IRIDIS_TERM_ENV_HELPER").is_none() {
        return;
    }
    let spec = CommandSpec::new("/usr/bin/env")
        .env("IRIDIS_SET_BY_THE_SPAWN", "kept")
        .stdout(StdioMode::Piped);
    let spec = shell::terminal_env(spec, "0.0.1");
    let sup = Supervisor::new();
    let mut p = sup.spawn(&spec).unwrap();
    let mut out = String::new();
    p.take_stdout().unwrap().read_to_string(&mut out).unwrap();
    p.wait_timeout(Duration::from_secs(10)).unwrap();
    println!("BEGIN-ENV\n{out}END-ENV");
}

#[test]
fn terminal_children_start_without_shlvl_or_ide_settings() {
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args(["--exact", "terminal_env_helper", "--ignored", "--nocapture"])
        .env("IRIDIS_TERM_ENV_HELPER", "1")
        .env("SHLVL", "3")
        .env("IRIDIS_TRUST_FOR_PERF", "1")
        .env("USERS_OWN_VARIABLE", "stays")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let env = text
        .split_once("BEGIN-ENV\n")
        .and_then(|(_, r)| r.split_once("END-ENV"))
        .map(|(e, _)| e)
        .expect("the helper printed the environment");
    let has = |name: &str| env.lines().any(|l| l.starts_with(&format!("{name}=")));
    assert!(!has("SHLVL"), "SHLVL reached the terminal:\n{env}");
    assert!(
        !has("IRIDIS_TRUST_FOR_PERF"),
        "an IDE setting reached the terminal:\n{env}"
    );
    assert!(!has("IRIDIS_TERM_ENV_HELPER"));
    assert!(env.contains("USERS_OWN_VARIABLE=stays\n"), "{env}");
    assert!(env.contains("IRIDIS_SET_BY_THE_SPAWN=kept\n"), "{env}");
    assert!(env.contains("TERM_PROGRAM=Iridis\n"), "{env}");
}
