//! `cargo xtask journeys`, `cargo xtask crash` and `cargo xtask soak` (ticket F-03a; ADRs
//! 0620–0626; `docs/testing/journeys-and-soak.md`).
//!
//! Each drives a real Iridis window: input through gpui-kit's in-process driver
//! (`GPUI_KIT_DRIVER=stdin`: keys, typing and clicks on element ids, as a user's), state
//! through the app's journey probe (`IRIDIS_JOURNEY_STATE`, ADR 0620), and checks on the
//! files, processes and logs the app leaves. The driver needs a debug build with the
//! `driver` feature (`cargo build -p ide-ui --features driver`), which is what `--exe`
//! defaults to building. On Linux without a display a private Xvfb is started (as
//! `perf-e2e` does). Nothing talks to hex.pm: package metadata comes from ide-hex's recorded
//! responses and packages from a local Hex repository ([`hexrepo`]).
//!
//! - **journeys** ([`flows`]): new project → add dependency → test → run → reload → commit;
//!   open a big project → search → rename → format; the failure cockpit; the runtime view.
//! - **crash** ([`crash`]): kill the IDE mid-edit, mid-fetch and mid-generate, kill Expert
//!   and the runtime helper; owned processes must be reaped, unsaved text restored, no
//!   file half-written.
//! - **soak** ([`soak`]): hours of edits, test runs and reloads on `phoenix-with-deps`,
//!   sampling memory, handles, threads and owned processes against a leak threshold.
//!
//! Every run also checks redaction ([`redact`]): secret canaries seeded into the app's
//! environment and the projects must not appear in anything the IDE wrote.

pub mod alpha;
pub mod app;
pub mod crash;
pub mod ending;
pub mod flows;
pub mod hexrepo;
pub mod leaving;
pub mod procs;
pub mod redact;
pub mod resources;
pub mod smaps;
pub mod soak;
pub mod soak_areas;
pub mod text_model;
pub mod trash;
#[cfg(unix)]
pub mod x11;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::perf::e2e::{Xvfb, needs_xvfb};
use crate::util::{self, Res, cargo};
use app::AppSpec;

/// Options shared by the three commands.
pub struct Opts {
    /// Only these journeys or crash cases, or the soak's areas (all when empty).
    pub only: Vec<String>,
    /// The soak's areas to leave out (ADR 1170).
    pub skip: Vec<String>,
    /// A prebuilt app (debug, `--features driver`).
    pub exe: Option<PathBuf>,
    /// Never start Xvfb.
    pub no_xvfb: bool,
    /// Keep the work directory after a pass.
    pub keep: bool,
    /// Where everything goes (default `<target>/journeys/<command>`).
    pub work: Option<PathBuf>,
}

/// What every app run shares: the binary, the display, the local Hex repository and the
/// secret canaries.
pub struct Env {
    pub exe: PathBuf,
    pub work: PathBuf,
    pub display: Option<String>,
    _xvfb: Option<Xvfb>,
    hex: Option<hexrepo::HexRepo>,
    pub canaries: redact::Canaries,
}

impl Env {
    /// Builds (unless `--exe`) and prepares the work directory.
    pub fn new(opts: &Opts, command: &str) -> Res<Env> {
        let work = opts
            .work
            .clone()
            .unwrap_or_else(|| util::target_dir().join("journeys").join(command));
        remove_dir(&work)?;
        std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
        // Canonical: the app canonicalises project roots and the probe reports them so.
        let work = std::fs::canonicalize(&work).map_err(|e| e.to_string())?;
        let exe = match &opts.exe {
            Some(e) => std::fs::canonicalize(e).map_err(|err| format!("{}: {err}", e.display()))?,
            None => build_app()?,
        };
        let xvfb = if !opts.no_xvfb && needs_xvfb() {
            Some(Xvfb::start()?)
        } else {
            None
        };
        let display = xvfb.as_ref().map(|x| x.display.clone());
        if !elixir_on_path() {
            return Err(
                "journeys need Elixir and Erlang on PATH (`. ~/.local/iridis-toolchains/env.sh`)"
                    .into(),
            );
        }
        Ok(Env {
            exe,
            work,
            display,
            _xvfb: xvfb,
            hex: None,
            canaries: redact::Canaries::new(),
        })
    }

