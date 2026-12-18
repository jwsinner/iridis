//! `cargo xtask bench instr|wall`: base-vs-head benchmark gates (tickets.md §3.5).
//!
//! Benchmarks are ordinary cargo bench targets, found by name: `benches/instr_*.rs` are
//! instruction-count benchmarks (gungraun, Callgrind), `benches/wall_*.rs` are wall-clock
//! benchmarks (criterion). The base commit is built from a git worktree at
//! `target/perf/base-src`, sharing the target directory, so dependencies build once.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::config::{BenchConfig, ZeroCost};
use super::waivers::Waivers;
use crate::util::{self, Date, Res, cargo, git, output, probe, rev_parse, run};

/// A cargo bench target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BenchTarget {
    /// Package name.
    pub package: String,
    /// Bench target name.
    pub name: String,
    /// `required-features` of the target.
    pub required_features: Vec<String>,
}

/// Bench targets named `<prefix>*` in the workspace at `dir`.
pub fn discover(dir: &Path, prefix: &str, only: &[String]) -> Res<Vec<BenchTarget>> {
    let meta =
        output(
            cargo()
                .current_dir(dir)
                .args(["metadata", "--no-deps", "--format-version", "1"]),
        )?;
    let meta: Value = serde_json::from_str(&meta).map_err(|e| format!("cargo metadata: {e}"))?;
    let mut out = Vec::new();
    for pkg in meta["packages"].as_array().into_iter().flatten() {
        let package = pkg["name"].as_str().unwrap_or_default().to_owned();
        if !only.is_empty() && !only.contains(&package) {
            continue;
        }
        for t in pkg["targets"].as_array().into_iter().flatten() {
            let is_bench = t["kind"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k == "bench"));
            let name = t["name"].as_str().unwrap_or_default();
            if is_bench && name.starts_with(prefix) {
                out.push(BenchTarget {
                    package: package.clone(),
                    name: name.to_owned(),
                    required_features: t["required-features"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|f| f.as_str().map(str::to_owned))
                        .collect(),
                });
            }
        }
    }
    out.sort_by(|a, b| (&a.package, &a.name).cmp(&(&b.package, &b.name)));
    Ok(out)
}

/// The cargo invocation for one bench target, built in `src` with the shared target dir.
fn cargo_bench(src: &Path, b: &BenchTarget, extra_features: &[String], no_run: bool) -> Command {
    let mut c = cargo();
    c.current_dir(src)
        .env("CARGO_TARGET_DIR", util::target_dir())
        .args(["bench", "--quiet", "-p", &b.package, "--bench", &b.name]);
    let features: Vec<String> = b
        .required_features
        .iter()
        .chain(extra_features)
        .map(|f| {
            if f.contains('/') {
                f.clone()
            } else {
                format!("{}/{f}", b.package)
            }
        })
        .collect();
    if !features.is_empty() {
        c.arg("--features").arg(features.join(","));
    }
    if no_run {
        c.arg("--no-run");
    }
    c
}

/// Which base to compare against.
pub enum BaseSpec {
    /// Default: merge base of HEAD and the PR base branch (`GITHUB_BASE_REF`) or main.
    Auto,
    /// An explicit revision.
    Rev(String),
    /// Head only, no comparison.
    None,
}

/// Resolves the base commit, or `None` when there is nothing to compare against.
pub fn resolve_base(root: &Path, spec: &BaseSpec) -> Res<Option<String>> {
    let rev = match spec {
        BaseSpec::None => return Ok(None),
        BaseSpec::Rev(r) => r.clone(),
        BaseSpec::Auto => {
            let upstream = std::env::var("GITHUB_BASE_REF")
                .ok()
                .filter(|b| !b.is_empty())
                .map(|b| format!("origin/{b}"))
                .into_iter()
                .chain(["origin/main".to_owned(), "main".to_owned()])
                .find(|r| rev_parse(root, r).is_ok())
                .ok_or("no base branch found (origin/main or main); pass --base <rev>")?;
            output(git(root).args(["merge-base", "HEAD", &upstream]))?
                .trim()
                .to_owned()
        }
    };
    let base = rev_parse(root, &rev)?;
    let head = rev_parse(root, "HEAD")?;
    if base == head && !util::is_dirty(root) {
        println!("bench: HEAD is the base commit and the tree is clean; measuring head only");
        return Ok(None);
    }
    Ok(Some(base))
}

/// Build metadata appended to the base checkout's package versions (see [`checkout_base`]).
pub const BASE_VERSION_TAG: &str = "iridis-base";

