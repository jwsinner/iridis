//! C-23 against real Mix, Phoenix and Ecto (ADRs 0897, 0899, 0901, 0907): on a copy of
//! `fixtures/phoenix` with the C-23 overlay (`crates/ide-index/tests/framework/overlay`:
//! a richer router, a repo, schemas and three migrations), as the IDE runs the commands
//! (the C-05 job queue, `MIX_ENV=dev`):
//!
//! 1. **HEEx checks**: every Phoenix component warning `mix compile` prints (attributes,
//!    slots, slot attributes) is one of ours on the same line with the same words, and we
//!    report nothing Phoenix does not. A file with deliberate mistakes is added for it.
//! 2. **Routes**: the static routes and `mix phx.routes` agree (dev-only rows aside).
//! 3. **Migrations** (with a Postgres, `IRIDIS_C23_PG=host:port:user:password`): the
//!    static migrations are the ones `mix ecto.migrations` lists; after `--step 2` the
//!    status is up, up, down; Roll Back One makes it up, down, down; Migrate makes all up.
//!    The test creates and drops its own database (`shop_c23_gated_<pid>`).
//!
//! No network: packages come from the local Hex cache (`HEX_OFFLINE=1`); `ecto_sql`,
//! `postgrex` and `db_connection` from the fetched `phoenix-with-deps` fixture
//! (`IRIDIS_FIXTURES_DIR`). Ignored by default:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 IRIDIS_C23_PG=127.0.0.1:55423:postgres:secret \
//!   cargo test -p ide-mix --test phoenix_ecto -- --ignored --nocapture
//! ```

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_index::framework::FrameworkFacts;
use ide_mix::jobs::{JobHandle, JobKind, JobQueue, JobRequest, PriorityPolicy, Stream};
use ide_mix::phoenix::{MigrationCommand, compare, parse_migrations, parse_routes, routes_request};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{Toolchain, TrustStore, TrustedProject};
use ide_proc::Supervisor;

const T: Duration = Duration::from_secs(900);

/// Mistakes Phoenix warns about, one or more per line.
const BAD_HEEX: &str = r#"defmodule ShopWeb.C23BadHeex do
  use ShopWeb, :html

  def card(assigns) do
    ~H"""
    <.link navigat={~p"/products"}>Products</.link>
    <.header>Title<:subtitel>Sub</:subtitel></.header>
    <.input name="q" value="" />
    <ShopWeb.CoreComponents.table id="t" rows={[]}><:col labl="x">c</:col></ShopWeb.CoreComponents.table>
    <.button phx-click="go" data-x="1" bogus="1">Go</.button>
    <.flash kind={:info} {%{}} />
    <.header class="x">
      <:actions>ok</:actions>
    </.header>
    """
  end
end
"#;

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir and Hex on PATH");
    }
    on
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let name = e.file_name();
        if name == "_build" {
            continue;
        }
        let dst = to.join(&name);
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

struct Env {
    _sup: Supervisor,
    _store: TrustStore,
    token: TrustedProject,
    tc: Toolchain,
    queue: JobQueue,
    root: PathBuf,
    dir: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(h: &JobHandle, s: Stream) -> String {
    String::from_utf8_lossy(&h.stream_output(s, 0).map(|o| o.bytes).unwrap_or_default())
        .into_owned()
}

impl Env {
    /// Runs a job to its end: (success, stdout, stderr).
    fn run(&self, req: JobRequest) -> (bool, String, String) {
        let h = self.queue.submit(&self.token, &self.tc, req).unwrap();
        let rec = h.wait(T).unwrap();
        (
            rec.outcome.success(),
            text(&h, Stream::Stdout),
            text(&h, Stream::Stderr),
        )
    }

    fn task(&self, task: &str, args: &[&str]) -> JobRequest {
        JobRequest::new(JobKind::Task(task.into()), &self.root)
            .args(args.iter().copied())
            .mix_env("dev")
            .env("HEX_OFFLINE", "1")
            .separate_streams(4 << 20)
    }

