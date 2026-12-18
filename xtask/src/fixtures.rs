//! `cargo xtask fixtures …`: the fixtures listed in `fixtures/manifest.toml` (ticket A-03;
//! ADRs 0180–0183).
//!
//! - `committed` fixtures live in `fixtures/` and need nothing.
//! - `git` fixtures are real open-source projects: cloned at a pinned commit, `mix.lock`
//!   checked against its pinned SHA-256, `mix deps.get --check-locked` run with a pinned
//!   Elixir/OTP/Hex in an isolated `MIX_HOME`/`HEX_HOME`, and the fetched `deps/` checked
//!   against a pinned digest. Nothing else of the project runs (no compile).
//! - `generated` fixtures are written by `fixtures/support/elixir_gen.rs` and checked
//!   against their pinned SHA-256; `tree` fixtures are directory trees built here.
//!
//! Everything goes to the cache directory of `fixtures/support/fixture_paths.rs`
//! (`IRIDIS_FIXTURES_DIR`, default `<target>/fixtures`). Each fixture is assembled in a
//! temporary directory, renamed into place, and its stamp file written last; a fixture
//! whose stamp matches the manifest is verified offline and left alone.

use std::fmt::Write as _;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use sha2::{Digest, Sha256};

#[path = "../../fixtures/support/elixir_gen.rs"]
pub mod elixir_gen;
#[path = "../../fixtures/support/fixture_paths.rs"]
pub mod fixture_paths;

use crate::util::{self, Res};

/// `fixtures/manifest.toml`.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Schema version (1).
    pub schema: u32,
    /// The fixtures, in display order.
    #[serde(rename = "fixture")]
    pub fixtures: Vec<Fixture>,
}

/// How a fixture is produced.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Committed under `fixtures/`.
    Committed,
    /// A pinned git checkout with fetched deps, in the cache.
    Git,
    /// One generated Elixir file, in the cache.
    Generated,
    /// A generated directory tree, in the cache.
    Tree,
    /// Made by the perf harness itself (an empty folder, the e2e scenario set).
    Harness,
}

/// One `[[fixture]]` entry.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    /// Name used by `perf/budgets.toml`, benches and `cargo xtask fixtures`.
    pub name: String,
    /// How it is produced.
    pub kind: Kind,
    /// Spec reference (§11.1 item, ticket).
    #[allow(dead_code)] // documentation for readers of the manifest; parsed to validate it
    pub spec: String,
    /// What it is.
    #[allow(dead_code)] // documentation for readers of the manifest; parsed to validate it
    pub description: String,
    /// Licence of the fixture itself (SPDX).
    pub licence: String,
    /// Budgets measured on it.
    #[serde(default)]
    pub budgets: Vec<String>,
    /// Size, as measured when the pin was last changed.
    #[serde(default)]
    pub size: String,
    /// The command that produces it.
    #[allow(dead_code)] // documentation for readers of the manifest; parsed to validate it
    pub produced_by: String,
    /// Free-form note.
    #[serde(default)]
    #[allow(dead_code)] // documentation for readers of the manifest; parsed to validate it
    pub note: Option<String>,
    /// `committed`: path relative to the workspace root.
    #[serde(default)]
    pub path: Option<String>,
    /// `git`: clone URL.
    #[serde(default)]
    pub url: Option<String>,
    /// `git`: full commit id.
    #[serde(default)]
    pub commit: Option<String>,
    /// `git`: project directory inside the checkout ("" = the root).
    #[serde(default)]
    pub subdir: Option<String>,
    /// `git`: SHA-256 of the project's `mix.lock`.
    #[serde(default)]
    pub lock_sha256: Option<String>,
    /// `git`: digest of `deps/` after `mix deps.get` (see [`tree_digest`]).
    #[serde(default)]
    pub deps_sha256: Option<String>,
    /// `git`: Elixir version used for `mix deps.get`.
    #[serde(default)]
    pub elixir: Option<String>,
    /// `git`: OTP version used for `mix deps.get`.
    #[serde(default)]
    pub otp: Option<String>,
    /// `git`: Hex version installed into the isolated `MIX_HOME`.
    #[serde(default)]
    pub hex: Option<String>,
    /// `git`: summary of the dependencies' licences.
    #[serde(default)]
    pub deps_licences: Option<String>,
    /// `generated`: generator and version.
    #[serde(default)]
    pub generator: Option<String>,
    /// `generated`: seed.
    #[serde(default)]
    pub seed: Option<u64>,
    /// `generated`: minimum line count.
    #[serde(default)]
    pub lines: Option<usize>,
    /// `generated`: file name in the fixture directory.
    #[serde(default)]
    pub file: Option<String>,
    /// `generated`/`tree`: SHA-256 of the file, or digest of the tree.
    #[serde(default)]
    pub sha256: Option<String>,
}

impl Fixture {
    fn req<'a>(&self, v: &'a Option<String>, key: &str) -> Res<&'a str> {
        v.as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("fixture {}: manifest lacks `{key}`", self.name))
    }
}

/// Reads and validates `fixtures/manifest.toml`.
pub fn load_manifest() -> Res<Manifest> {
    parse_manifest(fixture_paths::MANIFEST)
}

