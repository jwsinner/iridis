//! C-02 (and C-01 revoke) acceptance against a real Elixir/OTP toolchain on `PATH`.
//!
//! Skipped unless `IRIDIS_ELIXIR_TESTS=1` or `IRIDIS_CELL` is set; with `IRIDIS_CELL`
//! (for example `elixir-1.20/otp-29`) the toolchain found must be that cell. CI runs it on
//! two Linux cells (`.github/workflows/ci.yml`, job `toolchain`). Locally:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test probe -- --nocapture
//! ```
//!
//! Fixtures are copied to a temp directory; every probe must leave the project's files
//! byte-identical (no file added, removed or changed, `_build` included).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::project::probe::{self, ProbeOptions};
use ide_mix::project::{FileModeReason, Origin, ProjectModel, files};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{ProbeError, ToolKind, Toolchain, TrustStore, TrustedProject};
use ide_proc::{StopOptions, Supervisor};

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1")
        || std::env::var("IRIDIS_CELL").is_ok_and(|v| !v.is_empty());
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 (or IRIDIS_CELL) with Elixir on PATH");
    }
    on
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tmp(tag: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("probe-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // Canonical without a `\\?\` prefix (cmd.exe cannot use one as a working directory).
    ide_mix::trust::canonical_root(&d).unwrap()
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if name == "_build" || name == "deps" {
            continue;
        }
        let (p, q) = (e.path(), dst.join(&name));
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &q);
        } else {
            std::fs::copy(&p, &q).unwrap();
        }
    }
}

fn fixture(name: &str, tag: &str) -> PathBuf {
    let root = tmp(tag).join(name);
    copy_dir(&repo().join("fixtures").join(name), &root);
    root
}

