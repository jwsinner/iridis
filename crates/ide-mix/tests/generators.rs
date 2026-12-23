//! C-17 generator preview against real Mix and Phoenix (ADRs 0510–0517): `phx.gen.live`
//! and `phx.gen.auth` on a copy of `fixtures/phoenix` run in the scratch copy, the diff is
//! byte-identical to what apply writes, one undo restores the project exactly, and the
//! project's own `deps/` and `_build/` are never written. Prints the timings the perf
//! report quotes.
//!
//! Ignored by default. Needs Elixir 1.18+ with Hex, and the fixture's packages in a Hex
//! cache (`~/.hex/packages/hexpm`, or `IRIDIS_HEX_CACHE`): the test copies the cache into
//! its own `HEX_HOME` and fetches with `HEX_OFFLINE=1`, so nothing talks to hex.pm.
//! `phx.gen.auth` needs `ecto_sql`, which the DB-free fixture lacks: the test adds it
//! (with `postgrex`, `db_connection` and a `Shop.Repo`) from the fetched
//! `phoenix-with-deps` fixture (`cargo xtask fixtures fetch phoenix-with-deps`), and skips
//! that part when it is not there.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test generators -- --ignored --nocapture
//! ```

#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ide_mix::generators::{
    ChangeKind, Control, GenSpec, Generator, PreviewEvent, PreviewRequest, StepAction, discover,
    preview, spec::Checks,
};
use ide_mix::jobs::JobQueue;
use ide_mix::toolchain::{Request, resolve};
use ide_mix::{ToolKind, Toolchain, TrustStore, TrustedProject};
use ide_proc::Supervisor;

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir and Hex on PATH");
    }
    on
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

/// Every file under `root` (relative path → bytes), `.git` aside.
fn tree(root: &Path, skip: &[&str]) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if skip
                .iter()
                .any(|s| rel == *s || rel.starts_with(&format!("{s}/")))
            {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            } else {
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Paths and mtimes under `root` (for "never written").
fn stamps(root: &Path) -> BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            out.insert(e.path(), (m.len(), m.modified().ok()));
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    out
}

