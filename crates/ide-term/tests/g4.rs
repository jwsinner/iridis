//! G4 against a real toolchain (ticket C-06): a run configuration (`iex -S mix` with
//! `env`, a session secret and `cwd`) starts in a PTY through the trust token, the terminal
//! shows the prompt, the session sees the right environment, application and directory, a
//! raised error's stack frame resolves to the workspace file and line, and stopping leaves
//! no owned process.
//!
//! Ignored by default (needs Elixir on `PATH`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-term --test g4 -- --ignored --nocapture
//! ```

// HOT-OK: test code formats paths; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_mix::run_config::{
    Command, EnvValue, EnvVar, RunConfig, RunConfigs, SessionSecrets, command_spec, file_for,
};
use ide_mix::toolchain::{Request, resolve};
use ide_mix::{ToolKind, TrustStore};
use ide_proc::{PtySize, StopOptions, Supervisor};
use ide_term::emu::{Emu, Frame, Size};
use ide_term::links::{self, Origin, Roots};
use ide_term::session::Session;
use ide_term::shell;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn screen(s: &Session) -> Vec<String> {
    let mut f = Frame::default();
    s.emu().lock().snapshot(&mut f);
    f.rows.iter().map(|r| r.text.clone()).collect()
}

fn wait_for(s: &Session, what: &str, t: Duration) -> Vec<String> {
    let t0 = Instant::now();
    loop {
        let rows = screen(s);
        if rows.iter().any(|r| r.contains(what)) {
            return rows;
        }
        assert!(
            t0.elapsed() < t && !s.ended(),
            "timed out waiting for {what:?}; screen:\n{}",
            rows.join("\n")
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn run_config_iex_session_env_links_and_clean_stop() {
    if std::env::var("IRIDIS_ELIXIR_TESTS").ok().as_deref() != Some("1") {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
        return;
    }
    let dir = Dir(std::env::temp_dir().join(format!("iridis-g4-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    // An umbrella, so the configuration's `cwd` (`apps/g4`) matters.
    let app = dir.0.join("apps/g4");
    std::fs::create_dir_all(app.join("lib")).unwrap();
    std::fs::write(
        dir.0.join("mix.exs"),
        "defmodule G4Umbrella.MixProject do\n  use Mix.Project\n  \
         def project, do: [apps_path: \"apps\", version: \"0.1.0\"]\nend\n",
    )
    .unwrap();
    std::fs::write(
        app.join("mix.exs"),
        "defmodule G4.MixProject do\n  use Mix.Project\n  \
         def project, do: [app: :g4, version: \"0.1.0\", build_path: \"../../_build\", \
         deps_path: \"../../deps\", lockfile: \"../../mix.lock\"]\nend\n",
    )
    .unwrap();
    std::fs::write(
        app.join("lib/g4.ex"),
        "defmodule G4 do\n  def boom do\n    raise \"g4 boom\"\n  end\nend\n",
    )
    .unwrap();
    let root = std::fs::canonicalize(&dir.0).unwrap();

    let mut store = TrustStore::in_memory();
    let token = store.trust(&root, None).unwrap();
    let sup = Supervisor::new();
    let tc = resolve(&sup, &Request::trusted(&token));
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());

    let cfg = RunConfig {
        name: "G4 IEx".into(),
        command: Command::Iex { args: vec![] },
        cwd: Some("apps/g4".into()),
        env: vec![
            EnvVar {
                name: "MIX_ENV".into(),
                value: EnvValue::Plain("test".into()),
            },
            EnvVar {
                name: "G4_VAR".into(),
                value: EnvValue::Plain("plain-value".into()),
            },
            EnvVar {
                name: "G4_TOKEN".into(),
                value: EnvValue::Secret,
            },
        ],
    };
    let mut secrets = SessionSecrets::default();
    assert!(
        command_spec(&cfg, &root, &tc, &secrets).is_err(),
        "secret missing"
    );
    secrets.set(&cfg.name, "G4_TOKEN", "s3cret".into());
    let spec = command_spec(&cfg, &root, &tc, &secrets).unwrap();
    let spec = shell::terminal_env(spec, "test");
    // The saved configuration has the secret's name, never its value.
    let data = root.join("_iridis_data");
    let file = file_for(&data, &root);
    RunConfigs {
        configs: vec![cfg.clone()],
    }
    .save(&file, &root)
    .unwrap();
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(
        saved.contains("G4_TOKEN") && !saved.contains("s3cret"),
        "{saved}"
    );

    let size = Size::new(30, 120);
    let mut pty = token
        .spawn_pty(
            &sup,
            &spec,
            PtySize {
                rows: 30,
                cols: 120,
            },
        )
        .unwrap();
    let session = Session::start(
        pty.take_reader().unwrap(),
        Some(Box::new(pty.writer().unwrap())),
        Emu::new(size, 10_000),
        Arc::new(|| {}),
        None,
    );
    wait_for(&session, "iex(1)>", Duration::from_secs(120));
    session.send(
        b"IO.puts(Enum.join([\"G4\", System.get_env(\"G4_VAR\"), System.get_env(\"G4_TOKEN\"), Mix.env(), Path.basename(File.cwd!()), Mix.Project.config()[:app]], \"|\"))\r"
            .to_vec(),
    );
    let rows = wait_for(&session, "G4|", Duration::from_secs(30));
    let line = rows.iter().find(|r| r.starts_with("G4|")).unwrap();
    assert_eq!(line, "G4|plain-value|s3cret|test|g4|g4");

    // A stack frame in IEx output resolves to the workspace file and line.
    session.send(b"G4.boom()\r".to_vec());
    let rows = wait_for(&session, "lib/g4.ex:3", Duration::from_secs(30));
    let roots = Roots::for_project(
        &root,
        &root.join("apps/g4"),
        None,
        tc.tool(ToolKind::Elixir).map(|t| t.path.as_path()),
        tc.tool(ToolKind::Erl).map(|t| t.path.as_path()),
    );
    let mut found = Vec::new();
    let mut targets = Vec::new();
    for r in &rows {
        found.clear();
        links::find(r, &mut found);
        for l in &found {
            if let Some(t) = links::resolve(r, l, &roots, &|p| p.is_file()) {
                targets.push(t);
            }
        }
    }
    let ws = targets
        .iter()
        .find(|t| t.origin == Origin::Workspace)
        .unwrap_or_else(|| panic!("no workspace frame in {rows:#?}"));
    assert_eq!(ws.path, root.join("apps/g4/lib/g4.ex"));
    assert_eq!(ws.line, 3);
    eprintln!("resolved: {targets:#?}");

    // Stop: nothing owned remains.
    let report = pty.stop(StopOptions::default()).unwrap();
    assert!(report.remaining.is_empty(), "{:?}", report.remaining);
    assert!(pty.process().live_processes().unwrap().is_empty());
    let t0 = Instant::now();
    while !session.ended() {
        assert!(
            t0.elapsed() < Duration::from_secs(10),
            "the PTY never closed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!(
        "stopped: {:?} in {:?}",
        report.terminated_by, report.elapsed
    );
}