    fn must(&self, req: JobRequest, what: &str) -> (String, String) {
        let (ok, out, err) = self.run(req);
        assert!(ok, "{what} failed:\n{out}\n{err}");
        (out, err)
    }
}

/// The project: fixture + overlay + the database packages, dependencies fetched offline.
fn env(pg: Option<&str>) -> Option<Env> {
    let big = fixture_paths::cache_dir().join("phoenix-with-deps");
    if !big.join("deps/ecto_sql").is_dir() {
        eprintln!(
            "skipped: phoenix-with-deps is not fetched ({})",
            big.display()
        );
        return None;
    }
    let sup = Supervisor::new();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("c23-gated-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = manifest.join("../../fixtures/phoenix");
    let root = dir.join("shop");
    copy_dir(&fixture, &root);
    copy_dir(
        &manifest.join("../ide-index/tests/framework/overlay"),
        &root,
    );
    std::fs::write(root.join("lib/shop_web/live/c23_bad_heex.ex"), BAD_HEEX).unwrap();
    // ecto_sql, postgrex, db_connection: locked and in deps/.
    let lock = std::fs::read_to_string(big.join("mix.lock")).unwrap();
    let mut extra = String::new();
    for dep in ["db_connection", "ecto_sql", "postgrex"] {
        let line = lock
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("\"{dep}\":")))
            .unwrap();
        extra.push_str(line);
        extra.push('\n');
        copy_dir(&big.join("deps").join(dep), &root.join("deps").join(dep));
    }
    let ours = std::fs::read_to_string(root.join("mix.lock")).unwrap();
    std::fs::write(
        root.join("mix.lock"),
        ours.replacen("%{\n", &format!("%{{\n{extra}"), 1),
    )
    .unwrap();
    let mix = std::fs::read_to_string(root.join("mix.exs")).unwrap();
    std::fs::write(
        root.join("mix.exs"),
        mix.replace(
            "{:ecto, \"~> 3.13\"},",
            "{:ecto, \"~> 3.13\"},\n      {:ecto_sql, \"~> 3.13\"},\n      {:postgrex, \">= 0.0.0\"},",
        ),
    )
    .unwrap();
    let cfg = std::fs::read_to_string(root.join("config/config.exs")).unwrap();
    std::fs::write(
        root.join("config/config.exs"),
        cfg.replacen(
            "import Config\n",
            "import Config\n\nconfig :shop, ecto_repos: [Shop.Repo]\n",
            1,
        ),
    )
    .unwrap();
    let (host, port, user, pass) = match pg.map(|s| s.splitn(4, ':').collect::<Vec<_>>()) {
        Some(p) if p.len() == 4 => (p[0], p[1], p[2], p[3]),
        _ => ("127.0.0.1", "5432", "postgres", "postgres"),
    };
    let mut dev = std::fs::read_to_string(root.join("config/dev.exs")).unwrap();
    dev.push_str(&format!(
        "\nconfig :shop, Shop.Repo,\n  username: {user:?},\n  password: {pass:?},\n  \
         hostname: {host:?},\n  port: {port},\n  database: \"shop_c23_gated_{}\",\n  \
         pool_size: 2\n",
        std::process::id()
    ));
    std::fs::write(root.join("config/dev.exs"), dev).unwrap();

    let mut store = TrustStore::in_memory();
    let token = store.trust(&root, None).unwrap();
    let root = token.root().to_owned();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    eprintln!("{}, project {}", tc.summary(), root.display());
    let queue = JobQueue::with_policy(sup.clone(), PriorityPolicy::Off);
    let e = Env {
        _sup: sup,
        _store: store,
        token,
        tc,
        queue,
        root,
        dir,
    };
    // The rest of the packages from the offline cache (the three above are already there).
    e.must(
        JobRequest::new(JobKind::DepsGet, &e.root).env("HEX_OFFLINE", "1"),
        "deps.get (offline)",
    );
    Some(e)
}

/// Phoenix's component warnings in compiler output: (project-relative file, 1-based line,
/// message).
fn component_warnings(out: &str) -> BTreeSet<(String, u32, String)> {
    let mut found = BTreeSet::new();
    let mut message: Option<String> = None;
    for line in out.lines() {
        let t = line.trim();
        if let Some(m) = t.strip_prefix("warning: ") {
            message = Some(m.to_owned());
            continue;
        }
        if let Some(at) = t.strip_prefix("└─ ")
            && let Some(m) = message.take()
        {
            if !m.contains(" for component ") {
                continue;
            }
            let loc = at.split(": ").next().unwrap_or(at);
            let mut parts = loc.split(':');
            let file = parts.next().unwrap_or("").to_owned();
            let n: u32 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
            if !file.starts_with("deps/") {
                found.insert((file, n, m));
            }
        }
    }
    found
}

/// Ours, over every project file with HEEx.
fn our_problems(root: &Path, f: &FrameworkFacts) -> BTreeSet<(String, u32, String)> {
    let mut found = BTreeSet::new();
    for file in &f.files {
        if file.is_dependency {
            continue;
        }
        let ext = file.path.extension().and_then(|e| e.to_str());
        if !matches!(ext, Some("ex" | "heex")) {
            continue;
        }
        let text = std::fs::read_to_string(&file.path).unwrap();
        let rel = file
            .path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        for p in f.check_heex(&file.path, &text) {
            let line = text[..p.range.0 as usize].matches('\n').count() as u32 + 1;
            found.insert((rel.clone(), line, p.message));
        }
    }
    found
}