/// Every file and directory under `root` with its bytes (directories as empty).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_owned();
            if e.file_type().unwrap().is_dir() {
                out.insert(rel, None);
                walk(root, &p, out);
            } else {
                out.insert(rel, Some(std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

struct Env {
    sup: Supervisor,
    token: TrustedProject,
    tc: Toolchain,
    cache: PathBuf,
}

fn trusted(root: &Path) -> Env {
    let sup = Supervisor::new();
    let mut store = TrustStore::in_memory(); // the test is the user trusting the copy
    let token = store.trust(root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    if let Ok(cell) = std::env::var("IRIDIS_CELL")
        && !cell.is_empty()
    {
        let ex = tc.versions.elixir.as_ref().unwrap();
        let otp = tc.versions.otp.as_ref().unwrap();
        assert_eq!(
            format!("elixir-{}.{}/otp-{}", ex.major, ex.minor, otp.major),
            cell,
            "toolchain on PATH is not the cell under test"
        );
    }
    let cache = root.parent().unwrap().join("cache");
    Env {
        sup,
        token,
        tc,
        cache,
    }
}

fn opts(env: &Env, mix_env: &str) -> ProbeOptions {
    ProbeOptions {
        mix_env: mix_env.to_owned(),
        cache_dir: Some(env.cache.clone()),
        ..ProbeOptions::default()
    }
}

/// Probes `root` and checks the project is untouched. Returns the model.
fn probe_clean(env: &Env, root: &Path, mix_env: &str) -> Result<ProjectModel, ProbeError> {
    let before = snapshot(root);
    let r = probe::run(&env.sup, &env.token, &env.tc, &opts(env, mix_env));
    let after = snapshot(root);
    let added: Vec<_> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let removed: Vec<_> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    let changed: Vec<_> = before
        .iter()
        .filter(|(k, v)| after.get(*k).is_some_and(|a| a != *v))
        .map(|(k, _)| k)
        .collect();
    assert!(
        added.is_empty() && removed.is_empty() && changed.is_empty(),
        "probe changed the project: added {added:?}, removed {removed:?}, changed {changed:?}"
    );
    r
}

/// The model the golden JSON describes for `root`, with this run's toolchain facts.
fn golden(name: &str, root: &Path, actual: &ProjectModel) -> ProjectModel {
    let bytes = std::fs::read(repo().join("crates/ide-mix/tests/golden").join(name)).unwrap();
    let mut g = probe::parse(&bytes, root).unwrap();
    let (gp, ap) = (g.probe.as_mut().unwrap(), actual.probe.as_ref().unwrap());
    gp.elixir.clone_from(&ap.elixir);
    gp.otp.clone_from(&ap.otp);
    gp.elapsed = ap.elapsed;
    gp.eval = ap.eval;
    g
}

fn timing(label: &str, env: &Env, mix_env: &str) {
    let mut v: Vec<Duration> = (0..5)
        .map(|_| {
            let t0 = Instant::now();
            probe::run(&env.sup, &env.token, &env.tc, &opts(env, mix_env)).unwrap();
            t0.elapsed()
        })
        .collect();
    v.sort();
    println!(
        "probe.time {label} [{}]: min {:.0} ms, median {:.0} ms, max {:.0} ms",
        env.tc.summary(),
        v[0].as_secs_f64() * 1e3,
        v[2].as_secs_f64() * 1e3,
        v[4].as_secs_f64() * 1e3
    );
}

#[test]
fn library_fixture() {
    if !enabled() {
        return;
    }
    let root = fixture("library", "lib");
    let env = trusted(&root);
    let m = probe_clean(&env, &root, "dev").unwrap();
    assert_eq!(m.origin, Origin::Probed);
    assert_eq!(m, golden("probe-library-dev.json", &root, &m));
    let p = m.probe.as_ref().unwrap();
    assert_eq!(
        Some(p.elixir.as_str()),
        env.tc
            .versions
            .elixir
            .as_ref()
            .map(|v| v.to_string())
            .as_deref()
    );
    println!(
        "library: eval {:?} in the VM, {:?} total",
        p.eval, p.elapsed
    );
    // The provisional model agrees on what files can tell.
    let prov = files::detect(&root);
    assert_eq!(prov.apps[0].name, m.apps[0].name);
    assert_eq!(prov.apps[0].source_paths, m.apps[0].source_paths);
    assert_eq!(prov.apps[0].deps, m.apps[0].deps);
    assert!(!p.beam_cached, "first run compiles the probe module");
    println!(
        "probe.time library dev, first run (compiles the module): {:?}",
        p.elapsed
    );
    timing("library dev", &env, "dev");
    let again = probe::run(&env.sup, &env.token, &env.tc, &opts(&env, "dev")).unwrap();
    assert!(again.probe.as_ref().unwrap().beam_cached);

    // A damaged cached beam is replaced transparently.
    let ebin = probe::beam_dir(&env.cache, &env.tc).unwrap();
    std::fs::write(ebin.join("Elixir.IridisProjectProbe.beam"), b"not a beam").unwrap();
    let healed = probe_clean(&env, &root, "dev").unwrap();
    assert!(!healed.probe.as_ref().unwrap().beam_cached);
    assert_eq!(healed.apps, m.apps);
    assert!(
        probe::run(&env.sup, &env.token, &env.tc, &opts(&env, "dev"))
            .unwrap()
            .probe
            .unwrap()
            .beam_cached
    );
}

#[test]
fn umbrella_fixture() {
    if !enabled() {
        return;
    }
    let root = fixture("umbrella", "umb");
    let env = trusted(&root);
    let test = probe_clean(&env, &root, "test").unwrap();
    println!(
        "probe.time umbrella test, first run (compiles the module): {:?}",
        test.probe.as_ref().unwrap().elapsed
    );
    assert_eq!(test, golden("probe-umbrella-test.json", &root, &test));
    let dev = probe_clean(&env, &root, "dev").unwrap();
    assert!(dev.umbrella);
    let names: Vec<_> = dev.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["ledger", "notify"]);
    assert_eq!(dev.apps[1].source_paths, ["lib"], "MIX_ENV=dev clause");
    assert_eq!(
        dev.probe.as_ref().unwrap().build_path,
        root.join("_build/dev")
    );
    let prov = files::detect(&root);
    assert_eq!(
        prov.apps.iter().map(|a| &a.dir).collect::<Vec<_>>(),
        dev.apps.iter().map(|a| &a.dir).collect::<Vec<_>>()
    );
    timing("umbrella test", &env, "test");
}

/// IEX-09: an umbrella whose root folder and one app share a name (`emqx/apps/emqx`), a
/// sibling depending on it `in_umbrella`, and a path dependency whose options come in an
/// unusual order and shape (`override:` first, `path:` built with `Path.expand/2`). The
/// probe and the static read give two distinct apps, the right directories and the
/// dependency's real path; the probe leaves the project untouched.
#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn umbrella_root_and_app_with_the_same_name() {
    if !enabled() {
        return;
    }
    let root = tmp("same-name").join("emqx");
    let w = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    w(
        "mix.exs",
        "defmodule Emqx.Umbrella.MixProject do\n  use Mix.Project\n  def project, do: [apps_path: \"apps\", version: \"0.1.0\", deps: []]\nend\n",
    );
    w(
        "apps/emqx/mix.exs",
        "defmodule Emqx.MixProject do\n  use Mix.Project\n  def project do\n    [app: :emqx, version: \"0.1.0\", build_path: \"../../_build\", deps_path: \"../../deps\", lockfile: \"../../mix.lock\", deps: [{:foo, override: true, path: Path.expand(\"../../vendor/foo\", __DIR__)}]]\n  end\nend\n",
    );
    w("apps/emqx/lib/emqx.ex", "defmodule Emqx do\nend\n");
    w(
        "apps/emqx_web/mix.exs",
        "defmodule EmqxWeb.MixProject do\n  use Mix.Project\n  def project do\n    [version: \"0.1.0\", app: :emqx_web, build_path: \"../../_build\", deps_path: \"../../deps\", lockfile: \"../../mix.lock\", deps: [{:emqx, in_umbrella: true}]]\n  end\nend\n",
    );
    w(
        "apps/emqx_web/lib/emqx_web.ex",
        "defmodule EmqxWeb do\nend\n",
    );
    w(
        "vendor/foo/mix.exs",
        "defmodule Foo.MixProject do\n  use Mix.Project\n  def project, do: [app: :foo, version: \"0.1.0\"]\nend\n",
    );
    let root = root.canonicalize().unwrap();
    let env = trusted(&root);
    let m = probe_clean(&env, &root, "dev").unwrap();
    assert!(m.umbrella);
    let apps: Vec<_> = m
        .apps
        .iter()
        .map(|a| (a.name.as_str(), a.dir.clone()))
        .collect();
    assert_eq!(
        apps,
        [
            ("emqx", root.join("apps/emqx")),
            ("emqx_web", root.join("apps/emqx_web"))
        ]
    );
    let foo = &m.apps[0].deps[0];
    assert_eq!(foo.name, "foo");
    assert!(foo.options.override_);
    assert_eq!(
        foo.options
            .path
            .as_deref()
            .map(|p| Path::new(p).to_path_buf()),
        Some(root.join("vendor/foo")),
        "{foo:?}"
    );
    let web = &m.apps[1].deps[0];
    assert_eq!((web.name.as_str(), web.options.in_umbrella), ("emqx", true));
    // The static read: the same two apps; the built path is not guessed.
    let prov = files::detect(&root);
    let names: Vec<_> = prov
        .apps
        .iter()
        .map(|a| (a.name.as_str(), a.dir.clone()))
        .collect();
    assert_eq!(names, apps);
    assert!(prov.apps[1].deps[0].options.in_umbrella);
}

fn project(tag: &str, mix_exs: &str) -> PathBuf {
    let root = tmp(tag).join("p");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("mix.exs"), mix_exs).unwrap();
    root
}

#[test]
fn raising_mix_exs_falls_back_to_file_mode() {
    if !enabled() {
        return;
    }
    let root = project(
        "raise",
        "IO.puts(\"{\\\"schema\\\":1,\\\"ok\\\":true}\")\n\
         defmodule Bad.MixProject do\n  use Mix.Project\n  def project, do: [app: :bad]\nend\n\
         raise \"boom from mix.exs\"\n",
    );
    let env = trusted(&root);
    let err = probe_clean(&env, &root, "dev").unwrap_err();
    match &err {
        ProbeError::Project {
            kind,
            message,
            detail,
        } => {
            assert_eq!(kind, "exception");
            assert_eq!(message, "boom from mix.exs");
            assert!(detail.contains("mix.exs"), "{detail}");
        }
        other => panic!("unexpected {other:?}"),
    }
    let m = files::detect(&root).into_file_mode(err.clone());
    assert_eq!(m.origin, Origin::FileMode(FileModeReason::ProbeFailed(err)));
    assert!(m.is_provisional());
    assert_eq!(m.apps[0].name, "bad", "provisional apps kept in file mode");
}

#[test]
fn noisy_mix_exs_does_not_affect_the_result() {
    if !enabled() {
        return;
    }
    let root = project(
        "noisy",
        r#"IO.puts("{\"schema\":1,\"ok\":false}")
IO.puts(:stderr, "warning: noise on stderr")
IO.write(String.duplicate("x", 200_000))
defmodule Noisy.MixProject do
  use Mix.Project
  IO.puts("compile-time noise")
  def project do
    IO.puts("noise from project/0")
    [app: :noisy, version: "0.2.0", elixirc_paths: ["lib", "gen"],
     deps: [{:local, path: "../local", only: [:dev, :test]},
            {:g, github: "o/r", tag: "v1", manager: :rebar3}]]
  end
end
"#,
    );
    let env = trusted(&root);
    let m = probe_clean(&env, &root, "dev").unwrap();
    let a = &m.apps[0];
    assert_eq!(a.name, "noisy");
    assert_eq!(a.source_paths, ["lib", "gen"]);
    assert_eq!(a.deps[0].options.path.as_deref(), Some("../local"));
    assert_eq!(a.deps[0].options.only, ["dev", "test"]);
    assert_eq!(a.deps[1].options.github.as_deref(), Some("o/r"));
    assert_eq!(
        a.deps[1].options.other,
        [
            ("manager".to_owned(), ":rebar3".to_owned()),
            ("tag".to_owned(), "\"v1\"".to_owned())
        ]
    );
}

#[test]
fn halting_and_hanging_mix_exs() {
    if !enabled() {
        return;
    }
    let root = project("halt", "IO.puts(\"bye\")\nSystem.halt(0)\n");
    let env = trusted(&root);
    let err = probe_clean(&env, &root, "dev").unwrap_err();
    assert!(
        matches!(&err, ProbeError::NoResult { output, .. } if output.contains("bye")),
        "{err:?}"
    );

    let root = project("hang", "Process.sleep(:infinity)\n");
    let env = trusted(&root);
    let o = ProbeOptions {
        timeout: Duration::from_secs(3),
        ..opts(&env, "dev")
    };
    let t0 = Instant::now();
    let err = probe::run(&env.sup, &env.token, &env.tc, &o).unwrap_err();
    assert_eq!(err, ProbeError::TimedOut(Duration::from_secs(3)));
    assert!(t0.elapsed() < Duration::from_secs(10));
    let audit = env.sup.audit();
    let last = audit.records().last().unwrap();
    assert!(
        !matches!(last.state, ide_proc::JobState::Running),
        "timed-out probe still running: {:?}",
        last.state
    );

    let root = project("none", "");
    std::fs::remove_file(root.join("mix.exs")).unwrap();
    let env = trusted(&root);
    let err = probe::run(&env.sup, &env.token, &env.tc, &opts(&env, "dev")).unwrap_err();
    assert!(
        matches!(&err, ProbeError::Project { kind, .. } if kind == "no_project"),
        "{err:?}"
    );
}

/// C-01: revoking trust stops the project's owned processes and nothing new starts.
#[test]
fn revoke_stops_owned_processes() {
    if !enabled() {
        return;
    }
    let root = fixture("library", "revoke");
    let sup = Supervisor::new();
    let mut store = TrustStore::open(root.parent().unwrap().join("trust.json")).unwrap();
    let token = store.trust(&root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    // A long-running VM for the project (stands in for IEx, a test run, Expert).
    let spec = tc
        .command(ToolKind::Elixir)
        .unwrap()
        .args(["-e", "Process.sleep(:infinity)"])
        .cwd(&root);
    let mut vm = token.spawn(&sup, &spec).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!vm.live_processes().unwrap().is_empty());

    let rev = store.revoke(&root).unwrap().unwrap();
    let to_stop = rev.to_stop(&sup.audit());
    assert!(to_stop.contains(&vm.run_id()), "{to_stop:?}");
    let report = vm.stop(StopOptions::default()).unwrap();
    assert!(report.remaining.is_empty(), "{report:?}");
    assert!(vm.live_processes().unwrap().is_empty());

    // Nothing more can start: the toolchain hands out no commands, the probe refuses.
    assert!(tc.command(ToolKind::Mix).is_none());
    let before = sup.spawn_attempts();
    assert_eq!(
        probe::run(&sup, &token, &tc, &ProbeOptions::default()).unwrap_err(),
        ProbeError::Untrusted
    );
    assert!(token.spawn(&sup, &spec).is_err());
    assert_eq!(sup.spawn_attempts(), before);
    assert!(
        !TrustStore::open(root.parent().unwrap().join("trust.json"))
            .unwrap()
            .is_trusted(&root)
    );
}