struct Env {
    dir: PathBuf,
    sup: Supervisor,
    queue: JobQueue,
    hex_env: Vec<(OsString, OsString)>,
    _store: TrustStore,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Env {
    fn new(tag: &str) -> Option<Self> {
        let cache = std::env::var_os("IRIDIS_HEX_CACHE")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".hex")))?;
        if !cache.join("packages/hexpm/phoenix-1.8.19.tar").is_file() {
            eprintln!(
                "skipped: no Hex cache with the fixture's packages at {}",
                cache.display()
            );
            return None;
        }
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("generators-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = ide_mix::trust::canonical_root(&dir).unwrap();
        let hex = dir.join("hex-home");
        copy_dir(&cache.join("packages"), &hex.join("packages"));
        if cache.join("cache.bin").is_file() {
            std::fs::copy(cache.join("cache.bin"), hex.join("cache.bin")).unwrap();
        }
        let sup = Supervisor::new();
        Some(Env {
            queue: JobQueue::new(sup.clone()),
            sup,
            hex_env: vec![
                ("HEX_HOME".into(), hex.into_os_string()),
                ("HEX_OFFLINE".into(), "1".into()),
            ],
            dir,
            _store: TrustStore::in_memory(),
        })
    }

    /// `mix <args>` in `cwd` with the private Hex home; panics on failure.
    fn mix(&self, tc: &Toolchain, token: &TrustedProject, cwd: &Path, args: &[&str]) {
        let mut spec = tc.command(ToolKind::Mix).unwrap().args(args).cwd(cwd);
        for (k, v) in &self.hex_env {
            spec = spec.env(k, v);
        }
        let spec = spec
            .stdout(ide_proc::StdioMode::Piped)
            .stderr(ide_proc::StdioMode::Piped);
        let mut p = token.spawn(&self.sup, &spec).unwrap();
        let mut out = String::new();
        let mut so = p.take_stdout().unwrap();
        let mut se = p.take_stderr().unwrap();
        let t = std::thread::spawn(move || {
            let mut e = String::new();
            std::io::Read::read_to_string(&mut se, &mut e).ok();
            e
        });
        std::io::Read::read_to_string(&mut so, &mut out).ok();
        let err = t.join().unwrap();
        let exit = p.wait_timeout(Duration::from_secs(600)).unwrap().unwrap();
        assert_eq!(
            exit,
            ide_proc::ExitInfo::Code(0),
            "mix {args:?} failed:\n{out}\n{err}"
        );
    }

    /// A trusted copy of `fixtures/phoenix` with its dependencies fetched and compiled;
    /// `auth` adds `ecto_sql` and a repo.
    fn project(&mut self, name: &str, auth: bool) -> Option<(PathBuf, TrustedProject, Toolchain)> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/phoenix");
        let root = self.dir.join(name);
        copy_dir(&src, &root);
        if auth {
            let big = fixture_paths::cache_dir().join("phoenix-with-deps");
            if !big.join("deps/ecto_sql").is_dir() {
                eprintln!(
                    "skipped phx.gen.auth: phoenix-with-deps is not fetched ({})",
                    big.display()
                );
                return None;
            }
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
            std::fs::write(
                root.join("lib/shop/repo.ex"),
                "defmodule Shop.Repo do\n  use Ecto.Repo, otp_app: :shop, adapter: Ecto.Adapters.Postgres\nend\n",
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
        }
        let token = self._store.trust(&root, None).unwrap();
        let root = token.root().to_owned();
        let tc = resolve(&self.sup, &Request::trusted(&token));
        assert!(tc.is_usable(), "{}", tc.diagnostic_text());
        // The packages ecto_sql brings are already in deps/ and locked; the rest come from
        // the offline cache.
        if !auth {
            self.mix(&tc, &token, &root, &["deps.get"]);
        } else {
            let plain = self.dir.join("plain-deps");
            if !plain.exists() {
                let tmp = self.dir.join("fetch");
                copy_dir(&src, &tmp);
                let t2 = self._store.trust(&tmp, None).unwrap();
                self.mix(&tc, &t2, &tmp, &["deps.get"]);
                std::fs::rename(tmp.join("deps"), &plain).unwrap();
            }
            for e in std::fs::read_dir(&plain).unwrap().flatten() {
                let to = root.join("deps").join(e.file_name());
                if !to.exists() {
                    copy_dir(&e.path(), &to);
                }
            }
        }
        let t = Instant::now();
        self.mix(&tc, &token, &root, &["compile"]);
        println!("compile {name}: {:?}", t.elapsed());
        Some((root, token, tc))
    }
}

/// Runs a preview, answering nothing (the commands pass the flags that avoid questions).
fn run(
    env: &Env,
    root: &Path,
    token: &TrustedProject,
    tc: &Toolchain,
    spec: &GenSpec,
) -> ide_mix::generators::Preview {
    let checks = Checks {
        app_module: Some("Shop"),
        supported: Some(&discover(root).supported),
        installers: &[],
    };
    let command = spec.command(&checks).unwrap();
    println!("$ {}", command.display());
    let req = PreviewRequest {
        project: root.to_path_buf(),
        cwd_rel: None,
        command,
        env: Vec::new(),
        cache: env.dir.join("scratch"),
        mix_env: "dev".into(),
    };
    let control = Control::new();
    preview(&env.sup, &env.queue, token, tc, &req, &control, |e| {
        if let PreviewEvent::Prompt(q) = e {
            panic!("unexpected question: {q}");
        }
    })
    .unwrap_or_else(|e| panic!("{e}: {e:?}"))
}