/// Parses and validates a manifest text.
pub fn parse_manifest(text: &str) -> Res<Manifest> {
    let m: Manifest = toml::from_str(text).map_err(|e| format!("fixtures/manifest.toml: {e}"))?;
    if m.schema != 1 {
        return Err(format!(
            "fixtures/manifest.toml: unknown schema {}",
            m.schema
        ));
    }
    let mut errs = Vec::new();
    for (i, f) in m.fixtures.iter().enumerate() {
        if m.fixtures[..i].iter().any(|g| g.name == f.name) {
            errs.push(format!("{}: duplicate name", f.name));
        }
        let need: &[(&str, &Option<String>)] = match f.kind {
            Kind::Committed => &[("path", &f.path)],
            Kind::Git => &[
                ("url", &f.url),
                ("commit", &f.commit),
                ("lock_sha256", &f.lock_sha256),
                ("deps_sha256", &f.deps_sha256),
                ("elixir", &f.elixir),
                ("otp", &f.otp),
                ("hex", &f.hex),
                ("deps_licences", &f.deps_licences),
            ],
            Kind::Generated => &[
                ("generator", &f.generator),
                ("file", &f.file),
                ("sha256", &f.sha256),
            ],
            Kind::Tree => &[("generator", &f.generator), ("sha256", &f.sha256)],
            Kind::Harness => &[],
        };
        for (k, v) in need {
            if v.as_deref().is_none_or(str::is_empty) {
                errs.push(format!(
                    "{}: `{k}` is required for kind {:?}",
                    f.name, f.kind
                ));
            }
        }
        if f.kind == Kind::Git && f.commit.as_deref().is_some_and(|c| !is_hex(c, 40)) {
            errs.push(format!(
                "{}: `commit` must be a full 40-hex commit id",
                f.name
            ));
        }
        for h in [&f.lock_sha256, &f.deps_sha256, &f.sha256]
            .into_iter()
            .flatten()
        {
            if !is_hex(h, 64) {
                errs.push(format!("{}: {h:?} is not a SHA-256", f.name));
            }
        }
        if f.kind == Kind::Generated {
            match elixir_gen::spec(&f.name) {
                None => errs.push(format!("{}: not a spec in elixir_gen::ALL", f.name)),
                Some(s) => {
                    if f.seed != Some(s.seed)
                        || f.lines != Some(s.min_lines)
                        || f.file.as_deref() != Some(s.file)
                    {
                        errs.push(format!(
                            "{}: seed/lines/file disagree with elixir_gen ({}, {}, {})",
                            f.name, s.seed, s.min_lines, s.file
                        ));
                    }
                }
            }
        }
        if let Some(p) = &f.path
            && !util::root().join(p).is_dir()
        {
            errs.push(format!("{}: path {p} does not exist", f.name));
        }
    }
    if errs.is_empty() {
        Ok(m)
    } else {
        Err(format!("fixtures/manifest.toml:\n  {}", errs.join("\n  ")))
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Lower-case hex of a byte slice.
fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// SHA-256 of `bytes`, lower-case hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn sha256_file(p: &Path) -> Res<String> {
    let mut h = Sha256::new();
    let mut f = fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", p.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// Digest of a directory tree: SHA-256 over the sorted lines `<path>\0<sha256 of file>\n`
/// (symlinks: `<path>\0-> <target>\n`), paths relative to `dir` with `/` separators.
/// `.git` directories are skipped (their pack files differ between clones of the same
/// commit), and so are Mix's `.fetch` markers. Also returns (files, bytes).
pub fn tree_digest(dir: &Path) -> Res<(String, u64, u64)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        for e in fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let ft = e.file_type().map_err(|e| e.to_string())?;
            if ft.is_symlink() {
                let t = fs::read_link(e.path()).map_err(|e| e.to_string())?;
                entries.push((r, format!("-> {}", t.to_string_lossy().replace('\\', "/"))));
            } else if ft.is_dir() {
                if name != ".git" {
                    stack.push((e.path(), r));
                }
            } else if name != ".fetch" {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                entries.push((r, sha256_file(&e.path())?));
            }
        }
    }
    entries.sort();
    let mut h = Sha256::new();
    for (p, d) in &entries {
        h.update(p.as_bytes());
        h.update([0]);
        h.update(d.as_bytes());
        h.update(b"\n");
    }
    Ok((hex(&h.finalize()), files, bytes))
}

/// Files and bytes under `dir`, split into (`.git`, `deps`, everything else).
fn sizes(dir: &Path) -> [(u64, u64); 3] {
    let mut out = [(0u64, 0u64); 3];
    let mut stack = vec![(dir.to_path_buf(), 2usize)];
    while let Some((d, class)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let c = match (class, e.file_name().to_str()) {
                    (2, Some(".git")) => 0,
                    (2, Some("deps")) if d == dir => 1,
                    _ => class,
                };
                stack.push((e.path(), c));
            } else {
                out[class].0 += 1;
                out[class].1 += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    out
}

fn mb(b: u64) -> String {
    format!("{:.1} MB", b as f64 / 1e6)
}

// ---------------------------------------------------------------------------------------
// Toolchain

struct Toolchain {
    /// Directories to put first on PATH (empty: use PATH as is).
    path: Vec<PathBuf>,
    label: String,
}

fn toolchains_root() -> PathBuf {
    if let Some(d) = std::env::var_os("IRIDIS_TOOLCHAINS").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .unwrap_or_default();
    PathBuf::from(home).join(".local/iridis-toolchains")
}

fn mix_program() -> &'static str {
    if cfg!(windows) { "mix.bat" } else { "mix" }
}

