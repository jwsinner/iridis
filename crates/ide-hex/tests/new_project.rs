//! C-16 New Project against real Mix (ADRs 0480–0487): generate into a staging folder, the
//! command shown equals the command run (the supervisor's audit and the generator's own
//! argv), plain dependencies added by the edit planner and fetched through the job queue,
//! Cancel and failure leave nothing behind, and the `phx_new` archive installed per user
//! from Hex. Hex is a local repository (`support/fake_hex.exs`, served from 127.0.0.1)
//! with its own `HEX_HOME` and `MIX_ARCHIVES`: nothing talks to hex.pm, and the user's
//! archives are not touched. Its `phx_new` is a stand-in that records its arguments.
//!
//! Ignored by default (needs Elixir 1.18+ with Hex on `PATH`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test new_project -- --ignored --nocapture
//! ```
//!
//! With `IRIDIS_PHX_ARCHIVES` set to an archives folder holding the real `phx_new` (for
//! example one made with `MIX_ARCHIVES=<dir> mix archive.install hex phx_new`), the real
//! generator's file trees are compared with the wizard's prediction for several option
//! sets, and its `mix help` is checked to list every flag the wizard passes.

#[path = "support/hex_server.rs"]
#[allow(dead_code)] // stalls are fetch.rs's
mod hex_server;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hex_server::HexServer;
use ide_hex::planner::add_plain_deps;
use ide_mix::jobs::{JobKind, JobQueue, JobRequest, PriorityPolicy};
use ide_mix::new_project::{
    self, ArchiveName, Archives, Cancel, Database, Event, Kind, MixPaths, Package, PlainDep, Spec,
    Step, Supported, archives, tree,
};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{HostEnv, Toolchain, TrustStore};
use ide_proc::{ExitInfo, Supervisor};

const T: Duration = Duration::from_secs(180);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir and Hex on PATH");
    }
    on
}

/// The toolchain as the wizard resolves it: no project.
fn toolchain(sup: &Supervisor) -> Toolchain {
    let mut req = Request::no_project();
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    tc
}

struct Env {
    dir: PathBuf,
    sup: Supervisor,
    tc: Toolchain,
    /// Hex at the local server, archives in our own folder (with Hex copied in).
    env: Vec<(OsString, OsString)>,
    archives: PathBuf,
    _server: Option<HexServer>,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

impl Env {
    /// A work folder; with `packages`, a local Hex repository serving them.
    fn new(tag: &str, packages: &[&str]) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("new-project-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo/public")).unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let dir = ide_mix::trust::canonical_root(&dir).unwrap();
        let sup = Supervisor::new();
        let tc = toolchain(&sup);
        // Our own archives folder, with the user's Hex in it.
        let user = MixPaths::for_toolchain(&tc, &HostEnv::current()).unwrap();
        let hex = Archives::scan(&user.archives)
            .get("hex")
            .cloned()
            .expect("Hex is not installed (`mix local.hex`)");
        let archives = dir.join("archives");
        copy_dir(&hex.path, &archives.join(hex.path.file_name().unwrap()));
        let mut env: Vec<(OsString, OsString)> = vec![
            ("MIX_ARCHIVES".into(), archives.clone().into_os_string()),
            ("HEX_HOME".into(), dir.join("hex-home").into_os_string()),
            ("HEX_HTTP_TIMEOUT".into(), "30".into()),
        ];
        let server = (!packages.is_empty()).then(|| {
            let server = HexServer::start(&dir.join("repo/public"));
            env.push(("HEX_BUILDS_URL".into(), server.url.clone().into()));
            env.push(("HEX_API_URL".into(), format!("{}/api", server.url).into()));
            server
        });
        let e = Self {
            dir,
            sup,
            tc,
            env,
            archives,
            _server: server,
        };
        if let Some(s) = &e._server {
            e.build_repo(&s.url, packages);
        }
        e
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn build_repo(&self, url: &str, packages: &[&str]) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_hex.exs");
        let mut args: Vec<String> = vec![
            "run".into(),
            "--no-mix-exs".into(),
            script.display().to_string(),
            self.dir.join("repo").display().to_string(),
            url.to_owned(),
        ];
        args.extend(packages.iter().map(|s| (*s).to_owned()));
        let (r, out) = self.mix_in(&self.dir, args);
        assert!(
            r.is_ok() && out.contains("fake-hex-ready"),
            "building the local Hex repository failed:\n{out}"
        );
    }

    /// `mix args…` in `cwd` through the wizard's runner; (result, output).
    fn mix_in(
        &self,
        cwd: &Path,
        args: Vec<String>,
    ) -> (Result<ExitInfo, new_project::RunError>, String) {
        let mut out = String::new();
        let cmd = new_project::MixCommand { args };
        let r = new_project::run_mix(
            &self.sup,
            &self.tc,
            &cmd,
            cwd,
            &self.env,
            &Cancel::new(),
            |l| {
                out.push_str(l);
                out.push('\n');
            },
        );
        (r, out)
    }

    fn generate(
        &self,
        plan: &new_project::Plan,
        cancel: &Cancel,
        on_event: impl FnMut(Event),
    ) -> Result<PathBuf, new_project::GenerateError> {
        new_project::generate(
            &self.sup, &self.tc, plan, &self.env, cancel, on_event, add_deps,
        )
    }

    fn entries(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.work())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