/// Applies, checks the bytes, undoes, checks the project is back.
fn apply_and_undo(root: &Path, p: &ide_mix::generators::Preview) {
    let skip = ["_build", "deps"];
    let before = tree(root, &skip);
    let deps_before = stamps(&root.join("deps"));
    let build_before = stamps(&root.join("_build"));
    let t = Instant::now();
    let applied = p.changes.apply(&BTreeSet::new()).unwrap();
    let apply_t = t.elapsed();
    // Byte-identical: every file holds exactly the bytes the diff showed.
    let after = tree(root, &skip);
    for f in &p.changes.files {
        assert_eq!(
            after.get(&f.rel).map(Vec::as_slice),
            f.after.as_deref(),
            "{}",
            f.rel
        );
        assert_eq!(before.get(&f.rel).map(Vec::as_slice), f.before.as_deref());
    }
    // And nothing else changed.
    for (rel, bytes) in &after {
        if p.changes.get(rel).is_none() {
            assert_eq!(
                before.get(rel),
                Some(bytes),
                "{rel} changed but is not in the diff"
            );
        }
    }
    let t = Instant::now();
    let r = applied.undo(false).unwrap();
    let undo_t = t.elapsed();
    assert!(r.kept.is_empty());
    assert_eq!(
        tree(root, &skip),
        before,
        "undo restores the project exactly"
    );
    // The project's dependencies and build were never written.
    assert_eq!(stamps(&root.join("deps")), deps_before);
    assert_eq!(stamps(&root.join("_build")), build_before);
    let (c, m, d) = p.changes.counts();
    println!(
        "  {c} new, {m} edited, {d} deleted; apply {apply_t:?}, undo {undo_t:?}; \
         setup {:?} ({} files, {} copied, {} links, fresh {}), run {:?}, capture {:?}",
        p.timings.setup,
        p.setup.files,
        p.setup.copied,
        p.setup.links,
        p.setup.fresh,
        p.timings.run,
        p.timings.capture
    );
}

#[test]
#[ignore = "needs Elixir and a Hex cache; run with IRIDIS_ELIXIR_TESTS=1"]
fn phx_gen_live_preview_apply_undo() {
    if !enabled() {
        return;
    }
    let Some(mut env) = Env::new("live") else {
        return;
    };
    let (root, token, tc) = env.project("shop", false).unwrap();
    let build_before = stamps(&root.join("_build"));
    let mut spec = GenSpec::new(Generator::Live);
    spec.context = "Catalog".into();
    spec.schema = "Item".into();
    spec.table = "items".into();
    spec.fields = ide_mix::generators::fields::parse_fields(
        "name:string price:decimal tags:array:string status:enum:draft:live sku:string:unique",
    )
    .unwrap();
    spec.options.scope = ide_mix::generators::Scope::None;
    let p = run(&env, &root, &token, &tc, &spec);
    // The project was not touched by the preview.
    assert_eq!(stamps(&root.join("_build")), build_before);
    let rels: Vec<_> = p
        .changes
        .files
        .iter()
        .map(|f| (f.rel.as_str(), f.kind))
        .collect();
    println!("{rels:#?}");
    for want in [
        "lib/shop_web/live/item_live/index.ex",
        "lib/shop_web/live/item_live/form.ex",
        "lib/shop_web/live/item_live/show.ex",
        "lib/shop/catalog/item.ex",
        "test/shop_web/live/item_live_test.exs",
    ] {
        assert_eq!(
            p.changes.get(want).map(|f| f.kind),
            Some(ChangeKind::Created),
            "{want}"
        );
    }
    assert_eq!(
        p.changes.get("lib/shop/catalog.ex").map(|f| f.kind),
        Some(ChangeKind::Modified)
    );
    let migration = p
        .changes
        .files
        .iter()
        .find(|f| {
            f.rel.starts_with("priv/repo/migrations/") && f.rel.ends_with("_create_items.exs")
        })
        .expect("a migration");
    assert_eq!(migration.kind, ChangeKind::Created);
    // The routes and the migrate instruction.
    let routes = p
        .steps
        .iter()
        .find_map(|s| {
            s.actions.iter().find_map(|a| match a {
                StepAction::Routes { rel, snippet, .. } => Some((rel.clone(), snippet.clone())),
                _ => None,
            })
        })
        .expect("a routes step");
    assert_eq!(routes.0, "lib/shop_web/router.ex");
    assert!(routes.1.contains("live \"/items\", ItemLive.Index, :index"));
    assert!(p.steps.iter().any(|s| s.actions.contains(&StepAction::Run {
        args: vec!["ecto.migrate".into()],
        safe: false
    })));
    apply_and_undo(&root, &p);
    // Add the routes as part of the change: still byte-identical.
    let mut with_routes = p.changes.clone();
    let router = std::fs::read_to_string(root.join(&routes.0)).unwrap();
    let new = ide_mix::generators::steps::add_routes(
        &router,
        &routes.1,
        ide_mix::generators::steps::RouteScope::Browser,
    )
    .unwrap();
    with_routes.files.push(ide_mix::generators::FileChange {
        rel: routes.0.clone(),
        kind: ChangeKind::Modified,
        before: Some(router.into_bytes().into()),
        after: Some(new.into_bytes().into()),
        executable: false,
    });
    with_routes.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    let p2 = ide_mix::generators::Preview {
        changes: with_routes,
        ..p.clone()
    };
    apply_and_undo(&root, &p2);
    // A second preview reuses the scratch copy.
    let p3 = run(&env, &root, &token, &tc, &spec);
    // Only the files apply and undo rewrote (new mtimes) are copied again; the last
    // preview's new files are removed from the copy.
    assert!(!p3.setup.fresh);
    assert_eq!(p3.setup.copied, 3, "{:?}", p3.setup);
    assert_eq!(p3.setup.removed, 7, "{:?}", p3.setup);
    assert_eq!(p3.changes.files.len(), p.changes.files.len());
}