fn toolchain(f: &Fixture) -> Res<Toolchain> {
    let elixir = f.req(&f.elixir, "elixir")?;
    let otp = f.req(&f.otp, "otp")?;
    let major = otp.split('.').next().unwrap_or(otp);
    let root = toolchains_root();
    let ex = root.join(format!("elixir-{elixir}-otp-{major}/bin"));
    let erl = root.join(format!("otp-{otp}/bin"));
    if ex.is_dir() && erl.is_dir() {
        return Ok(Toolchain {
            path: vec![ex, erl],
            label: format!("Elixir {elixir} / OTP {otp} ({})", root.display()),
        });
    }
    // No pinned toolchain here (CI, another machine): use the `elixir` on PATH. The
    // fetched deps are still checked against the pinned digest, which is what matters.
    let found = util::probe(
        if cfg!(windows) {
            "elixir.bat"
        } else {
            "elixir"
        },
        &[
            "-e",
            "IO.write(System.version() <> \" \" <> System.otp_release())",
        ],
    )
    .ok_or_else(|| {
        format!(
            "fixture {}: needs Elixir {elixir} / OTP {otp}: not under {} and no `elixir` on PATH",
            f.name,
            root.display()
        )
    })?;
    if found != format!("{elixir} {major}") {
        eprintln!(
            "fixtures: warning: {} pins Elixir {elixir} / OTP {major}; using Elixir/OTP {found} from PATH",
            f.name
        );
    }
    Ok(Toolchain {
        path: Vec::new(),
        label: format!("Elixir/OTP {found} (PATH)"),
    })
}

/// `mix` with the toolchain first on PATH and an isolated Mix/Hex home under the cache.
/// Inherited `MIX_*`/`HEX_*` variables are dropped (no API keys, no foreign build paths),
/// except the mirror and CA settings a restricted network needs.
fn mix(tc: &Toolchain, cache: &Path, dir: &Path) -> Command {
    let mut c = match tc.path.first() {
        Some(bin) => {
            let mut c = Command::new(bin.join(mix_program()));
            let mut paths = tc.path.clone();
            paths.extend(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            ));
            if let Ok(p) = std::env::join_paths(paths) {
                c.env("PATH", p);
            }
            c
        }
        None => Command::new(mix_program()),
    };
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if (k.starts_with("MIX_") || k.starts_with("HEX_"))
            && !matches!(
                k.as_ref(),
                "HEX_MIRROR" | "HEX_CACERTS_PATH" | "HEX_BUILDS_URL"
            )
        {
            c.env_remove(k.as_ref());
        }
    }
    c.current_dir(dir)
        .env("MIX_HOME", cache.join(".mix-home"))
        .env("HEX_HOME", cache.join(".hex-home"))
        .env("MIX_ENV", "dev")
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    c
}

fn git(dir: &Path) -> Command {
    let mut c = util::git(dir);
    c.env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
    c
}

/// Runs `cmd`, appending its output to `log`; on failure the error names the log.
fn logged(cmd: &mut Command, log: &Path, what: &str) -> Res<()> {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("{}: {e}", log.display()))?;
    let _ = writeln!(f, "\n$ {what}");
    let out = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("{what}: could not start {:?}: {e}", cmd.get_program()))?;
    let _ = f.write_all(&out.stdout);
    let _ = f.write_all(&out.stderr);
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{what} failed ({}); see {}",
            out.status,
            log.display()
        ))
    }
}

// ---------------------------------------------------------------------------------------
// Stamps and locks

fn read_stamp(cache: &Path, name: &str) -> Option<String> {
    fs::read_to_string(fixture_paths::stamp_path(cache, name)).ok()
}

fn write_stamp(cache: &Path, name: &str, pairs: &[(&str, String)]) -> Res<()> {
    let mut s = String::from("# Written by `cargo xtask fixtures fetch`; delete to refetch.\n");
    for (k, v) in pairs {
        let _ = writeln!(s, "{k} = \"{v}\"");
    }
    let p = fixture_paths::stamp_path(cache, name);
    let tmp = p.with_extension("stamp.tmp");
    fs::write(&tmp, s).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))
}

/// An exclusive per-fixture lock file; stale after an hour (a crashed fetch).
struct Lock(PathBuf);