    /// Our private Xvfb's pid, when one was started (ADR 1170).
    pub fn xvfb_pid(&self) -> Option<u32> {
        self._xvfb.as_ref().map(Xvfb::pid)
    }

    /// The local Hex repository (built on first use).
    pub fn hex(&mut self) -> Res<&hexrepo::HexRepo> {
        if self.hex.is_none() {
            println!("journeys: building the local Hex repository");
            self.hex = Some(hexrepo::HexRepo::start(&self.work.join("hex"))?);
        }
        Ok(self.hex.as_ref().expect("just set"))
    }

    /// An app spec for a run named `name` (its directory under the work dir), opening
    /// `args` with `cwd`.
    pub fn spec(&self, name: &str, args: Vec<String>, cwd: &Path) -> AppSpec {
        let dir = self.work.join(name);
        let mut env: Vec<(String, String)> = vec![
            (
                "IRIDIS_HEX_RECORDED".into(),
                util::root()
                    .join("crates/ide-hex/tests/data/hex")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("RUST_LOG".into(), "info".into()),
            // Deletes go to a scratch trash, never the user's (ADR 1092; Linux).
            (
                "IRIDIS_TRASH_DIR".into(),
                dir.join("trash").to_string_lossy().into_owned(),
            ),
        ];
        if let Some(h) = &self.hex {
            env.extend(h.env());
        }
        env.extend(self.canaries.env());
        AppSpec {
            exe: self.exe.clone(),
            args,
            cwd: cwd.to_owned(),
            dir,
            env,
            display: self.display.clone(),
        }
    }
}

/// `cargo build -p ide-ui --features driver` (debug: the driver needs debug assertions).
pub fn build_app() -> Res<PathBuf> {
    println!("journeys: building ide-ui (debug, --features driver)");
    let out = cargo()
        .current_dir(util::root())
        .args([
            "build",
            "-p",
            "ide-ui",
            "--bin",
            "iridis",
            "--features",
            "driver",
            "--message-format=json-render-diagnostics",
        ])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo build: {e}"))?;
    if !out.status.success() {
        return Err("building ide-ui failed".into());
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact" && v["target"]["name"] == "iridis")
        .find_map(|v| v["executable"].as_str().map(PathBuf::from))
        .ok_or_else(|| "cargo reported no iridis executable".into())
}

/// Whether an `elixir` executable is on `PATH`.
pub fn elixir_on_path() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let names: &[&str] = if cfg!(windows) {
        &["elixir.bat", "elixir.cmd", "elixir.exe"]
    } else {
        &["elixir"]
    };
    std::env::split_paths(&path).any(|d| names.iter().any(|n| d.join(n).is_file()))
}

/// Removes `dir` if it exists.
pub fn remove_dir(dir: &Path) -> Res<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", dir.display())),
    }
}

/// Copies a project tree, leaving build output (and `deps/` unless `with_deps`) out.
pub fn copy_tree(from: &Path, to: &Path, with_deps: bool) -> Res<()> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let rd = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in rd {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name();
        let skip = match name.to_str() {
            Some("_build" | ".expert" | ".elixir_ls") => true,
            Some("deps") => !with_deps,
            _ => false,
        };
        if skip {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        let ft = e.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            copy_tree(&src, &dst, true)?;
        } else if ft.is_symlink() {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&src).map_err(|e| e.to_string())?;
                std::os::unix::fs::symlink(target, &dst).map_err(|e| e.to_string())?;
            }
        } else {
            std::fs::copy(&src, &dst).map_err(|err| format!("{}: {err}", dst.display()))?;
        }
    }
    Ok(())
}

/// Runs git in `dir` with a fixed identity and no user configuration.
pub fn git(dir: &Path, args: &[&str]) -> Res<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "journey")
        .env("GIT_AUTHOR_EMAIL", "journey@example.invalid")
        .env("GIT_COMMITTER_NAME", "journey")
        .env("GIT_COMMITTER_EMAIL", "journey@example.invalid")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "git {} in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// A fresh git repository with everything committed once.
pub fn git_init(dir: &Path) -> Res<()> {
    git(dir, &["init", "-q", "-b", "main"])?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "fixture"])?;
    Ok(())
}