/// Checks out `commit` at `target/perf/base-src` (a detached git worktree) and returns it.
///
/// Cargo hashes a path package's artifacts by its path *relative to the workspace root*, so
/// without help the base checkout and the working tree would share artifact slots, and
/// cargo's mtime-based freshness check could hand the base run the head's binary (or the
/// reverse). Appending build metadata to every workspace package version in the base
/// checkout (`0.0.1+iridis-base`) gives its packages their own artifacts while registry
/// dependencies stay shared; version requirements ignore build metadata.
pub fn checkout_base(root: &Path, commit: &str) -> Res<PathBuf> {
    let dir = util::target_dir().join("perf/base-src");
    let _ = output(git(root).args(["worktree", "prune"]));
    if dir.join(".git").exists() {
        run(
            git(&dir).args(["checkout", "--quiet", "--detach", "--force", commit]),
            "git checkout (base)",
        )?;
    } else {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        run(
            git(root)
                .args(["worktree", "add", "--quiet", "--detach", "--force"])
                .arg(&dir)
                .arg(commit),
            "git worktree add (base)",
        )?;
    }
    tag_versions(&dir)?;
    Ok(dir)
}

/// Appends `+iridis-base` to `workspace.package.version` and to literal `package.version`s in
/// the manifests up to two levels below `dir` (the workspace layout, tickets.md §4).
fn tag_versions(dir: &Path) -> Res<()> {
    let mut manifests = vec![dir.join("Cargo.toml")];
    for level1 in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let p = level1.path();
        let name = level1.file_name();
        if !p.is_dir() || name == "target" || name == ".git" {
            continue;
        }
        manifests.push(p.join("Cargo.toml"));
        for level2 in std::fs::read_dir(&p).map_err(|e| e.to_string())?.flatten() {
            if level2.path().is_dir() {
                manifests.push(level2.path().join("Cargo.toml"));
            }
        }
    }
    for m in manifests.into_iter().filter(|m| m.is_file()) {
        let text = std::fs::read_to_string(&m).map_err(|e| e.to_string())?;
        let mut doc: toml_edit::DocumentMut =
            text.parse().map_err(|e| format!("{}: {e}", m.display()))?;
        let mut changed = false;
        for table in ["workspace", "package"] {
            let version = if table == "workspace" {
                doc.get_mut("workspace")
                    .and_then(|w| w.get_mut("package"))
                    .and_then(|p| p.get_mut("version"))
            } else {
                doc.get_mut("package").and_then(|p| p.get_mut("version"))
            };
            if let Some(v) = version
                && let Some(s) = v.as_str()
                && !s.contains('+')
            {
                *v = toml_edit::value(format!("{s}+{BASE_VERSION_TAG}"));
                changed = true;
            }
        }
        if changed {
            std::fs::write(&m, doc.to_string()).map_err(|e| format!("{}: {e}", m.display()))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Instruction counts

/// How Valgrind is run.
#[derive(Clone, Debug)]
enum Valgrind {
    Native,
    Docker { image: String },
}

fn valgrind(cfg: &BenchConfig) -> Res<Valgrind> {
    let forced = std::env::var("IRIDIS_VALGRIND").unwrap_or_default();
    if forced != "docker" && probe("valgrind", &["--version"]).is_some() {
        return Ok(Valgrind::Native);
    }
    if forced == "native" {
        return Err("IRIDIS_VALGRIND=native but `valgrind --version` fails".into());
    }
    if probe("docker", &["version", "--format", "{{.Server.Version}}"]).is_none() {
        return Err(
            "instruction counts need Valgrind (Linux): install it (apt install valgrind) or \
             Docker (the harness then runs Valgrind in a container)"
                .into(),
        );
    }
    let image = cfg.instr.docker_image.clone();
    if probe("docker", &["image", "inspect", &image]).is_none() {
        println!("bench: building {image} (Valgrind container, once)");
        let dockerfile = util::root().join("perf/docker/valgrind.Dockerfile");
        run(
            Command::new("docker")
                .args(["build", "-t", &image, "-f"])
                .arg(&dockerfile)
                .arg(util::root().join("perf/docker")),
            "docker build",
        )?;
    }
    Ok(Valgrind::Docker { image })
}

fn locked_version(root: &Path, package: &str) -> Res<String> {
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).map_err(|e| e.to_string())?;
    let lock: toml::Table = toml::from_str(&lock).map_err(|e| format!("Cargo.lock: {e}"))?;
    lock.get("package")
        .and_then(|p| p.as_array())
        .into_iter()
        .flatten()
        .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(package))
        .and_then(|p| p.get("version")?.as_str().map(str::to_owned))
        .ok_or_else(|| format!("{package} is not in Cargo.lock"))
}