/// What the GUI passes as `add_deps`: the edit planner on the staged `mix.exs`.
fn add_deps(project: &Path, deps: &[PlainDep]) -> Result<(), String> {
    add_plain_deps(project, deps)
}

/// Files and empty directories under `root` (as `tree::expected` lists them), without
/// `.git`.
fn files(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            n += 1;
            let p = e.path();
            if e.file_name() == ".git" {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push(rel);
            }
        }
        if n == 0 && dir != root {
            let rel = dir
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push(format!("{rel}/"));
        }
    }
    let mut v = Vec::new();
    walk(root, root, &mut v);
    v.sort();
    v
}

/// The supervisor's last spawn's arguments after the program.
fn last_argv(sup: &Supervisor, task: &str) -> Vec<String> {
    let audit = sup.audit();
    let rec = audit
        .records()
        .iter()
        .rev()
        .find(|r| r.argv.iter().any(|a| a.to_str() == Some(task)))
        .expect("the generator was spawned");
    // Windows runs `mix.bat` through cmd.exe; the arguments still follow the task.
    let i = rec
        .argv
        .iter()
        .position(|a| a.to_str() == Some(task))
        .unwrap();
    rec.argv[i..]
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
#[ignore = "needs Elixir; set IRIDIS_ELIXIR_TESTS=1"]
fn mix_new_sup_generates_opens_and_passes_mix_test() {
    if !enabled() {
        return;
    }
    let env = Env::new("sup", &[]);
    let mut spec = Spec::new(Kind::Mix, "c16_lib", env.work());
    spec.mix.sup = true;
    let plan = new_project::plan(&spec, &Supported::default()).unwrap();
    assert_eq!(plan.generate.display(), "mix new c16_lib --sup");
    let mut steps = Vec::new();
    let mut lines = Vec::new();
    let t0 = Instant::now();
    let target = env
        .generate(&plan, &Cancel::new(), |e| match e {
            Event::Step(s) => steps.push(s),
            Event::Line(l) => lines.push(l),
        })
        .unwrap();
    eprintln!("generate (mix new --sup): {:?}", t0.elapsed());
    assert_eq!(target, env.work().join("c16_lib"));
    assert_eq!(steps, [Step::Generate, Step::Move]);
    assert!(lines.iter().any(|l| l.contains("creating")), "{lines:?}");
    // Shown equals run.
    assert_eq!(last_argv(&env.sup, "new"), plan.generate.args);
    // Only the project is left in the location; the tree is the predicted one.
    assert_eq!(env.entries(), ["c16_lib"]);
    assert_eq!(files(&target), tree::expected(&spec));
    // It opens trusted and its tests pass.
    let mut store = TrustStore::in_memory();
    let token = store.trust(&target, None).unwrap();
    assert!(token.covers(&target));
    let t0 = Instant::now();
    let (r, out) = env.mix_in(&target, vec!["test".into()]);
    eprintln!("mix test: {:?}", t0.elapsed());
    assert!(r.is_ok(), "mix test failed:\n{out}");
    assert!(!out.contains("failure"), "{out}");
}

#[test]
#[ignore = "needs Elixir; set IRIDIS_ELIXIR_TESTS=1"]
fn mix_new_variants_match_the_predicted_tree() {
    if !enabled() {
        return;
    }
    let env = Env::new("variants", &[]);
    let mut cases = Vec::new();
    let mut s = Spec::new(Kind::Mix, "plain_lib", env.work());
    cases.push(s.clone());
    s.app = "mod_lib".into();
    s.module = Some("Acme.HTTPThing".into());
    s.mix.sup = true;
    cases.push(s.clone());
    s.app = "big".into();
    s.module = None;
    s.mix.umbrella = true;
    cases.push(s);
    for spec in cases {
        let plan = new_project::plan(&spec, &Supported::default()).unwrap();
        let target = env.generate(&plan, &Cancel::new(), |_| {}).unwrap();
        assert_eq!(last_argv(&env.sup, "new"), plan.generate.args);
        assert_eq!(
            files(&target),
            tree::expected(&spec),
            "{}",
            plan.generate.display()
        );
    }
}

#[test]
#[ignore = "needs Elixir; set IRIDIS_ELIXIR_TESTS=1"]
fn cancel_and_failure_leave_nothing_behind() {
    if !enabled() {
        return;
    }
    let env = Env::new("cancel", &[]);
    // Cancelled as soon as the generator prints.
    let spec = Spec::new(Kind::Mix, "gone", env.work());
    let plan = new_project::plan(&spec, &Supported::default()).unwrap();
    let cancel = Cancel::new();
    let c = cancel.clone();
    let r = env.generate(&plan, &cancel, |e| {
        if matches!(e, Event::Line(_)) {
            c.cancel();
        }
    });
    assert!(r.as_ref().is_err_and(|e| e.is_cancelled()), "{r:?}");
    assert!(env.entries().is_empty(), "{:?}", env.entries());
    // Cancelled before it starts.
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(
        env.generate(&plan, &cancel, |_| {})
            .unwrap_err()
            .is_cancelled()
    );
    assert!(env.entries().is_empty());
    // The generator fails (a module name Mix refuses that the wizard would not offer).
    let mut bad = plan.clone();
    bad.generate.args.extend(["--module".into(), "Enum".into()]);
    let r = env.generate(&bad, &Cancel::new(), |_| {});
    assert!(
        matches!(
            r,
            Err(new_project::GenerateError::Run(
                new_project::RunError::Failed(_)
            ))
        ),
        "{r:?}"
    );
    assert!(env.entries().is_empty(), "{:?}", env.entries());
    // The planner fails: nothing either.
    let mut deps = plan.clone();
    deps.plain_deps.push(PlainDep {
        name: "Not-A-Package".into(),
        requirement: "~> 1.0".into(),
        only: Vec::new(),
        runtime: true,
    });
    let r = env.generate(&deps, &Cancel::new(), |_| {});
    assert!(
        matches!(r, Err(new_project::GenerateError::Deps(_))),
        "{r:?}"
    );
    assert!(env.entries().is_empty(), "{:?}", env.entries());
}

#[test]
#[ignore = "needs Elixir and Hex; set IRIDIS_ELIXIR_TESTS=1"]
fn plain_dependency_is_planned_fetched_through_the_queue_and_tested() {
    if !enabled() {
        return;
    }
    let env = Env::new("deps", &["iridis_fake_a@1.2.0"]);
    let mut spec = Spec::new(Kind::Mix, "with_dep", env.work());
    spec.packages.push(Package {
        requirement: Some("~> 1.2".into()),
        installer: Some(false),
        ..Package::new("iridis_fake_a")
    });
    let plan = new_project::plan(&spec, &Supported::default()).unwrap();
    assert!(plan.fetch_after_open);
    let mut steps = Vec::new();
    let target = env
        .generate(&plan, &Cancel::new(), |e| {
            if let Event::Step(s) = e {
                steps.push(s);
            }
        })
        .unwrap();
    assert_eq!(steps, [Step::Generate, Step::AddDeps, Step::Move]);
    let exs = std::fs::read_to_string(target.join("mix.exs")).unwrap();
    assert!(exs.contains(r#"{:iridis_fake_a, "~> 1.2"}"#), "{exs}");
    // Opened trusted: `mix deps.get` through the job queue, as the window does.
    let mut store = TrustStore::in_memory();
    let token = store.trust(&target, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&env.sup, &req);
    let queue = JobQueue::with_policy(env.sup.clone(), PriorityPolicy::Off);
    let mut job = JobRequest::new(JobKind::DepsGet, &target);
    job.env = env.env.clone();
    let rec = queue
        .submit(&token, &tc, job)
        .unwrap()
        .wait(T)
        .expect("deps.get");
    assert!(rec.outcome.success(), "{rec:?}");
    assert!(target.join("deps/iridis_fake_a").is_dir());
    let (r, out) = env.mix_in(&target, vec!["test".into()]);
    assert!(r.is_ok(), "mix test failed:\n{out}");
}

#[test]
#[ignore = "needs Elixir and Hex; set IRIDIS_ELIXIR_TESTS=1"]
fn phx_new_archive_installs_per_user_and_gets_the_shown_arguments() {
    if !enabled() {
        return;
    }
    let env = Env::new("archive", &["phx_new@9.9.9"]);
    assert!(
        Archives::scan(&env.archives)
            .generator(ArchiveName::PhxNew)
            .is_none()
    );
    // The install the wizard offers after its click.
    let install = archives::install_archive_command(ArchiveName::PhxNew, "9.9.9");
    assert_eq!(
        install.display(),
        "mix archive.install hex phx_new 9.9.9 --force"
    );
    let t0 = Instant::now();
    let mut out = String::new();
    let r = new_project::run_neutral(&env.sup, &env.tc, &install, &env.env, &Cancel::new(), |l| {
        out.push_str(l);
        out.push('\n');
    });
    eprintln!("archive.install: {:?}", t0.elapsed());
    assert!(r.is_ok(), "archive install failed:\n{out}");
    let a = Archives::scan(&env.archives);
    assert_eq!(a.generator(ArchiveName::PhxNew).unwrap().version, "9.9.9");
    // Its help is read for the flags it lists.
    let mut help = String::new();
    new_project::run_neutral(
        &env.sup,
        &env.tc,
        &archives::help_command(ArchiveName::PhxNew),
        &env.env,
        &Cancel::new(),
        |l| {
            help.push_str(l);
            help.push('\n');
        },
    )
    .unwrap();
    let flags = archives::help_flags(&help);
    assert!(
        flags.contains("--no-ecto") && !flags.contains("--adapter"),
        "{flags:?}"
    );
    // A Phoenix plan for that version: flags it does not list are dropped.
    let mut spec = Spec::new(Kind::Phoenix, "shop", env.work());
    spec.phoenix.mailer = false;
    spec.phoenix.agents_md = false;
    spec.phoenix.database = Database::None;
    spec.packages.push(Package {
        requirement: Some("~> 1.4".into()),
        installer: Some(false),
        only: vec!["dev".into(), "test".into()],
        runtime: false,
        ..Package::new("jason")
    });
    let sup = Supported {
        phx_new: Some(flags),
        igniter_new: None,
    };
    let plan = new_project::plan(&spec, &sup).unwrap();
    assert_eq!(
        plan.generate.display(),
        "mix phx.new shop --no-ecto --no-mailer --no-install --no-version-check"
    );
    assert_eq!(plan.dropped, ["--no-agents-md"]);
    let target = env.generate(&plan, &Cancel::new(), |_| {}).unwrap();
    // The generator received exactly the shown arguments.
    let argv = std::fs::read_to_string(target.join(".argv")).unwrap();
    assert_eq!(argv.lines().collect::<Vec<_>>(), plan.generate.args[1..]);
    assert_eq!(last_argv(&env.sup, "phx.new"), plan.generate.args);
    let exs = std::fs::read_to_string(target.join("mix.exs")).unwrap();
    assert!(
        exs.contains(r#"{:jason, "~> 1.4", only: [:dev, :test], runtime: false}"#),
        "{exs}"
    );
    assert_eq!(env.entries(), ["shop"]);

    // Cancel while the generator runs (the stand-in sleeps): nothing is left.
    let mut slow = env.env.clone();
    slow.push(("IRIDIS_FAKE_PHX_SLEEP".into(), "1".into()));
    let spec = Spec::new(Kind::Phoenix, "slow", env.work());
    let plan = new_project::plan(&spec, &Supported::default()).unwrap();
    let cancel = Cancel::new();
    let c = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        c.cancel();
    });
    let t0 = Instant::now();
    let r = new_project::generate(&env.sup, &env.tc, &plan, &slow, &cancel, |_| {}, add_deps);
    t.join().unwrap();
    assert!(r.unwrap_err().is_cancelled());
    eprintln!("cancel took {:?} (3 s of it before Cancel)", t0.elapsed());
    assert!(t0.elapsed() < Duration::from_secs(30));
    assert_eq!(env.entries(), ["shop"]);
}

/// The real `phx_new` (`IRIDIS_PHX_ARCHIVES`): trees and flags.
#[test]
#[ignore = "needs Elixir and the phx_new archive; set IRIDIS_ELIXIR_TESTS=1 IRIDIS_PHX_ARCHIVES"]
fn real_phx_new_matches_the_predicted_tree() {
    if !enabled() {
        return;
    }
    let Some(dir) = std::env::var_os("IRIDIS_PHX_ARCHIVES") else {
        eprintln!("skipped: IRIDIS_PHX_ARCHIVES is not set");
        return;
    };
    let mut env = Env::new("real-phx", &[]);
    env.env.retain(|(k, _)| k != "MIX_ARCHIVES");
    env.env.push(("MIX_ARCHIVES".into(), dir.clone()));
    let installed = Archives::scan(Path::new(&dir));
    let phx = installed
        .generator(ArchiveName::PhxNew)
        .expect("phx_new in IRIDIS_PHX_ARCHIVES");
    eprintln!("phx_new {}", phx.version);
    let mut help = String::new();
    new_project::run_neutral(
        &env.sup,
        &env.tc,
        &archives::help_command(ArchiveName::PhxNew),
        &env.env,
        &Cancel::new(),
        |l| {
            help.push_str(l);
            help.push('\n');
        },
    )
    .unwrap();
    let flags = archives::help_flags(&help);
    let sup = Supported {
        phx_new: Some(flags.clone()),
        igniter_new: None,
    };
    let mut cases: Vec<Spec> = Vec::new();
    let base = Spec::new(Kind::Phoenix, "p0", env.work());
    cases.push(base.clone());
    let mut s = base.clone();
    s.app = "p1".into();
    s.phoenix.database = Database::None;
    s.phoenix.html = false;
    s.phoenix.mailer = false;
    s.phoenix.gettext = false;
    s.phoenix.tailwind = false;
    cases.push(s);
    let mut s = base.clone();
    s.app = "p2".into();
    s.phoenix.esbuild = false;
    s.phoenix.database = Database::Sqlite3;
    s.phoenix.binary_id = true;
    s.phoenix.agents_md = false;
    s.phoenix.live = false;
    cases.push(s);
    let mut s = base.clone();
    s.app = "p3".into();
    s.phoenix.umbrella = true;
    cases.push(s);
    let mut s = base;
    s.app = "p4".into();
    s.phoenix.umbrella = true;
    s.phoenix.database = Database::None;
    s.phoenix.html = false;
    s.phoenix.esbuild = false;
    s.phoenix.tailwind = false;
    cases.push(s);
    for spec in cases {
        let plan = new_project::plan(&spec, &sup).unwrap();
        assert!(
            plan.dropped.is_empty(),
            "phx_new {} lacks {:?}",
            phx.version,
            plan.dropped
        );
        for f in plan.generate.args.iter().filter(|a| a.starts_with("--")) {
            assert!(flags.contains(f), "{f} is not in `mix help phx.new`");
        }
        let t0 = Instant::now();
        let target = env.generate(&plan, &Cancel::new(), |_| {}).unwrap();
        eprintln!("{}: {:?}", plan.generate.display(), t0.elapsed());
        assert_eq!(
            files(&target),
            tree::expected(&spec),
            "{}",
            plan.generate.display()
        );
    }
}