/// The result of one journey or crash case.
pub struct Outcome {
    pub name: String,
    pub result: Res<()>,
    pub secs: f64,
    pub steps: Vec<String>,
    pub notes: Vec<String>,
}

/// Prints the table and writes `report.md` / `report.json` under the work directory.
pub fn report(env: &Env, title: &str, outcomes: &[Outcome], extra: &str) -> Res<()> {
    let mut md = format!("# {title}\n\n| Case | Result | Time |\n|---|---|---:|\n");
    for o in outcomes {
        let r = match &o.result {
            Ok(()) => "pass".to_owned(),
            Err(e) => format!("**FAIL**: {}", e.replace('|', "\\|").replace('\n', " ")),
        };
        md.push_str(&format!("| {} | {r} | {:.0} s |\n", o.name, o.secs));
    }
    for o in outcomes {
        md.push_str(&format!("\n## {}\n\n", o.name));
        for n in &o.notes {
            md.push_str(&format!("- {n}\n"));
        }
        md.push_str("\n```text\n");
        for s in &o.steps {
            md.push_str(s);
            md.push('\n');
        }
        md.push_str("```\n");
    }
    md.push_str(extra);
    let json = serde_json::json!({
        "title": title,
        "load": load_average(),
        "cases": outcomes.iter().map(|o| serde_json::json!({
            "name": o.name,
            "pass": o.result.is_ok(),
            "error": o.result.as_ref().err(),
            "secs": o.secs,
            "notes": o.notes,
        })).collect::<Vec<_>>(),
    });
    std::fs::write(env.work.join("report.md"), &md).map_err(|e| e.to_string())?;
    std::fs::write(
        env.work.join("report.json"),
        serde_json::to_string_pretty(&json).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    println!("\n{title}");
    for o in outcomes {
        match &o.result {
            Ok(()) => println!("  pass  {:<28} {:>6.0} s", o.name, o.secs),
            Err(e) => println!("  FAIL  {:<28} {:>6.0} s  {e}", o.name, o.secs),
        }
    }
    println!("  report: {}", env.work.join("report.md").display());
    Ok(())
}

/// The 1-minute load average (Unix), for reports.
pub fn load_average() -> Option<f64> {
    if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/loadavg")
            .ok()?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    } else if cfg!(unix) {
        let out = Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .find_map(|w| w.trim_matches(|c| c == '{' || c == '}').parse().ok())
    } else {
        None
    }
}

/// Runs `f` as one case, timing it and catching its error.
pub fn run_case(
    name: &str,
    f: impl FnOnce(&mut Vec<String>, &mut Vec<String>) -> Res<()>,
) -> Outcome {
    println!("\n== {name}");
    let t0 = std::time::Instant::now();
    let mut steps = Vec::new();
    let mut notes = Vec::new();
    let result = f(&mut steps, &mut notes);
    if let Err(e) = &result {
        println!("   FAILED: {e}");
    }
    Outcome {
        name: name.to_owned(),
        result,
        secs: t0.elapsed().as_secs_f64(),
        steps,
        notes,
    }
}

/// Checks that none of `seen` (the app's descendants while it ran) outlived it, except
/// `epmd` (never the IDE's to stop: spec §9.2). Waits up to `grace` for the reaper.
pub fn check_reaped(seen: &[procs::Proc], grace: Duration) -> Res<()> {
    let deadline = std::time::Instant::now() + grace;
    loop {
        let left: Vec<&procs::Proc> = seen
            .iter()
            .filter(|p| !procs::is_epmd(&p.args) && procs::alive(p))
            .collect();
        if left.is_empty() {
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            let names: Vec<String> = left
                .iter()
                .map(|p| format!("{} {}", p.pid, procs::short(&p.args)))
                .collect();
            // Ours to clean up: they descend from the app this harness started.
            for p in &left {
                let _ = procs::kill9(p.pid);
            }
            return Err(format!(
                "{} owned process(es) outlived the IDE: {}",
                left.len(),
                names.join("; ")
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Merges new descendants of `pid` into `seen`.
pub fn track_descendants(pid: u32, seen: &mut Vec<procs::Proc>) {
    for p in procs::descendants(pid) {
        if !seen.iter().any(|s| s.pid == p.pid) {
            seen.push(p);
        }
    }
}