/// `gungraun-runner` matching the locked gungraun version: `GUNGRAUN_RUNNER`, then `PATH`,
/// else installed once into `target/tools/`.
fn gungraun_runner(root: &Path) -> Res<PathBuf> {
    let version = locked_version(root, "gungraun")?;
    let ok = |p: &Path| {
        probe(p, &["--version"]).is_some_and(|v| v.split_whitespace().any(|w| w == version))
    };
    if let Some(p) = std::env::var_os("GUNGRAUN_RUNNER").map(PathBuf::from)
        && ok(&p)
    {
        return Ok(p);
    }
    if ok(Path::new("gungraun-runner")) {
        return Ok(PathBuf::from("gungraun-runner"));
    }
    let dir = util::target_dir().join(format!("tools/gungraun-runner-{version}"));
    let exe = dir
        .join("bin")
        .join(format!("gungraun-runner{}", std::env::consts::EXE_SUFFIX));
    if !ok(&exe) {
        println!(
            "bench: installing gungraun-runner {version} into {}",
            dir.display()
        );
        run(
            cargo()
                .args([
                    "install",
                    "--locked",
                    "--quiet",
                    "gungraun-runner",
                    "--version",
                ])
                .arg(format!("={version}"))
                .arg("--root")
                .arg(&dir),
            "cargo install gungraun-runner",
        )?;
    }
    Ok(exe)
}

/// Instruction counts by benchmark id (`package::bench::group::function[.id]`).
pub type Counts = BTreeMap<String, u64>;

struct InstrEnv {
    runner: PathBuf,
    valgrind: Valgrind,
    tmp: PathBuf,
}

impl InstrEnv {
    fn new(root: &Path, cfg: &BenchConfig) -> Res<InstrEnv> {
        let tmp = util::target_dir().join("perf/tmp");
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        Ok(InstrEnv {
            runner: gungraun_runner(root)?,
            valgrind: valgrind(cfg)?,
            tmp,
        })
    }

    /// Runs `benches` from source tree `src` and collects counts. `home` is wiped first.
    fn run(
        &self,
        src: &Path,
        benches: &[BenchTarget],
        extra_features: &[String],
        home: &Path,
    ) -> Res<Counts> {
        let _ = std::fs::remove_dir_all(home);
        std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
        for b in benches {
            let mut c = cargo_bench(src, b, extra_features, false);
            c.env("GUNGRAUN_RUNNER", &self.runner)
                .env("TMPDIR", &self.tmp)
                .arg("--")
                .arg(format!("--home={}", home.display()))
                .arg("--save-summary=json");
            if let Valgrind::Docker { image } = &self.valgrind {
                let mut mounts = vec![util::root(), util::target_dir()];
                mounts.dedup_by(|a, b| a.starts_with(b));
                let mut args = String::from("run --rm -i");
                if let (Some(u), Some(g)) = (probe("id", &["-u"]), probe("id", &["-g"])) {
                    let _ = write!(args, " --user {u}:{g}");
                }
                for m in mounts {
                    let _ = write!(args, " -v {0}:{0}", m.display());
                }
                let _ = write!(args, " -w {} {image}", src.display());
                c.arg("--tool-runner=docker")
                    .arg(format!("--tool-runner-args={args}"));
            }
            run(&mut c, &format!("cargo bench {}/{}", b.package, b.name))?;
        }
        collect_counts(home)
    }
}

fn collect_counts(home: &Path) -> Res<Counts> {
    let mut out = Counts::new();
    let mut stack = vec![home.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let p = e.map_err(|e| e.to_string())?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n == "summary.json") {
                let package = p
                    .strip_prefix(home)
                    .ok()
                    .and_then(|r| r.components().next())
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .unwrap_or_default();
                let (id, ir) = parse_summary(&package, &p)?;
                out.insert(id, ir);
            }
        }
    }
    Ok(out)
}

fn parse_summary(package: &str, path: &Path) -> Res<(String, u64)> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let module = v["module_path"].as_str().unwrap_or_default();
    let mut id = format!("{package}::{module}");
    if let Some(i) = v["id"].as_str() {
        id.push('.');
        id.push_str(i);
    }
    let ir = v["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["tool"] == "Callgrind")
        .and_then(|p| p["data"]["total"]["metrics"]["Ir"]["values"]["new"].as_u64())
        .ok_or_else(|| format!("{}: no Callgrind Ir", path.display()))?;
    Ok((id, ir))
}

/// Outcome of one benchmark comparison.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Within the threshold.
    Ok,
    /// Better by more than the threshold.
    Improved,
    /// Worse by more than the threshold: fails.
    Regressed,
    /// Worse by more than the threshold, covered by a waiver for `ticket`.
    Waived(String),
    /// Only in head.
    New,
    /// Only in base.
    Removed,
}