impl Lock {
    fn take(cache: &Path, name: &str) -> Res<Lock> {
        let p = cache.join(format!(".{name}.lock"));
        let start = SystemTime::now();
        loop {
            match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(mut f) => {
                    let _ = write!(f, "{}", std::process::id());
                    return Ok(Lock(p));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .unwrap_or_default();
                    if age > Duration::from_secs(3600) {
                        let _ = fs::remove_file(&p);
                        continue;
                    }
                    if start.elapsed().unwrap_or_default() > Duration::from_secs(900) {
                        return Err(format!("{} is held by another fetch", p.display()));
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(e) => return Err(format!("{}: {e}", p.display())),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Moves `tmp` to `dest`, replacing what was there.
fn install(tmp: &Path, dest: &Path) -> Res<()> {
    if dest.exists() {
        let old = dest.with_file_name(format!(
            ".old-{}-{}",
            dest.file_name().unwrap_or_default().to_string_lossy(),
            std::process::id()
        ));
        fs::rename(dest, &old).map_err(|e| format!("{}: {e}", dest.display()))?;
        let _ = fs::remove_dir_all(&old);
    }
    fs::rename(tmp, dest).map_err(|e| format!("{} -> {}: {e}", tmp.display(), dest.display()))
}

/// Removes leftovers of interrupted fetches of `name` (call with the lock held).
fn clean_leftovers(cache: &Path, name: &str) {
    let Ok(rd) = fs::read_dir(cache) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(&format!(".tmp-{name}-")) || n.starts_with(&format!(".old-{name}-")) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

// ---------------------------------------------------------------------------------------
// git fixtures

/// Offline check of a fetched git fixture against the manifest.
fn verify_git(f: &Fixture, dir: &Path) -> Res<()> {
    let commit = f.req(&f.commit, "commit")?;
    let head = util::rev_parse(dir, "HEAD")?;
    if head != commit {
        return Err(format!(
            "{}: checkout is at {head}, manifest pins {commit}",
            f.name
        ));
    }
    let status = util::output(git(dir).args(["status", "--porcelain"]))?;
    if !status.trim().is_empty() {
        return Err(format!(
            "{}: checkout has changes:\n{}",
            f.name,
            status.lines().take(10).collect::<Vec<_>>().join("\n")
        ));
    }
    let root = project_root(f, dir);
    let lock = sha256_file(&root.join("mix.lock"))?;
    let want = f.req(&f.lock_sha256, "lock_sha256")?;
    if lock != want {
        return Err(format!(
            "{}: mix.lock SHA-256 {lock}, manifest pins {want}",
            f.name
        ));
    }
    let (deps, files, bytes) = tree_digest(&root.join("deps"))?;
    let want = f.req(&f.deps_sha256, "deps_sha256")?;
    if deps != want {
        return Err(format!(
            "{}: deps/ digest {deps} ({files} files, {}), manifest pins {want}",
            f.name,
            mb(bytes)
        ));
    }
    Ok(())
}

fn project_root(f: &Fixture, checkout: &Path) -> PathBuf {
    match f.subdir.as_deref() {
        Some(s) if !s.is_empty() => checkout.join(s),
        _ => checkout.to_path_buf(),
    }
}

fn stamp_matches(f: &Fixture, cache: &Path) -> bool {
    read_stamp(cache, &f.name).is_some_and(|s| {
        fixture_paths::stamp_value(&s, "commit") == f.commit.as_deref()
            && fixture_paths::stamp_value(&s, "lock_sha256") == f.lock_sha256.as_deref()
            && fixture_paths::stamp_value(&s, "deps_sha256") == f.deps_sha256.as_deref()
    })
}

fn fetch_git(f: &Fixture, cache: &Path, force: bool) -> Res<()> {
    let dest = cache.join(&f.name);
    if !force && stamp_matches(f, cache) && verify_git(f, &dest).is_ok() {
        println!("{}: up to date ({})", f.name, dest.display());
        return Ok(());
    }
    let _lock = Lock::take(cache, &f.name)?;
    if !force && stamp_matches(f, cache) && verify_git(f, &dest).is_ok() {
        println!(
            "{}: fetched by another process ({})",
            f.name,
            dest.display()
        );
        return Ok(());
    }
    clean_leftovers(cache, &f.name);
    let url = f.req(&f.url, "url")?;
    let commit = f.req(&f.commit, "commit")?;
    let tmp = cache.join(format!(".tmp-{}-{}", f.name, std::process::id()));
    let log = cache.join(format!("{}.log", f.name));
    let _ = fs::remove_file(&log);
    let tc = toolchain(f)?;
    println!(
        "{}: fetching {url} @ {commit} (log: {})",
        f.name,
        log.display()
    );

    fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    logged(git(&tmp).args(["init", "-q"]), &log, "git init")?;
    logged(
        git(&tmp).args(["remote", "add", "origin", url]),
        &log,
        "git remote add",
    )?;
    let sub = f.subdir.as_deref().filter(|s| !s.is_empty());
    if let Some(s) = sub {
        logged(
            git(&tmp).args(["sparse-checkout", "set", s]),
            &log,
            "git sparse-checkout",
        )?;
    }
    let mut fetch = git(&tmp);
    fetch.args(["fetch", "--quiet", "--depth", "1", "--no-tags"]);
    if sub.is_some() {
        fetch.arg("--filter=blob:none");
    }
    logged(fetch.args(["origin", commit]), &log, "git fetch")?;
    logged(
        git(&tmp).args([
            "-c",
            "advice.detachedHead=false",
            "checkout",
            "-q",
            "--detach",
            "FETCH_HEAD",
        ]),
        &log,
        "git checkout",
    )?;
    let head = util::rev_parse(&tmp, "HEAD")?;
    if head != commit {
        return Err(format!("{}: fetched {head}, expected {commit}", f.name));
    }
    let root = project_root(f, &tmp);
    let lock_want = f.req(&f.lock_sha256, "lock_sha256")?;
    let lock = sha256_file(&root.join("mix.lock"))?;
    if lock != lock_want {
        return Err(format!(
            "{}: mix.lock SHA-256 {lock}, manifest pins {lock_want}",
            f.name
        ));
    }

    let hex_v = f.req(&f.hex, "hex")?;
    let hex_archive = cache
        .join(".mix-home/archives")
        .join(format!("hex-{hex_v}"));
    if !hex_archive.exists() {
        logged(
            mix(&tc, cache, &root).args(["local.hex", hex_v, "--force"]),
            &log,
            &format!("mix local.hex {hex_v}"),
        )?;
    }
    println!("{}: mix deps.get with {}", f.name, tc.label);
    logged(
        mix(&tc, cache, &root).args(["deps.get", "--check-locked"]),
        &log,
        "mix deps.get --check-locked",
    )?;
    if sha256_file(&root.join("mix.lock"))? != lock_want {
        return Err(format!("{}: mix deps.get changed mix.lock", f.name));
    }
    let (deps, files, bytes) = tree_digest(&root.join("deps"))?;
    let want = f.req(&f.deps_sha256, "deps_sha256")?;
    if deps != want {
        return Err(format!(
            "{}: fetched deps/ digest {deps} ({files} files, {}) differs from the pinned {want}.\n  \
             If the pin is being changed on purpose, put the new digest in fixtures/manifest.toml.\n  \
             The fetch was kept in {} for inspection.",
            f.name,
            mb(bytes),
            tmp.display()
        ));
    }
    install(&tmp, &dest)?;
    let [g, d, s] = sizes(&dest);
    write_stamp(
        cache,
        &f.name,
        &[
            ("name", f.name.clone()),
            ("kind", "git".into()),
            ("commit", commit.into()),
            ("lock_sha256", lock),
            ("deps_sha256", deps),
            ("toolchain", tc.label.clone()),
            ("hex", hex_v.into()),
            ("fetched", util::utc_stamp(util::unix_now_secs())),
            ("source", format!("{} files, {}", s.0, mb(s.1))),
            ("deps", format!("{} files, {}", d.0, mb(d.1))),
            ("git", format!("{} files, {}", g.0, mb(g.1))),
        ],
    )?;
    println!(
        "{}: ok — source {} files / {}, deps {} files / {}, .git {}",
        f.name,
        s.0,
        mb(s.1),
        d.0,
        mb(d.1),
        mb(g.1)
    );
    Ok(())
}

// ---------------------------------------------------------------------------------------
// generated fixtures

fn fetch_generated(f: &Fixture, cache: &Path, force: bool) -> Res<()> {
    let spec =
        elixir_gen::spec(&f.name).ok_or_else(|| format!("{}: not a generated spec", f.name))?;
    let want = f.req(&f.sha256, "sha256")?;
    let dir = cache.join(&f.name);
    let file = dir.join(spec.file);
    let stamped = read_stamp(cache, &f.name)
        .is_some_and(|s| fixture_paths::stamp_value(&s, "sha256") == Some(want));
    if !force && stamped && sha256_file(&file).ok().as_deref() == Some(want) {
        println!("{}: up to date ({})", f.name, file.display());
        return Ok(());
    }
    let text = elixir_gen::generate(&spec);
    let got = sha256(text.as_bytes());
    if got != want {
        return Err(format!(
            "{}: generator output {got} differs from the pinned {want}; bump GENERATOR_VERSION \
             and the manifest if the change is intended",
            f.name
        ));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, &text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, &file).map_err(|e| format!("{}: {e}", file.display()))?;
    write_stamp(
        cache,
        &f.name,
        &[
            ("name", f.name.clone()),
            ("kind", "generated".into()),
            (
                "generator",
                format!("elixir_gen v{}", elixir_gen::GENERATOR_VERSION),
            ),
            ("sha256", got),
            ("lines", text.lines().count().to_string()),
            ("bytes", text.len().to_string()),
        ],
    )?;
    println!(
        "{}: wrote {} ({} lines, {})",
        f.name,
        file.display(),
        text.lines().count(),
        mb(text.len() as u64)
    );
    Ok(())
}

// ---------------------------------------------------------------------------------------
// tree fixtures (spec §11.1 item 6: path/platform)

/// Writes the `path-platform` tree into `dir`; returns notes about what this OS can't
/// represent.
pub fn build_path_platform(dir: &Path) -> Res<Vec<String>> {
    let w = |rel: &str, body: &[u8]| -> Res<()> {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(&p, body).map_err(|e| format!("{}: {e}", p.display()))
    };
    let module = |m: &str| format!("defmodule {m} do\n  def hello, do: :world\nend\n");
    w(
        "mix.exs",
        b"defmodule PathPlatform.MixProject do\n  use Mix.Project\n\n  def project do\n    \
          [app: :path_platform, version: \"0.1.0\", elixir: \"~> 1.18\", deps: []]\n  end\nend\n",
    )?;
    w(
        ".formatter.exs",
        b"[inputs: [\"{mix,.formatter}.exs\", \"{config,lib,test}/**/*.{ex,exs}\"]]\n",
    )?;
    w(".gitignore", b"/_build/\n/deps/\n")?;
    w("lib/path_platform.ex", module("PathPlatform").as_bytes())?;
    // Spaces, punctuation and non-ASCII names; NFC and NFD spellings of the same name
    // (macOS normalizes, Linux and Windows don't).
    w(
        "lib/with space/a file.ex",
        module("PathPlatform.WithSpace").as_bytes(),
    )?;
    w(
        "lib/ünïcödé/café.ex",
        module("PathPlatform.Cafe").as_bytes(),
    )?;
    w(
        "lib/nfd/cafe\u{301}.ex",
        module("PathPlatform.CafeNfd").as_bytes(),
    )?;
    w(
        "lib/日本語/モジュール.ex",
        module("PathPlatform.Japanese").as_bytes(),
    )?;
    w(
        "lib/emoji/🚀_launch.ex",
        module("PathPlatform.Launch").as_bytes(),
    )?;
    w(
        "lib/punct/(parens) [brackets] {braces} #hash %pct & amp.ex",
        module("PathPlatform.Punct").as_bytes(),
    )?;
    w(
        "lib/dots/.hidden.ex",
        module("PathPlatform.Hidden").as_bytes(),
    )?;
    w(
        "lib/dots/many.dots.in.name.ex",
        module("PathPlatform.Dots").as_bytes(),
    )?;
    // Line endings and encodings.
    w(
        "lib/crlf.ex",
        b"defmodule PathPlatform.Crlf do\r\n  def hello, do: :world\r\nend\r\n",
    )?;
    w(
        "lib/bom.ex",
        b"\xEF\xBB\xBFdefmodule PathPlatform.Bom do\n  def hello, do: :world\nend\n",
    )?;
    w(
        "lib/no_newline_at_end.ex",
        b"defmodule PathPlatform.NoEol do\nend",
    )?;
    // A path just under Windows' legacy MAX_PATH (260) once the fixture root is prefixed.
    let mut deep = String::from("lib/deep");
    while deep.len() < 180 {
        deep.push_str("/nested_directory");
    }
    w(
        &format!("{deep}/leaf.ex"),
        module("PathPlatform.Deep").as_bytes(),
    )?;
    w("test/test_helper.exs", b"ExUnit.start()\n")?;
    w(
        "test/path_platform_test.exs",
        b"defmodule PathPlatformTest do\n  use ExUnit.Case\n  test \"hello\", do: assert PathPlatform.hello() == :world\nend\n",
    )?;
    let mut notes = Vec::new();
    // Case-only differences: two files on a case-sensitive file system, one elsewhere.
    w(
        "lib/case/Readme.ex",
        module("PathPlatform.CaseUpper").as_bytes(),
    )?;
    if !dir.join("lib/case/readme.ex").exists() {
        w(
            "lib/case/readme.ex",
            module("PathPlatform.CaseLower").as_bytes(),
        )?;
    } else {
        notes.push("case-insensitive file system: lib/case has one file".into());
    }
    // Symlinks: to a file, to a directory, dangling, and a loop.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let links: [(&str, &str); 4] = [
            ("lib/links/to_file.ex", "../path_platform.ex"),
            ("lib/links/to_dir", "../with space"),
            ("lib/links/dangling.ex", "../does_not_exist.ex"),
            ("lib/links/loop", "."),
        ];
        fs::create_dir_all(dir.join("lib/links")).map_err(|e| e.to_string())?;
        for (l, t) in links {
            symlink(t, dir.join(l)).map_err(|e| format!("symlink {l}: {e}"))?;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        fs::create_dir_all(dir.join("lib/links")).map_err(|e| e.to_string())?;
        let ok = symlink_file("..\\path_platform.ex", dir.join("lib/links/to_file.ex")).is_ok()
            && symlink_dir("..\\with space", dir.join("lib/links/to_dir")).is_ok();
        if !ok {
            notes.push(
                "symlinks need Developer Mode or admin rights on Windows; lib/links is empty \
                 (junctions are not created by this generator)"
                    .into(),
            );
        }
    }
    Ok(notes)
}

fn fetch_tree(f: &Fixture, cache: &Path, force: bool) -> Res<()> {
    if f.name != "path-platform" {
        return Err(format!("{}: no tree generator", f.name));
    }
    let dest = cache.join(&f.name);
    let stamped = read_stamp(cache, &f.name)
        .is_some_and(|s| fixture_paths::stamp_value(&s, "generator") == f.generator.as_deref());
    if !force && stamped && dest.is_dir() {
        println!("{}: up to date ({})", f.name, dest.display());
        return Ok(());
    }
    let _lock = Lock::take(cache, &f.name)?;
    clean_leftovers(cache, &f.name);
    let tmp = cache.join(format!(".tmp-{}-{}", f.name, std::process::id()));
    let notes = build_path_platform(&tmp)?;
    let (digest, files, _) = tree_digest(&tmp)?;
    let want = f.req(&f.sha256, "sha256")?;
    // The pin is the Linux tree; other OSes differ in what they can represent (case,
    // normalization, symlink rights) and record their own digest in the stamp.
    if cfg!(target_os = "linux") && digest != want {
        return Err(format!(
            "{}: tree digest {digest}, manifest pins {want}",
            f.name
        ));
    }
    install(&tmp, &dest)?;
    write_stamp(
        cache,
        &f.name,
        &[
            ("name", f.name.clone()),
            ("kind", "tree".into()),
            ("generator", f.generator.clone().unwrap_or_default()),
            ("sha256", digest),
            ("files", files.to_string()),
            ("notes", notes.join("; ")),
        ],
    )?;
    for n in &notes {
        println!("{}: note: {n}", f.name);
    }
    println!("{}: wrote {} ({files} files)", f.name, dest.display());
    Ok(())
}

// ---------------------------------------------------------------------------------------
// licences

/// Licences declared by each dependency under `deps/`: `hex_metadata.config` for Hex
/// packages, `licenses:` in `mix.exs` or the first lines of `LICENSE*` for git deps.
pub fn dep_licences(deps: &Path) -> Res<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut names: Vec<PathBuf> = fs::read_dir(deps)
        .map_err(|e| format!("{}: {e}", deps.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    names.sort();
    for d in names {
        let name = d
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let lic = fs::read_to_string(d.join("hex_metadata.config"))
            .ok()
            .and_then(|m| erlang_licenses(&m))
            .or_else(|| {
                fs::read_to_string(d.join("mix.exs"))
                    .ok()
                    .and_then(|m| mix_licenses(&m))
            })
            .or_else(|| licence_file_guess(&d))
            .unwrap_or_else(|| "UNKNOWN".into());
        out.push((name, lic));
    }
    Ok(out)
}

fn erlang_licenses(meta: &str) -> Option<String> {
    let at = meta.find("<<\"licenses\">>")?;
    let rest = &meta[at + 14..];
    let end = rest.find("]}")?;
    let v: Vec<&str> = rest[..end]
        .split("<<\"")
        .skip(1)
        .filter_map(|s| s.split("\">>").next())
        .collect();
    (!v.is_empty()).then(|| v.join(" OR "))
}

fn mix_licenses(mix: &str) -> Option<String> {
    let at = mix.find("licenses:")?;
    let rest = &mix[at..];
    let open = rest.find('[')?;
    let close = rest.find(']')?;
    let v: Vec<&str> = rest[open + 1..close]
        .split('"')
        .skip(1)
        .step_by(2)
        .collect();
    (!v.is_empty()).then(|| v.join(" OR "))
}

fn licence_file_guess(dir: &Path) -> Option<String> {
    let rd = fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_uppercase();
        if !(n.starts_with("LICENSE") || n.starts_with("LICENCE") || n.starts_with("COPYING")) {
            continue;
        }
        let text = fs::read_to_string(e.path()).ok()?;
        let head: String = text
            .chars()
            .take(1500)
            .collect::<String>()
            .to_ascii_lowercase();
        let guess = if head.contains("apache license") {
            "Apache-2.0 (LICENSE file)"
        } else if head.contains("permission is hereby granted, free of charge") {
            "MIT (LICENSE file)"
        } else if head.contains("redistribution and use in source and binary forms") {
            "BSD (LICENSE file)"
        } else if head.contains("permission to use, copy, modify, and/or distribute") {
            "ISC (LICENSE file)"
        } else if head.contains("gnu lesser general public") {
            "LGPL (LICENSE file)"
        } else if head.contains("gnu general public") || head.contains("gnu affero") {
            "GPL (LICENSE file)"
        } else if head.contains("mozilla public license") {
            "MPL-2.0 (LICENSE file)"
        } else {
            "see LICENSE file"
        };
        return Some(guess.into());
    }
    None
}

fn is_copyleft(l: &str) -> bool {
    let u = l.to_ascii_uppercase();
    ["GPL", "SSPL", "EUPL", "AGPL", "BUSL", "ELASTIC", "ELV2"]
        .iter()
        .any(|k| u.contains(k))
}

// ---------------------------------------------------------------------------------------
// commands

fn select<'a>(m: &'a Manifest, names: &[String], kinds: &[Kind]) -> Res<Vec<&'a Fixture>> {
    if names.is_empty() {
        return Ok(m
            .fixtures
            .iter()
            .filter(|f| kinds.contains(&f.kind))
            .collect());
    }
    names
        .iter()
        .map(|n| {
            m.fixtures
                .iter()
                .find(|f| &f.name == n)
                .ok_or_else(|| format!("no fixture {n:?} in fixtures/manifest.toml"))
        })
        .collect()
}

fn cache() -> Res<PathBuf> {
    let c = fixture_paths::cache_dir();
    fs::create_dir_all(&c).map_err(|e| format!("{}: {e}", c.display()))?;
    Ok(c)
}

/// `cargo xtask fixtures <sub> …`.
pub fn cmd(sub: &str, names: Vec<String>, force: bool) -> Res<()> {
    let m = load_manifest()?;
    let produced = [Kind::Git, Kind::Generated, Kind::Tree];
    match sub {
        "fetch" => {
            let c = cache()?;
            let mut failed = Vec::new();
            for f in select(&m, &names, &produced)? {
                let r = match f.kind {
                    Kind::Git => fetch_git(f, &c, force),
                    Kind::Generated => fetch_generated(f, &c, force),
                    Kind::Tree => fetch_tree(f, &c, force),
                    Kind::Committed | Kind::Harness => {
                        println!("{}: {:?}, nothing to fetch", f.name, f.kind);
                        Ok(())
                    }
                };
                if let Err(e) = r {
                    eprintln!("fixtures: {e}");
                    failed.push(f.name.clone());
                }
            }
            if failed.is_empty() {
                Ok(())
            } else {
                Err(format!("failed: {}", failed.join(", ")))
            }
        }
        "verify" => {
            let c = fixture_paths::cache_dir();
            let mut failed = Vec::new();
            for f in select(&m, &names, &[Kind::Git, Kind::Generated])? {
                let r = match f.kind {
                    Kind::Git => verify_git(f, &c.join(&f.name)),
                    Kind::Generated => {
                        let file = c.join(&f.name).join(f.file.as_deref().unwrap_or_default());
                        let want = f.req(&f.sha256, "sha256")?;
                        match sha256_file(&file) {
                            Ok(h) if h == want => Ok(()),
                            Ok(h) => Err(format!("{}: {h}, manifest pins {want}", f.name)),
                            Err(e) => Err(e),
                        }
                    }
                    _ => Ok(()),
                };
                match r {
                    Ok(()) => println!("{}: ok", f.name),
                    Err(e) => {
                        eprintln!("fixtures: {e}");
                        failed.push(f.name.clone());
                    }
                }
            }
            if failed.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "not fetched or not as pinned: {} (run `cargo xtask fixtures fetch`)",
                    failed.join(", ")
                ))
            }
        }
        "path" => {
            let [n] = names.as_slice() else {
                return Err("usage: cargo xtask fixtures path <name>".into());
            };
            let f = select(&m, &names, &[])?[0];
            let p = match f.kind {
                Kind::Committed => util::root().join(f.path.as_deref().unwrap_or_default()),
                Kind::Git => fixture_paths::project(n)?,
                Kind::Generated => fixture_paths::cache_dir()
                    .join(n)
                    .join(f.file.as_deref().unwrap_or_default()),
                Kind::Tree => fixture_paths::cache_dir().join(n),
                Kind::Harness => return Err(format!("{n} is made by the perf harness")),
            };
            println!("{}", p.display());
            Ok(())
        }
        "list" => {
            let c = fixture_paths::cache_dir();
            println!("cache: {}", c.display());
            println!("| name | kind | status | size | budgets |");
            println!("|---|---|---|---|---|");
            for f in &m.fixtures {
                let status = match f.kind {
                    Kind::Committed | Kind::Harness => "in repo".to_string(),
                    Kind::Git => match fixture_paths::project(&f.name) {
                        Ok(_) => "fetched".into(),
                        Err(_) => "missing".into(),
                    },
                    Kind::Generated | Kind::Tree => match read_stamp(&c, &f.name) {
                        Some(s)
                            if fixture_paths::stamp_value(&s, "sha256") == f.sha256.as_deref() =>
                        {
                            "fetched".into()
                        }
                        Some(_) if f.kind == Kind::Tree => "fetched (OS-specific)".into(),
                        Some(_) => "stale".into(),
                        None => "missing".into(),
                    },
                };
                println!(
                    "| {} | {:?} | {status} | {} | {} |",
                    f.name,
                    f.kind,
                    f.size,
                    f.budgets.join(", ")
                );
            }
            Ok(())
        }
        "licences" | "licenses" => {
            for f in select(&m, &names, &[Kind::Git])? {
                let root = fixture_paths::project(&f.name)?;
                let lics = dep_licences(&root.join("deps"))?;
                let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
                for (_, l) in &lics {
                    *counts.entry(l.as_str()).or_default() += 1;
                }
                println!("{} ({}; {} deps):", f.name, f.licence, lics.len());
                for (l, n) in &counts {
                    println!("  {n:>4}  {l}");
                }
                for (d, l) in lics
                    .iter()
                    .filter(|(_, l)| is_copyleft(l) || l == "UNKNOWN")
                {
                    println!("  review: {d}: {l}");
                }
            }
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

/// Usage text of `cargo xtask fixtures`.
pub const USAGE: &str = "usage: cargo xtask fixtures <command> [names…]

  list                       every fixture in fixtures/manifest.toml and whether it is here
  fetch [names] [--force]    clone/generate into the cache (idempotent; offline once fetched)
  verify [names]             offline check of fetched fixtures against their pins
  path <name>                print a fixture's directory or file
  licences [names]           licences of a fetched project's deps

Cache: $IRIDIS_FIXTURES_DIR, else <target>/fixtures. See fixtures/README.md.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_valid() {
        let m = load_manifest().unwrap();
        assert!(m.fixtures.iter().any(|f| f.kind == Kind::Git));
    }

    #[test]
    fn line_scanner_agrees_with_toml() {
        let m = load_manifest().unwrap();
        for f in &m.fixtures {
            let kind = match f.kind {
                Kind::Committed => "committed",
                Kind::Git => "git",
                Kind::Generated => "generated",
                Kind::Tree => "tree",
                Kind::Harness => "harness",
            };
            assert_eq!(fixture_paths::manifest_value(&f.name, "kind"), Some(kind));
            assert_eq!(
                fixture_paths::manifest_value(&f.name, "commit"),
                f.commit.as_deref()
            );
            assert_eq!(
                fixture_paths::manifest_value(&f.name, "subdir"),
                f.subdir.as_deref()
            );
            assert_eq!(
                fixture_paths::manifest_value(&f.name, "file"),
                f.file.as_deref()
            );
        }
        let git: Vec<&str> = m
            .fixtures
            .iter()
            .filter(|f| f.kind == Kind::Git)
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(fixture_paths::fetched_names(), git);
    }

    #[test]
    fn generated_fixtures_match_their_pins() {
        let m = load_manifest().unwrap();
        for spec in elixir_gen::ALL {
            let f = m
                .fixtures
                .iter()
                .find(|f| f.name == spec.name)
                .unwrap_or_else(|| panic!("{} missing from the manifest", spec.name));
            let text = elixir_gen::generate(&spec);
            assert!(text.lines().count() >= spec.min_lines);
            assert_eq!(
                Some(sha256(text.as_bytes())).as_deref(),
                f.sha256.as_deref(),
                "{}",
                spec.name
            );
        }
    }

    #[test]
    fn every_budget_fixture_is_in_the_manifest() {
        let budgets =
            crate::perf::budgets::Budgets::load(&util::root().join("perf/budgets.toml")).unwrap();
        let m = load_manifest().unwrap();
        for b in &budgets.entries {
            if b.fixture == "none" {
                continue;
            }
            let f = m.fixtures.iter().find(|f| f.name == b.fixture);
            let f = f.unwrap_or_else(|| {
                panic!("budget {} names unknown fixture {}", b.metric, b.fixture)
            });
            assert!(
                f.budgets.contains(&b.metric),
                "{}: manifest omits budget {}",
                f.name,
                b.metric
            );
        }
    }

    #[test]
    fn path_platform_tree_is_deterministic() {
        let base = util::target_dir().join(format!("xtask-path-platform-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        build_path_platform(&base.join("a")).unwrap();
        build_path_platform(&base.join("b")).unwrap();
        let (da, n, _) = tree_digest(&base.join("a")).unwrap();
        let (db, _, _) = tree_digest(&base.join("b")).unwrap();
        assert_eq!(da, db);
        assert!(n > 15);
        if cfg!(target_os = "linux") {
            let m = load_manifest().unwrap();
            let f = m
                .fixtures
                .iter()
                .find(|f| f.name == "path-platform")
                .unwrap();
            assert_eq!(f.sha256.as_deref(), Some(da.as_str()));
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn licence_parsing() {
        assert_eq!(
            erlang_licenses("{<<\"licenses\">>,[<<\"MIT\">>,<<\"Apache-2.0\">>]}.").as_deref(),
            Some("MIT OR Apache-2.0")
        );
        assert_eq!(
            mix_licenses("package: [licenses: [\"Apache-2.0\"], links: %{}]").as_deref(),
            Some("Apache-2.0")
        );
        assert!(is_copyleft("LGPL-3.0") && !is_copyleft("MIT"));
    }
}
