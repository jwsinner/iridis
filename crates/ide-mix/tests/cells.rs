//! A-08 acceptance tests against a real Elixir/OTP toolchain on `PATH`.
//!
//! Ignored by default so CI jobs without a BEAM toolchain stay green. The CI `toolchain`
//! matrix installs one cell per job and runs:
//!
//! ```sh
//! IRIDIS_CELL=elixir-1.20/otp-29 cargo test -p ide-mix --test cells -- --ignored --nocapture
//! IRIDIS_CELL=outside            cargo test -p ide-mix --test cells -- --ignored --nocapture
//! ```
//!
//! `IRIDIS_CELL` names a cell of `capabilities/matrix.toml`; the doctor must report exactly
//! the versions listed under `[window.tested."<cell>"]` (or `[window.outside]`, which must be
//! reported as outside the window with a reason). Locally, `IRIDIS_ELIXIR_TESTS=1` runs the
//! same checks without pinning versions:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test cells -- --ignored --nocapture
//! ```
//!
//! The mise test additionally needs `IRIDIS_MISE_TESTS=1`, mise on `PATH` (or in
//! `~/.local/bin`) and mise installs of Elixir 1.19 and Erlang 28.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::toolchain::{Method, Request, Trust, VersionSource, resolve};
use ide_mix::{ProblemKind, ToolKind, TrustStore, WindowStatus};
use ide_proc::{StopOptions, Supervisor};

/// What the environment says to expect.
enum Expect {
    /// Not enabled: skip.
    Skip,
    /// Any toolchain (local run).
    Any,
    /// This cell, with these exact versions.
    Cell {
        id: String,
        elixir: String,
        otp: String,
    },
    /// The out-of-window toolchain.
    Outside { elixir: String, otp: String },
}

fn matrix() -> toml::Table {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../capabilities/matrix.toml"
    );
    std::fs::read_to_string(p).unwrap().parse().unwrap()
}

fn pinned(t: &toml::Value) -> (String, String) {
    (
        t["elixir"].as_str().unwrap().to_owned(),
        t["otp"].as_str().unwrap().to_owned(),
    )
}

