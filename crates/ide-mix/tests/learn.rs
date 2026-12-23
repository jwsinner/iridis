//! N-01's learning project against a real Elixir (ADR 0691): as written, every exercise's
//! tests fail with the exercise's own message (number, title, the function to write, the
//! file and the guide page) and nothing else: no compile warning, no other error. With the
//! reference solutions (`templates/learn-solutions/`, used only here) every test passes,
//! and the files stay `mix format`-clean. Exercise 8 (Phoenix) runs offline: Phoenix and
//! its dependencies come from the local Hex cache with `HEX_OFFLINE=1`, pinned by the
//! versions in `fixtures/phoenix/mix.lock`; hex.pm is never asked.
//!
//! Gated: needs Elixir 1.19 and/or 1.20 under `~/.local/iridis-toolchains` (or
//! `IRIDIS_TOOLCHAINS`), and for Phoenix the packages in `~/.hex` (skipped without them).
//!
//! ```sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test learn -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use ide_mix::new_project::learn::{self, EXERCISES, Options};

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1");
    }
    on
}

/// (Elixir version, PATH entries) for each Elixir 1.19 and 1.20, newest OTP each.
fn toolchains() -> Vec<(String, Vec<PathBuf>)> {
    let root = std::env::var_os("IRIDIS_TOOLCHAINS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap()).join(".local/iridis-toolchains")
        });
    let Ok(rd) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut out: Vec<(String, Vec<PathBuf>)> = Vec::new();
    for n in &names {
        let Some((ver, otp)) = n
            .strip_prefix("elixir-")
            .and_then(|r| r.split_once("-otp-"))
        else {
            continue;
        };
        if !(ver.starts_with("1.19.") || ver.starts_with("1.20.")) {
            continue;
        }
        let Some(erl) = names.iter().find(|m| m.starts_with(&format!("otp-{otp}"))) else {
            continue;
        };
        out.retain(|(v, _)| v != ver);
        out.push((
            ver.to_owned(),
            vec![root.join(n).join("bin"), root.join(erl).join("bin")],
        ));
    }
    out
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mix(path: &[PathBuf], root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let p = std::env::join_paths(
        path.iter()
            .cloned()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut c = Command::new(if cfg!(windows) { "mix.bat" } else { "mix" });
    c.current_dir(root)
        .args(args)
        .env("PATH", p)
        .env("MIX_ENV", "test")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn overlay_solutions(root: &Path, app: &str) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/learn-solutions");
    fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, base, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().to_path_buf());
            }
        }
    }
    let mut files = Vec::new();
    walk(&src, &src, &mut files);
    for rel in files {
        let dst = rel.to_string_lossy().replace(learn::TEMPLATE_APP, app);
        let dst = root.join(dst);
        if !dst.exists() {
            // Exercise 8's files are only in the Phoenix variant.
            continue;
        }
        let t = std::fs::read_to_string(src.join(&rel)).unwrap();
        std::fs::write(dst, t.replace(learn::TEMPLATE_MODULE, "Ledger")).unwrap();
    }
}

/// The pinned lock for Phoenix: `fixtures/phoenix/mix.lock`'s entries for Phoenix and its
/// dependencies, the versions the local Hex cache has.
fn phoenix_lock() -> String {
    const PACKAGES: [&str; 9] = [
        "mime",
        "phoenix",
        "phoenix_pubsub",
        "phoenix_template",
        "plug",
        "plug_crypto",
        "telemetry",
        "websock",
        "websock_adapter",
    ];
    let lock = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/phoenix/mix.lock"),
    )
    .unwrap();
    let mut out = String::from("%{\n");
    for l in lock.lines() {
        if PACKAGES
            .iter()
            .any(|p| l.starts_with(&format!("  \"{p}\": ")))
        {
            out.push_str(l);
            out.push('\n');
        }
    }
    out.push_str("}\n");
    out
}