#[test]
#[ignore = "needs Elixir and the phoenix-with-deps fixture; run with IRIDIS_ELIXIR_TESTS=1"]
fn phoenix_and_ecto_agree_with_mix() {
    if !enabled() {
        return;
    }
    let pg = std::env::var("IRIDIS_C23_PG").ok();
    let Some(e) = env(pg.as_deref()) else { return };

    // 1. HEEx checks against the compiler's warnings.
    let t = Instant::now();
    let (out, err) = e.must(e.task("compile", &[]), "compile");
    eprintln!("compile: {:.1} s", t.elapsed().as_secs_f64());
    let all = format!("{out}\n{err}");
    let phoenix = component_warnings(&all);
    let t = Instant::now();
    let facts = FrameworkFacts::build(&e.root, None);
    eprintln!(
        "facts: {:.2} ms ({} files, {} parsed)",
        t.elapsed().as_secs_f64() * 1000.0,
        facts.stats.files,
        facts.stats.parsed
    );
    let ours = our_problems(&e.root, &facts);
    for w in &phoenix {
        eprintln!("phoenix: {}:{}: {}", w.0, w.1, w.2);
    }
    assert!(
        phoenix.len() >= 7,
        "the bad file's mistakes are reported: {phoenix:#?}"
    );
    assert_eq!(
        phoenix.difference(&ours).collect::<Vec<_>>(),
        Vec::<&(String, u32, String)>::new(),
        "Phoenix warned and we did not"
    );
    assert_eq!(
        ours.difference(&phoenix).collect::<Vec<_>>(),
        Vec::<&(String, u32, String)>::new(),
        "we warned and Phoenix did not"
    );

    // 2. Routes.
    let t = Instant::now();
    let (out, err) = e.must(routes_request(&e.root, &e.root), "phx.routes");
    eprintln!("phx.routes: {:.1} s", t.elapsed().as_secs_f64());
    let mix = parse_routes(&out);
    let statics: Vec<_> = facts
        .routers()
        .into_iter()
        .flat_map(|(_, r)| r.routes.iter())
        .chain(facts.sockets().into_iter().map(|(_, s)| s))
        .collect();
    let c = compare(&statics, &mix);
    assert!(c.agrees(), "{c:#?}\n{out}\n{err}");
    assert_eq!(c.matched.len(), mix.len());
    assert_eq!(c.matched.len() + c.not_in_dev.len(), statics.len());
    eprintln!(
        "routes: {} matched, {} not in dev",
        c.matched.len(),
        c.not_in_dev.len()
    );

    // 3. Migrations.
    if pg.is_none() {
        eprintln!("skipped the migrations: set IRIDIS_C23_PG=host:port:user:password");
        return;
    }
    let versions: Vec<u64> = facts.migrations().iter().map(|(_, m)| m.version).collect();
    assert_eq!(versions.len(), 3);
    e.must(e.task("ecto.create", &[]), "ecto.create");
    e.must(
        e.task("ecto.migrate", &["--step", "2"]),
        "ecto.migrate --step 2",
    );
    let status = |e: &Env| -> Vec<(u64, bool)> {
        let req = MigrationCommand::Status
            .request(&e.root, &e.root)
            .env("HEX_OFFLINE", "1");
        let (out, _) = e.must(req, "ecto.migrations");
        let repos = parse_migrations(&out);
        assert_eq!(repos.len(), 1, "{out}");
        assert_eq!(repos[0].repo, "Shop.Repo");
        repos[0]
            .migrations
            .iter()
            .map(|m| (m.version, m.up))
            .collect()
    };
    let s = status(&e);
    assert_eq!(
        s.iter().map(|x| x.0).collect::<Vec<_>>(),
        versions,
        "the static migrations are Mix's"
    );
    assert_eq!(
        s.iter().map(|x| x.1).collect::<Vec<_>>(),
        [true, true, false]
    );
    let run = |e: &Env, cmd: MigrationCommand| {
        let req = cmd.request(&e.root, &e.root).env("HEX_OFFLINE", "1");
        e.must(req, &cmd.display());
    };
    run(&e, MigrationCommand::RollbackOne);
    assert_eq!(
        status(&e).iter().map(|x| x.1).collect::<Vec<_>>(),
        [true, false, false],
        "Roll Back One reverts the last one run"
    );
    run(&e, MigrationCommand::Migrate);
    assert_eq!(
        status(&e).iter().map(|x| x.1).collect::<Vec<_>>(),
        [true, true, true]
    );
    e.must(e.task("ecto.drop", &[]), "ecto.drop");
}