/// One row of a comparison report.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Benchmark id.
    pub id: String,
    /// Base value.
    pub base: Option<f64>,
    /// Head value.
    pub head: Option<f64>,
    /// Change in percent.
    pub pct: Option<f64>,
    /// Verdict.
    pub status: Status,
}

/// Compares instruction counts.
pub fn compare_counts(
    base: &Counts,
    head: &Counts,
    max_pct: f64,
    waivers: &Waivers,
    today: Date,
) -> Vec<Row> {
    let mut ids: Vec<&String> = base.keys().chain(head.keys()).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let (b, h) = (base.get(id).copied(), head.get(id).copied());
            let pct = match (b, h) {
                (Some(b), Some(h)) if b > 0 => Some((h as f64 - b as f64) / b as f64 * 100.0),
                (Some(_), Some(h)) => Some(if h == 0 { 0.0 } else { f64::INFINITY }),
                _ => None,
            };
            let status = verdict(id, b.is_some(), h.is_some(), pct, max_pct, waivers, today);
            Row {
                id: id.clone(),
                base: b.map(|x| x as f64),
                head: h.map(|x| x as f64),
                pct,
                status,
            }
        })
        .collect()
}

fn verdict(
    id: &str,
    in_base: bool,
    in_head: bool,
    pct: Option<f64>,
    max_pct: f64,
    waivers: &Waivers,
    today: Date,
) -> Status {
    match (in_base, in_head, pct) {
        (false, _, _) => Status::New,
        (_, false, _) => Status::Removed,
        (_, _, Some(p)) if p > max_pct => match waivers.for_benchmark(id, p, today) {
            Some(w) => Status::Waived(w.ticket.clone()),
            None => Status::Regressed,
        },
        (_, _, Some(p)) if p < -max_pct => Status::Improved,
        _ => Status::Ok,
    }
}

/// Zero-cost pairs that don't hold in `head`, as messages.
pub fn zero_cost_failures(pairs: &[ZeroCost], head: &Counts) -> Vec<String> {
    let mut out = Vec::new();
    for z in pairs {
        match (head.get(&z.bench), head.get(&z.same_as)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => out.push(format!(
                "{} costs {a} instructions but must equal {} ({b}): {}",
                z.bench, z.same_as, z.reason
            )),
            // Filtered out of this run (e.g. `--package`): nothing to check.
            (None, None) => {}
            _ => out.push(format!(
                "zero-cost pair {} / {}: one of them did not run",
                z.bench, z.same_as
            )),
        }
    }
    out
}

fn fmt_num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        // Thousands separators make instruction counts readable.
        let s = format!("{}", x as i64);
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 && c != '-' {
                out.push(',');
            }
            out.push(c);
        }
        out
    } else {
        format!("{x:.3}")
    }
}

/// Markdown table of `rows`.
pub fn report(title: &str, unit: &str, rows: &[Row]) -> String {
    let mut s = format!(
        "### {title}\n\n| Benchmark | Base ({unit}) | Head ({unit}) | Change | |\n|---|---:|---:|---:|---|\n"
    );
    for r in rows {
        let cell = |v: Option<f64>| v.map(fmt_num).unwrap_or_else(|| "–".into());
        let pct = r
            .pct
            .map(|p| format!("{p:+.2}%"))
            .unwrap_or_else(|| "–".into());
        let st = match &r.status {
            Status::Ok => "ok".to_owned(),
            Status::Improved => "improved".to_owned(),
            Status::Regressed => "**REGRESSED**".to_owned(),
            Status::Waived(t) => format!("waived ({t})"),
            Status::New => "new".to_owned(),
            Status::Removed => "removed".to_owned(),
        };
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {pct} | {st} |",
            r.id,
            cell(r.base),
            cell(r.head)
        );
    }
    s
}

fn publish_report(kind: &str, md: &str) {
    print!("\n{md}\n");
    let dir = util::target_dir().join("perf").join(kind);
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join("report.md"), md);
    }
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(summary) {
            let _ = writeln!(f, "{md}");
        }
    }
}

/// Options shared by both bench commands.
pub struct BenchOpts {
    /// Base selection.
    pub base: BaseSpec,
    /// Only these packages (empty = all).
    pub packages: Vec<String>,
    /// Re-measure the base even if cached.
    pub rebuild_base: bool,
    /// Run the harness self-test instead.
    pub selftest: bool,
    /// Today, for waivers.
    pub today: Date,
}

fn load_counts(path: &Path) -> Option<Counts> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn save_counts(path: &Path, c: &Counts) -> Res<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        path,
        serde_json::to_string_pretty(c).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", path.display()))
}