fn hex_cache_has_phoenix() -> bool {
    let home = std::env::var_os("HEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".hex"));
    home.join("packages/hexpm/phoenix-1.8.19.tar").is_file()
}

/// Checks one project: unsolved, then solved.
fn check(ver: &str, path: &[PathBuf], phoenix: bool) {
    let loc = std::env::temp_dir().join(format!(
        "iridis-learn-{}-{ver}-{phoenix}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&loc);
    std::fs::create_dir_all(&loc).unwrap();
    let _dir = Dir(loc.clone());
    // Other names than the template's, as the wizard allows.
    let root = learn::write(&loc, "ledger", "ledger", "Ledger", Options { phoenix }).unwrap();
    let offline = [("HEX_OFFLINE", "1")];
    if phoenix {
        std::fs::write(root.join("mix.lock"), phoenix_lock()).unwrap();
        let o = mix(path, &root, &["deps.get"], &offline);
        assert!(
            o.status.success(),
            "Elixir {ver}: deps.get offline\n{}",
            text(&o)
        );
    }
    let o = mix(path, &root, &["format", "--check-formatted"], &offline);
    assert!(o.status.success(), "Elixir {ver}: formatted\n{}", text(&o));

    let o = mix(path, &root, &["test", "--seed", "0"], &offline);
    let out = text(&o);
    assert!(!o.status.success(), "Elixir {ver}: unsolved fails\n{out}");
    assert!(
        !out.contains("warning:"),
        "Elixir {ver}: no warnings\n{out}"
    );
    let exercises: Vec<_> = learn::exercises(Options { phoenix }).collect();
    for e in &exercises {
        if e.number == 8 {
            // The route comes first: Phoenix's own error names the path and router.
            assert!(
                out.contains("no route found for GET /hello/ada (LedgerWeb.Router)"),
                "Elixir {ver}: exercise 8\n{out}"
            );
            continue;
        }
        let msg = format!("exercise {} ({}) is not solved yet.", e.number, e.title);
        assert!(out.contains(&msg), "Elixir {ver}: {msg}\n{out}");
        let file = e.code_file("ledger");
        assert!(
            out.contains(&format!("in {file}, save")),
            "Elixir {ver}: {file}\n{out}"
        );
        let page = e.guide.url.split('#').next().unwrap();
        assert!(
            out.contains(&format!("Guide: {page}")),
            "Elixir {ver}: {page}\n{out}"
        );
    }
    // Every failure is an exercise waiting (or exercise 2's "only numbers" test, which
    // expects FunctionClauseError and says what it got instead, or exercise 8's route).
    for block in out.split("\n\n  ").skip(1) {
        if !block.trim_start().starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        assert!(
            block.contains("is not solved yet") || block.contains("no route found"),
            "Elixir {ver}: an unexpected failure\n{block}"
        );
    }

    overlay_solutions(&root, "ledger");
    let o = mix(path, &root, &["format", "--check-formatted"], &offline);
    assert!(
        o.status.success(),
        "Elixir {ver}: solutions formatted\n{}",
        text(&o)
    );
    let o = mix(path, &root, &["test"], &offline);
    let out = text(&o);
    assert!(o.status.success(), "Elixir {ver}: solved passes\n{out}");
    assert!(
        !out.contains("warning:"),
        "Elixir {ver}: no warnings when solved\n{out}"
    );
    let tests = EXERCISES
        .iter()
        .filter(|e| phoenix || !e.phoenix)
        .map(|e| {
            std::fs::read_to_string(root.join(e.test_file))
                .unwrap()
                .matches("\n  test \"")
                .count()
        })
        .sum::<usize>();
    assert!(
        out.contains(&format!("{tests} tests, 0 failures"))
            || out.contains(&format!("Result: {tests} passed")),
        "Elixir {ver}: {tests} tests\n{out}"
    );
    eprintln!("Elixir {ver} (Phoenix {phoenix}): {tests} tests fail unsolved, pass solved");
}

#[test]
#[ignore = "needs Elixir 1.19/1.20 (IRIDIS_ELIXIR_TESTS=1)"]
fn unsolved_fails_helpfully_and_solved_passes() {
    if !enabled() {
        return;
    }
    let tcs = toolchains();
    assert!(
        !tcs.is_empty(),
        "no Elixir 1.19/1.20 under the toolchains root"
    );
    for (ver, path) in &tcs {
        check(ver, path, false);
    }
}

#[test]
#[ignore = "needs Elixir 1.19/1.20 and Phoenix in the local Hex cache (IRIDIS_ELIXIR_TESTS=1)"]
fn the_phoenix_exercise_works_offline() {
    if !enabled() {
        return;
    }
    if !hex_cache_has_phoenix() {
        eprintln!("skipped: Phoenix 1.8.19 is not in the local Hex cache");
        return;
    }
    let tcs = toolchains();
    assert!(!tcs.is_empty());
    for (ver, path) in &tcs {
        check(ver, path, true);
    }
}