#[test]
#[ignore = "needs Elixir, a Hex cache and phoenix-with-deps; run with IRIDIS_ELIXIR_TESTS=1"]
fn phx_gen_auth_preview_apply_undo() {
    if !enabled() {
        return;
    }
    let Some(mut env) = Env::new("auth") else {
        return;
    };
    let Some((root, token, tc)) = env.project("shop", true) else {
        return;
    };
    let spec = GenSpec::new(Generator::Auth);
    let p = run(&env, &root, &token, &tc, &spec);
    let rels: Vec<_> = p
        .changes
        .files
        .iter()
        .map(|f| (f.rel.as_str(), f.kind))
        .collect();
    println!("{rels:#?}");
    for edited in [
        "mix.exs",
        "config/config.exs",
        "config/test.exs",
        "lib/shop_web/router.ex",
        "test/support/conn_case.ex",
    ] {
        assert_eq!(
            p.changes.get(edited).map(|f| f.kind),
            Some(ChangeKind::Modified),
            "{edited}"
        );
    }
    assert_eq!(
        p.changes.get("lib/shop/accounts/user.ex").map(|f| f.kind),
        Some(ChangeKind::Created)
    );
    assert!(p.steps.iter().any(|s| s.actions.contains(&StepAction::Run {
        args: vec!["deps.get".into()],
        safe: true
    })));
    apply_and_undo(&root, &p);
    // Again: the scratch keeps its build, so the project is not compiled from scratch.
    let p2 = run(&env, &root, &token, &tc, &spec);
    println!(
        "second auth preview: setup {:?}, run {:?} (first run {:?})",
        p2.timings.setup, p2.timings.run, p.timings.run
    );
    // Same files, and the migration's name (its timestamp) is the one the diff shows.
    let names = |p: &ide_mix::generators::Preview| -> Vec<String> {
        p.changes
            .files
            .iter()
            .map(|f| f.rel.clone())
            .filter(|r| !r.starts_with("priv/repo/migrations/"))
            .collect()
    };
    assert_eq!(names(&p2), names(&p));
}