/// `cargo xtask bench instr`.
pub fn instr(opts: &BenchOpts) -> Res<()> {
    let root = util::root();
    let cfg = BenchConfig::load(&root)?;
    if opts.selftest {
        return instr_selftest(&root, &cfg);
    }
    let waivers = Waivers::load(&root)?;
    let benches = discover(&root, "instr_", &opts.packages)?;
    if benches.is_empty() {
        println!("bench instr: no benches/instr_*.rs targets");
        return Ok(());
    }
    let env = InstrEnv::new(&root, &cfg)?;
    let work = util::target_dir().join("perf/instr");
    let base = match resolve_base(&root, &opts.base)? {
        None => None,
        Some(commit) => {
            let mut key = commit.clone();
            if !opts.packages.is_empty() {
                key.push('-');
                key.push_str(&opts.packages.join("+"));
            }
            let cache = work.join(format!("base-{key}.json"));
            match load_counts(&cache).filter(|_| !opts.rebuild_base) {
                Some(c) => {
                    println!("bench instr: base {commit} (cached {})", cache.display());
                    Some(c)
                }
                None => {
                    println!("bench instr: measuring base {commit}");
                    let src = checkout_base(&root, &commit)?;
                    let base_benches = discover(&src, "instr_", &opts.packages)?;
                    let c = env.run(&src, &base_benches, &[], &work.join("home-base"))?;
                    save_counts(&cache, &c)?;
                    Some(c)
                }
            }
        }
    };
    println!("bench instr: measuring head (working tree)");
    let head = env.run(&root, &benches, &[], &work.join("home-head"))?;
    save_counts(&work.join("head.json"), &head)?;

    let rows = compare_counts(
        base.as_ref().unwrap_or(&Counts::new()),
        &head,
        cfg.instr.max_regression_pct,
        &waivers,
        opts.today,
    );
    let title = if base.is_some() {
        format!(
            "Instruction counts (Callgrind Ir), head vs base; fails above +{}%",
            cfg.instr.max_regression_pct
        )
    } else {
        "Instruction counts (Callgrind Ir), head only".to_owned()
    };
    publish_report("instr", &report(&title, "Ir", &rows));
    let mut failures: Vec<String> = rows
        .iter()
        .filter(|r| r.status == Status::Regressed)
        .map(|r| {
            format!(
                "{} regressed {:+.2}% (limit {}%)",
                r.id,
                r.pct.unwrap_or(0.0),
                cfg.instr.max_regression_pct
            )
        })
        .collect();
    failures.extend(zero_cost_failures(&cfg.instr.zero_cost, &head));
    if failures.is_empty() {
        println!("bench instr: ok");
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Proves the gate: identical builds give identical counts; a deliberately slowed sample
/// (feature `ide-perf/selftest-slow`) fails it; `mark()` without `trace` is free.
fn instr_selftest(root: &Path, cfg: &BenchConfig) -> Res<()> {
    let env = InstrEnv::new(root, cfg)?;
    let benches: Vec<BenchTarget> = discover(root, "instr_markers", &["ide-perf".to_owned()])?
        .into_iter()
        .filter(|b| b.name == "instr_markers")
        .collect();
    let work = util::target_dir().join("perf/instr-selftest");
    let a = env.run(root, &benches, &[], &work.join("a"))?;
    let a2 = env.run(root, &benches, &[], &work.join("a2"))?;
    let slow = env.run(
        root,
        &benches,
        &["selftest-slow".to_owned()],
        &work.join("slow"),
    )?;
    let none = Waivers::default();
    let today = Date::today();
    let max = cfg.instr.max_regression_pct;
    let mut problems = Vec::new();

    let same = compare_counts(&a, &a2, max, &none, today);
    if same.iter().any(|r| r.pct != Some(0.0)) {
        problems.push("two runs of the same build gave different counts".to_owned());
    }
    let rows = compare_counts(&a, &slow, max, &none, today);
    publish_report(
        "instr-selftest",
        &report("Self-test: normal vs `selftest-slow` build", "Ir", &rows),
    );
    let sample = "ide-perf::instr_markers::selftest::sample.kib16";
    let regressed: Vec<&str> = rows
        .iter()
        .filter(|r| r.status == Status::Regressed)
        .map(|r| r.id.as_str())
        .collect();
    if regressed != [sample] {
        problems.push(format!(
            "expected exactly {sample} to fail the gate, got {regressed:?}"
        ));
    }
    let zc = zero_cost_failures(&cfg.instr.zero_cost, &a);
    if !zc.is_empty() {
        problems.extend(zc);
    }
    if problems.is_empty() {
        let pct = rows
            .iter()
            .find(|r| r.id == sample)
            .and_then(|r| r.pct)
            .unwrap_or(0.0);
        println!(
            "bench instr --selftest: ok (deterministic; slowed sample {pct:+.1}% fails the \
             +{max}% gate; mark() without `trace` costs 0 instructions)"
        );
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

// ---------------------------------------------------------------------------------------
// Wall clock

/// Criterion change estimate for one benchmark.
#[derive(Clone, Debug, PartialEq)]
pub struct WallChange {
    /// Benchmark id.
    pub id: String,
    /// Base median, ns.
    pub base_ns: f64,
    /// Head median, ns.
    pub head_ns: f64,
    /// Relative change of the median (0.05 = +5%).
    pub change: f64,
    /// Lower bound of its confidence interval.
    pub lower: f64,
    /// Upper bound of its confidence interval.
    pub upper: f64,
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// Reads criterion's `change/estimates.json` files under `home/<package>/<bench>/`.
fn collect_wall(home: &Path) -> Res<(Vec<WallChange>, BTreeMap<String, f64>)> {
    let mut changes = Vec::new();
    let mut heads = BTreeMap::new();
    let mut stack = vec![home.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let bench_json = p.join("new/benchmark.json");
            if let Some(meta) = read_json(&bench_json) {
                let rel = p.strip_prefix(home).map_err(|e| e.to_string())?;
                let mut comps = rel.components().map(|c| c.as_os_str().to_string_lossy());
                let package = comps.next().unwrap_or_default();
                let target = comps.next().unwrap_or_default();
                let id = format!(
                    "{package}::{target}::{}",
                    meta["full_id"].as_str().unwrap_or_default()
                );
                let head_ns = read_json(&p.join("new/estimates.json"))
                    .and_then(|v| v["median"]["point_estimate"].as_f64())
                    .unwrap_or(f64::NAN);
                heads.insert(id.clone(), head_ns);
                if let (Some(ch), Some(base)) = (
                    read_json(&p.join("change/estimates.json")),
                    read_json(&p.join("base/estimates.json")),
                ) {
                    let m = &ch["median"];
                    changes.push(WallChange {
                        id,
                        base_ns: base["median"]["point_estimate"]
                            .as_f64()
                            .unwrap_or(f64::NAN),
                        head_ns,
                        change: m["point_estimate"].as_f64().unwrap_or(f64::NAN),
                        lower: m["confidence_interval"]["lower_bound"]
                            .as_f64()
                            .unwrap_or(f64::NAN),
                        upper: m["confidence_interval"]["upper_bound"]
                            .as_f64()
                            .unwrap_or(f64::NAN),
                    });
                }
            } else {
                stack.push(p);
            }
        }
    }
    changes.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((changes, heads))
}

/// The wall-clock gate: a regression is significant (the interval excludes zero) and larger
/// than `max_pct`.
pub fn wall_regressed(c: &WallChange, max_pct: f64) -> bool {
    c.lower > 0.0 && c.change * 100.0 > max_pct
}

#[derive(Clone, Copy)]
enum CriterionBaseline {
    Save,
    Compare,
    None,
}

struct WallRun<'a> {
    cfg: &'a BenchConfig,
    sample_size: u32,
    measurement_s: u32,
    warm_up_s: u32,
}

impl WallRun<'_> {
    fn run(
        &self,
        src: &Path,
        benches: &[BenchTarget],
        extra_features: &[String],
        home: &Path,
        baseline: CriterionBaseline,
    ) -> Res<()> {
        for b in benches {
            // Build first, outside the reserved cores; then run pinned.
            run(
                &mut cargo_bench(src, b, extra_features, true),
                &format!("cargo bench --no-run {}/{}", b.package, b.name),
            )?;
            let mut c = match std::env::var("IRIDIS_BENCH_CPUS") {
                Ok(cpus) if !cpus.is_empty() && cfg!(target_os = "linux") => {
                    let inner = cargo_bench(src, b, extra_features, false);
                    let mut t = Command::new("taskset");
                    t.args(["-c", &cpus]).arg(inner.get_program());
                    t.args(inner.get_args());
                    for (k, v) in inner.get_envs() {
                        if let Some(v) = v {
                            t.env(k, v);
                        }
                    }
                    t.current_dir(src);
                    t
                }
                _ => cargo_bench(src, b, extra_features, false),
            };
            c.env("CRITERION_HOME", home.join(&b.package).join(&b.name))
                .arg("--")
                .args(["--noplot", "--sample-size"])
                .arg(self.sample_size.to_string())
                .arg("--warm-up-time")
                .arg(self.warm_up_s.to_string())
                .arg("--measurement-time")
                .arg(self.measurement_s.to_string())
                .arg("--confidence-level")
                .arg(self.cfg.wall.confidence_level.to_string());
            match baseline {
                CriterionBaseline::Save => {
                    c.args(["--save-baseline", "base"]);
                }
                CriterionBaseline::Compare => {
                    c.args(["--baseline-lenient", "base"]);
                }
                CriterionBaseline::None => {}
            }
            run(&mut c, &format!("cargo bench {}/{}", b.package, b.name))?;
        }
        Ok(())
    }
}

fn wall_rows(
    changes: &[WallChange],
    heads: &BTreeMap<String, f64>,
    max_pct: f64,
    waivers: &Waivers,
    today: Date,
) -> Vec<Row> {
    let mut rows: Vec<Row> = changes
        .iter()
        .map(|c| {
            let status = if wall_regressed(c, max_pct) {
                match waivers.for_benchmark(&c.id, c.change * 100.0, today) {
                    Some(w) => Status::Waived(w.ticket.clone()),
                    None => Status::Regressed,
                }
            } else if c.upper < 0.0 && -c.change * 100.0 > max_pct {
                Status::Improved
            } else {
                Status::Ok
            };
            Row {
                id: c.id.clone(),
                base: Some(c.base_ns),
                head: Some(c.head_ns),
                pct: Some(c.change * 100.0),
                status,
            }
        })
        .collect();
    for (id, h) in heads {
        if !changes.iter().any(|c| &c.id == id) {
            rows.push(Row {
                id: id.clone(),
                base: None,
                head: Some(*h),
                pct: None,
                status: Status::New,
            });
        }
    }
    rows
}

/// `cargo xtask bench wall`.
pub fn wall(opts: &BenchOpts) -> Res<()> {
    let root = util::root();
    let cfg = BenchConfig::load(&root)?;
    let waivers = Waivers::load(&root)?;
    let max = cfg.wall.max_regression_pct;
    let runner = WallRun {
        cfg: &cfg,
        sample_size: cfg.wall.sample_size,
        measurement_s: cfg.wall.measurement_time_s,
        warm_up_s: cfg.wall.warm_up_time_s,
    };
    let home = util::target_dir().join("perf/wall");
    let _ = std::fs::remove_dir_all(&home);
    if opts.selftest {
        // Short runs: the slowed sample is ~2x, far outside the noise.
        let quick = WallRun {
            sample_size: 20,
            measurement_s: 2,
            warm_up_s: 1,
            ..runner
        };
        let benches: Vec<BenchTarget> = discover(&root, "wall_sample", &["ide-perf".to_owned()])?;
        quick.run(&root, &benches, &[], &home, CriterionBaseline::Save)?;
        quick.run(
            &root,
            &benches,
            &["selftest-slow".to_owned()],
            &home,
            CriterionBaseline::Compare,
        )?;
        let (changes, heads) = collect_wall(&home)?;
        let rows = wall_rows(&changes, &heads, max, &Waivers::default(), opts.today);
        publish_report(
            "wall-selftest",
            &report(
                "Self-test: normal vs `selftest-slow` (median ns)",
                "ns",
                &rows,
            ),
        );
        return if rows.iter().any(|r| r.status == Status::Regressed) {
            println!("bench wall --selftest: ok (the slowed sample fails the gate)");
            Ok(())
        } else {
            Err("bench wall --selftest: the slowed sample did not fail the gate".into())
        };
    }
    let benches = discover(&root, "wall_", &opts.packages)?;
    if benches.is_empty() {
        println!("bench wall: no benches/wall_*.rs targets");
        return Ok(());
    }
    let base = resolve_base(&root, &opts.base)?;
    if let Some(commit) = &base {
        println!("bench wall: measuring base {commit}");
        let src = checkout_base(&root, commit)?;
        let base_benches = discover(&src, "wall_", &opts.packages)?;
        runner.run(&src, &base_benches, &[], &home, CriterionBaseline::Save)?;
    }
    println!("bench wall: measuring head (working tree)");
    let mode = if base.is_some() {
        CriterionBaseline::Compare
    } else {
        CriterionBaseline::None
    };
    runner.run(&root, &benches, &[], &home, mode)?;
    let (changes, heads) = collect_wall(&home)?;
    let rows = wall_rows(&changes, &heads, max, &waivers, opts.today);
    publish_report(
        "wall",
        &report(
            &format!(
                "Wall clock (criterion median), head vs base; fails on a significant regression above +{max}%"
            ),
            "ns",
            &rows,
        ),
    );
    let failures: Vec<String> = rows
        .iter()
        .filter(|r| r.status == Status::Regressed)
        .map(|r| format!("{} regressed {:+.2}%", r.id, r.pct.unwrap_or(0.0)))
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(xs: &[(&str, u64)]) -> Counts {
        xs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    #[test]
    fn instr_gate_thresholds() {
        let base = counts(&[("a", 1000), ("b", 1000), ("c", 1000), ("gone", 5)]);
        let head = counts(&[("a", 1010), ("b", 1011), ("c", 900), ("new", 7)]);
        let rows = compare_counts(&base, &head, 1.0, &Waivers::default(), Date::today());
        let st: Vec<(&str, &Status)> = rows.iter().map(|r| (r.id.as_str(), &r.status)).collect();
        assert_eq!(
            st,
            [
                ("a", &Status::Ok), // exactly +1.0% passes
                ("b", &Status::Regressed),
                ("c", &Status::Improved),
                ("gone", &Status::Removed),
                ("new", &Status::New),
            ]
        );
    }

    #[test]
    fn waivers_cover_bounded_regressions() {
        let w = Waivers::parse(
            "[[waiver]]\nbenchmark = \"b\"\nallow_pct = 2.0\nticket = \"B-01\"\nreason = \"x\"\n\
             created = 2026-12-01\nexpires = 2026-12-30\n",
        )
        .unwrap();
        let base = counts(&[("b", 1000)]);
        let d = Date::parse("2026-12-18").unwrap();
        let rows = compare_counts(&base, &counts(&[("b", 1015)]), 1.0, &w, d);
        assert_eq!(rows[0].status, Status::Waived("B-01".into()));
        let rows = compare_counts(&base, &counts(&[("b", 1030)]), 1.0, &w, d);
        assert_eq!(rows[0].status, Status::Regressed);
        let late = Date::parse("2026-12-31").unwrap();
        let rows = compare_counts(&base, &counts(&[("b", 1015)]), 1.0, &w, late);
        assert_eq!(rows[0].status, Status::Regressed);
    }

    #[test]
    fn zero_cost_pairs() {
        let z = vec![ZeroCost {
            bench: "m".into(),
            same_as: "e".into(),
            reason: "r".into(),
        }];
        assert!(zero_cost_failures(&z, &counts(&[("m", 5), ("e", 5)])).is_empty());
        assert_eq!(
            zero_cost_failures(&z, &counts(&[("m", 6), ("e", 5)])).len(),
            1
        );
        assert_eq!(zero_cost_failures(&z, &counts(&[("e", 5)])).len(), 1);
        assert!(zero_cost_failures(&z, &counts(&[])).is_empty());
    }

    #[test]
    fn wall_gate_needs_significance_and_size() {
        let c = |change: f64, lower: f64| WallChange {
            id: "x".into(),
            base_ns: 1.0,
            head_ns: 1.0,
            change,
            lower,
            upper: change + 0.01,
        };
        assert!(wall_regressed(&c(0.08, 0.02), 5.0));
        assert!(!wall_regressed(&c(0.08, -0.01), 5.0), "not significant");
        assert!(
            !wall_regressed(&c(0.04, 0.02), 5.0),
            "significant but small"
        );
    }

    #[test]
    fn base_versions_get_build_metadata() {
        let dir = std::env::temp_dir().join(format!("xtask-tag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("crates/a")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"0.0.1\" # keep\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("crates/a/Cargo.toml"),
            "[package]\nname = \"a\"\nversion = \"1.2.3\"\n",
        )
        .unwrap();
        tag_versions(&dir).unwrap();
        tag_versions(&dir).unwrap(); // idempotent
        let root = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(root.contains("version = \"0.0.1+iridis-base\""), "{root}");
        let a = std::fs::read_to_string(dir.join("crates/a/Cargo.toml")).unwrap();
        assert!(a.contains("version = \"1.2.3+iridis-base\""), "{a}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn numbers_are_readable() {
        assert_eq!(fmt_num(5005.0), "5,005");
        assert_eq!(fmt_num(1234567.0), "1,234,567");
        assert_eq!(fmt_num(12.5), "12.500");
    }

    #[test]
    fn summaries_parse() {
        let dir = std::env::temp_dir().join(format!("xtask-summary-{}", std::process::id()));
        let leaf = dir.join("pkg/instr_x/group/f.id");
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(
            leaf.join("summary.json"),
            r#"{"module_path":"instr_x::group::f","id":"id","profiles":[{"tool":"Callgrind",
               "data":{"total":{"metrics":{"Ir":{"values":{"new":42}}},"regressions":[]}}}]}"#,
        )
        .unwrap();
        let c = collect_counts(&dir).unwrap();
        assert_eq!(c, counts(&[("pkg::instr_x::group::f.id", 42)]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