fn expect() -> Expect {
    match std::env::var("IRIDIS_CELL") {
        Ok(c) if c == "outside" => {
            let (elixir, otp) = pinned(&matrix()["window"]["outside"]);
            Expect::Outside { elixir, otp }
        }
        Ok(c) if !c.is_empty() => {
            let m = matrix();
            let t = m["window"]["tested"]
                .get(&c)
                .unwrap_or_else(|| panic!("IRIDIS_CELL={c} is not in capabilities/matrix.toml"));
            let (elixir, otp) = pinned(t);
            Expect::Cell { id: c, elixir, otp }
        }
        _ if std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1") => Expect::Any,
        _ => {
            eprintln!("skipped: set IRIDIS_CELL or IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
            Expect::Skip
        }
    }
}

#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_CELL or IRIDIS_ELIXIR_TESTS=1"]
fn doctor_reports_the_installed_cell() {
    let exp = expect();
    if matches!(exp, Expect::Skip) {
        return;
    }
    let sup = Supervisor::new();
    let t0 = Instant::now();
    let tc = resolve(&sup, &Request::no_project());
    println!("{}", tc.diagnostic_text());
    println!("trusted resolve: {:?}", t0.elapsed());

    let ex = tc.elixir.as_ref().expect("elixir resolved");
    assert!(tc.mix.is_some() && tc.iex.is_some() && tc.erl.is_some());
    if cfg!(windows) {
        let ext = ex.path.extension().and_then(|e| e.to_str()).unwrap_or("");
        assert!(
            ext.eq_ignore_ascii_case("bat"),
            "elixir.bat via PATHEXT: {}",
            ex.path.display()
        );
    }
    assert_eq!(tc.versions.source, VersionSource::Runtime, "probe ran");
    assert_eq!(tc.spawned as u64, sup.spawn_attempts());
    let elixir = tc.versions.elixir.as_ref().unwrap().to_string();
    let otp = tc.versions.otp.as_ref().unwrap().full.clone();
    assert_eq!(
        tc.versions.elixir_otp,
        Some(tc.versions.otp.as_ref().unwrap().major)
    );
    assert!(
        !tc.problems
            .iter()
            .any(|p| p.kind == ProblemKind::Broken(ToolKind::Elixir)),
        "{}",
        tc.diagnostic_text()
    );

    match &exp {
        Expect::Cell {
            id,
            elixir: e,
            otp: o,
        } => {
            assert_eq!((&elixir, &otp), (e, o), "doctor versions for {id}");
            match &tc.window {
                WindowStatus::Inside(c) => assert_eq!(&c.id(), id),
                w => panic!("{id} not inside the window: {w:?}"),
            }
            assert_eq!(tc.versions.json, Some(true), "JSON module in {id}");
            assert!(tc.is_usable(), "{}", tc.diagnostic_text());
        }
        Expect::Outside { elixir: e, otp: o } => {
            assert_eq!((&elixir, &otp), (e, o));
            let WindowStatus::Outside { reason } = &tc.window else {
                panic!("{:?}", tc.window)
            };
            let minor = e.rsplit_once('.').unwrap().0;
            assert!(
                reason.contains(&format!("Elixir {minor} is older")),
                "{reason}"
            );
            let p = &tc.problems[0];
            assert_eq!(p.kind, ProblemKind::OutsideWindow);
            assert!(p.message.contains("fallback mode"));
            assert!(!tc.is_usable());
        }
        Expect::Any | Expect::Skip => {}
    }

    // Untrusted: same answer from files alone, and nothing spawned.
    let sup2 = Supervisor::new();
    let t0 = Instant::now();
    let st = resolve(&sup2, &Request::new(None, Trust::Untrusted));
    println!("untrusted resolve: {:?}", t0.elapsed());
    assert_eq!(sup2.spawn_attempts(), 0);
    assert_eq!(st.versions.source, VersionSource::Static);
    assert_eq!(st.elixir.as_ref().unwrap().path, ex.path);
    assert_eq!(st.versions.elixir.as_ref().unwrap().to_string(), elixir);
    assert_eq!(
        st.versions.otp.as_ref().unwrap().full,
        otp,
        "static OTP version"
    );
    assert_eq!(st.versions.erts, tc.versions.erts, "static ERTS version");
    assert_eq!(st.window, tc.window);
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

fn temp_project(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ide-mix-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    write(
        &d.join("mix.exs"),
        "defmodule LockProbe.MixProject do\n  use Mix.Project\n  def project, do: [app: :lock_probe, version: \"0.1.0\"]\nend\n",
    );
    write(
        &d.join("lib/slow.ex"),
        "defmodule Slow do\n  Process.sleep(3000)\n  def hi, do: :hi\nend\n",
    );
    d
}

/// MX-05: two concurrent `mix compile` runs on one build path; the second must wait for the
/// first (Mix's build lock) and say so on stderr.
#[test]
#[ignore = "needs Elixir/OTP on PATH and IRIDIS_CELL or IRIDIS_ELIXIR_TESTS=1"]
fn mix_locks_concurrent_compilation() {
    let exp = expect();
    if matches!(exp, Expect::Skip | Expect::Outside { .. }) {
        return;
    }
    let sup = Supervisor::new();
    let tc = resolve(&sup, &Request::no_project());
    let dir = temp_project("mixlock");
    let spec = || {
        tc.command(ToolKind::Mix)
            .unwrap()
            .arg("compile")
            .cwd(&dir)
            .env("MIX_ENV", "dev")
    };
    let t0 = Instant::now();
    let mut a = sup.spawn(&spec()).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let mut b = sup.spawn(&spec()).unwrap();
    let read = |p: &mut ide_proc::OwnedProcess| {
        let mut out = p.take_stdout().unwrap();
        let mut err = p.take_stderr().unwrap();
        std::thread::spawn(move || {
            let mut s = String::new();
            let mut e = String::new();
            use std::io::Read;
            let _ = out.read_to_string(&mut s);
            let _ = err.read_to_string(&mut e);
            (s, e)
        })
    };
    let (ra, rb) = (read(&mut a), read(&mut b));
    let ea = a.wait_timeout(Duration::from_secs(120)).unwrap();
    let eb = b.wait_timeout(Duration::from_secs(120)).unwrap();
    let wall = t0.elapsed();
    let _ = a.stop(StopOptions::with_grace(Duration::ZERO));
    let _ = b.stop(StopOptions::with_grace(Duration::ZERO));
    let ((ao, ae), (bo, be)) = (ra.join().unwrap(), rb.join().unwrap());
    println!("A: {ea:?}\n{ao}{ae}\nB: {eb:?}\n{bo}{be}\nwall {wall:?}");
    assert_eq!(ea, Some(ide_proc::ExitInfo::Code(0)));
    assert_eq!(eb, Some(ide_proc::ExitInfo::Code(0)));
    assert!(
        be.contains("Waiting for lock on the build directory"),
        "second compile did not wait for the lock:\n{be}"
    );
    assert!(
        !bo.contains("Compiling"),
        "second compile recompiled:\n{bo}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// mise resolution with a real mise: trusted runs mise, untrusted reads its install
/// directories; both give the same real binaries (not shims) and provenance.
#[test]
#[ignore = "needs mise with Elixir 1.19 and Erlang 28 installed, and IRIDIS_MISE_TESTS=1"]
fn mise_project() {
    if !std::env::var("IRIDIS_MISE_TESTS").is_ok_and(|v| v == "1") {
        eprintln!("skipped: set IRIDIS_MISE_TESTS=1");
        return;
    }
    let dir = std::env::temp_dir().join(format!("ide-mix-mise-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir.join("mise.toml"),
        "[tools]\nelixir = \"1.19\"\nerlang = \"28\"\n",
    );
    let dir = std::fs::canonicalize(&dir).unwrap();

    let sup = Supervisor::new();
    let token = TrustStore::in_memory().trust(&dir, None).unwrap();
    let tc = resolve(&sup, &Request::trusted(&token));
    println!("{}", tc.diagnostic_text());
    let ex = tc.elixir.as_ref().unwrap();
    assert!(matches!(
        ex.method,
        Method::Manager(ide_mix::manager::Manager::Mise)
    ));
    assert_eq!(
        ex.declared_by.as_deref(),
        Some(dir.join("mise.toml").as_path())
    );
    assert!(tc.manager.as_ref().unwrap().ran);
    assert!(
        tc.versions
            .elixir
            .as_ref()
            .unwrap()
            .to_string()
            .starts_with("1.19.")
    );
    assert_eq!(tc.versions.otp.as_ref().unwrap().major, 28);
    assert!(
        tc.env.iter().any(|(k, _)| k == "MIX_HOME"),
        "mise env carried over"
    );
    assert!(tc.window.is_inside());

    let sup2 = Supervisor::new();
    let st = resolve(&sup2, &Request::new(Some(&dir), Trust::Untrusted));
    println!("{}", st.diagnostic_text());
    assert_eq!(sup2.spawn_attempts(), 0);
    assert_eq!(st.elixir.as_ref().unwrap().path, ex.path);
    assert_eq!(st.erl.as_ref().unwrap().path, tc.erl.as_ref().unwrap().path);

    // A mise shim on PATH resolves to the same binary.
    if let Some(shims) = ide_mix::manager::Manager::Mise.shims_dir(&ide_mix::HostEnv::current())
        && shims.join("elixir").exists()
    {
        let mut r = Request::trusted(&token);
        r.method = ide_mix::MethodConfig::Inherited;
        r.env.set("PATH", &shims);
        let sh = resolve(&Supervisor::new(), &r);
        let e = sh.elixir.as_ref().unwrap();
        assert_eq!(e.found, shims.join("elixir"));
        assert_eq!(e.path, ex.path, "{}", sh.diagnostic_text());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