/// Scratch setup on `fixtures/phoenix` and `phoenix-with-deps` (no Mix needed): fresh,
/// then up to date, then after one edit; and what copying or hard-linking `deps/` instead
/// of linking it would cost (ADR 0510). Prints the numbers the perf report quotes.
#[test]
#[ignore = "timing; run with --ignored --nocapture"]
fn scratch_setup_times() {
    use ide_mix::generators::Scratch;
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("scratch-times-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let phoenix = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/phoenix");
    let big = fixture_paths::cache_dir().join("phoenix-with-deps");
    for (name, src) in [("phoenix", phoenix), ("phoenix-with-deps", big)] {
        if !src.join("mix.exs").is_file() {
            println!("{name}: not fetched");
            continue;
        }
        // A private copy, so one file can be edited.
        let root = tmp.join(name);
        copy_dir(&src, &root);
        let root = ide_mix::trust::canonical_root(&root).unwrap();
        let cache = tmp.join(format!("cache-{name}"));
        let mut fresh = Vec::new();
        let mut warm = Vec::new();
        let mut edit = Vec::new();
        let mut stats = None;
        for i in 0..7 {
            let _ = std::fs::remove_dir_all(&cache);
            let s = Scratch::prepare(&root, &cache, "dev").unwrap();
            fresh.push(s.stats().elapsed);
            stats = Some(s.stats().clone());
            drop(s);
            let s = Scratch::prepare(&root, &cache, "dev").unwrap();
            warm.push(s.stats().elapsed);
            drop(s);
            std::fs::write(
                root.join("mix.exs"),
                format!(
                    "{}\n# {i}\n",
                    std::fs::read_to_string(root.join("mix.exs")).unwrap()
                ),
            )
            .unwrap();
            let s = Scratch::prepare(&root, &cache, "dev").unwrap();
            // The edited file, and the secret files copied for every run (ADR 1005).
            assert_eq!(s.stats().copied, 1 + s.stats().secrets, "{:?}", s.stats());
            edit.push(s.stats().elapsed);
        }
        let med = |v: &mut Vec<Duration>| {
            v.sort();
            v[v.len() / 2]
        };
        let st = stats.unwrap();
        println!(
            "{name}: {} files ({} KB), {} links; fresh p50 {:?}, up to date p50 {:?}, one edit p50 {:?}",
            st.files,
            st.bytes / 1024,
            st.links,
            med(&mut fresh),
            med(&mut warm),
            med(&mut edit)
        );
        if root.join("deps").is_dir() {
            let (mut files, mut bytes) = (0usize, 0u64);
            let t = Instant::now();
            fn cp(a: &Path, b: &Path, files: &mut usize, bytes: &mut u64, link: bool) {
                std::fs::create_dir_all(b).unwrap();
                for e in std::fs::read_dir(a).unwrap().flatten() {
                    let to = b.join(e.file_name());
                    let ft = e.file_type().unwrap();
                    if ft.is_dir() {
                        cp(&e.path(), &to, files, bytes, link);
                    } else if ft.is_file() {
                        *files += 1;
                        if link {
                            std::fs::hard_link(e.path(), &to).unwrap();
                        } else {
                            *bytes += std::fs::copy(e.path(), &to).unwrap();
                        }
                    }
                }
            }
            cp(
                &root.join("deps"),
                &tmp.join(format!("{name}-deps-copy")),
                &mut files,
                &mut bytes,
                false,
            );
            let copy = t.elapsed();
            let t = Instant::now();
            let mut n = 0;
            let mut b = 0;
            cp(
                &root.join("deps"),
                &tmp.join(format!("{name}-deps-links")),
                &mut n,
                &mut b,
                true,
            );
            println!(
                "{name} deps/: {files} files, {} MB: copy {copy:?}, hard links {:?}",
                bytes / (1 << 20),
                t.elapsed()
            );
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
