//! The V-02 fixtures (`tests/data/`): a stock LazyVim, kickstart.nvim and a hand-written
//! `init.vim`, each with the dump Neovim produced (`dump.json`), the golden report and the
//! golden keymap block. `IRIDIS_BLESS=1` rewrites the goldens. ide-ui runs the same dumps
//! through the live app's target and checks it gets the same goldens.
//!
//! The dumps were captured once with a real Neovim (see `tests/data/README.md`); the gated
//! [`recapture`] test does it again when `IRIDIS_NVIM` and `IRIDIS_NVIM_FIXTURE_HOMES` are
//! set. Normal runs need neither Neovim nor the network.

mod support;

use std::path::{Path, PathBuf};

use ide_nvim::report;
use ide_nvim::translate::{Kind, Mode, Outcome, Report};
use ide_nvim::{Dump, statics, translate};

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

fn bless() -> bool {
    std::env::var_os("IRIDIS_BLESS").is_some_and(|v| v == "1")
}

/// Compares `got` with the golden file (or writes it when blessing).
fn golden(path: &Path, got: &str) {
    if bless() {
        std::fs::write(path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e} (IRIDIS_BLESS=1 writes it)", path.display()));
    if want != got {
        let first = want
            .lines()
            .zip(got.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(want.lines().count().min(got.lines().count()));
        panic!(
            "{} differs from the output at line {}:\n  golden: {:?}\n  output: {:?}\n(IRIDIS_BLESS=1 rewrites it)",
            path.display(),
            first + 1,
            want.lines().nth(first),
            got.lines().nth(first)
        );
    }
}

fn dump(name: &str) -> Dump {
    let text = std::fs::read_to_string(data().join(name).join("dump.json")).unwrap();
    Dump::parse(&text).unwrap()
}

fn check(name: &str, prefix: &str, r: &Report) {
    let dir = data().join(name);
    golden(
        &dir.join(format!("{prefix}report.golden")),
        &report::text(r),
    );
    golden(
        &dir.join(format!("{prefix}keymap.golden")),
        &report::block(r),
    );
}

#[test]
fn lazyvim_imports_as_expected() {
    let r = translate(&dump("lazyvim"), &support::Replica::new());
    check("lazyvim", "", &r);
    golden(&data().join("lazyvim/coverage.golden"), &coverage(&r));
}

#[test]
fn kickstart_imports_as_expected() {
    let r = translate(&dump("kickstart"), &support::Replica::new());
    check("kickstart", "", &r);
}

#[test]
fn init_vim_imports_as_expected() {
    let r = translate(&dump("initvim"), &support::Replica::new());
    check("initvim", "", &r);
}

/// With no Neovim, the static reader takes kickstart's `vim.keymap.set` lines.
#[test]
fn kickstart_without_neovim() {
    let read = statics::read_file(&data().join("kickstart/config/init.lua")).unwrap();
    let mut r = translate(&read.dump, &support::Replica::new());
    r.source = "init.lua (read without Neovim)".to_owned();
    r.notes.extend(read.notes.iter().cloned());
    check("kickstart", "static.", &r);
    // Every literal `vim.keymap.set` in the file (outside comments) came over as a row.
    let text = std::fs::read_to_string(data().join("kickstart/config/init.lua")).unwrap();
    let calls = text
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !t.starts_with("--") && t.contains("vim.keymap.set(")
        })
        .count();
    let rows = read.dump.maps.len();
    assert!(
        rows >= calls,
        "{rows} mappings read for {calls} vim.keymap.set lines"
    );
    let (a, _, _) = r.counts();
    assert!(a >= 20, "{a} mapped to actions");
}

#[test]
fn init_vim_without_neovim() {
    let read = statics::read_file(&data().join("initvim/config/init.vim")).unwrap();
    let mut r = translate(&read.dump, &support::Replica::new());
    r.source = "init.vim (read without Neovim)".to_owned();
    r.notes.extend(read.notes.iter().cloned());
    check("initvim", "static.", &r);
}

/// LazyVim's leader mappings: how many land on an Iridis action (the ticket's acceptance
/// asks for 80 %), how many of those are the nearest action rather than the same thing, and
/// every miss, grouped by what Iridis lacks.
fn coverage(r: &Report) -> String {
    let leader: Vec<_> = r
        .rows
        .iter()
        .filter(|x| x.kind == Kind::Mapping && x.lhs.starts_with("<leader>"))
        .filter(|x| {
            x.modes.is_empty() || x.modes.contains(&Mode::Normal) || x.modes == [Mode::Visual]
        })
        .collect();
    let mut lhs: Vec<&str> = leader.iter().map(|x| x.lhs.as_str()).collect();
    lhs.sort_unstable();
    lhs.dedup();
    let best = |l: &str| {
        let rows = leader.iter().filter(|x| x.lhs == l);
        let rank = |o: &Outcome| match o {
            Outcome::Action { approx: None, .. } => 0,
            Outcome::Action { .. } => 1,
            Outcome::Keys { .. } => 2,
            _ => 3,
        };
        rows.min_by_key(|x| rank(&x.outcome))
            .map(|x| (rank(&x.outcome), *x))
            .unwrap()
    };
    let total = lhs.len();
    let count = |k: usize| lhs.iter().filter(|l| best(l).0 == k).count();
    let (same, near, keys) = (count(0), count(1), count(2));
    let pct = |n: usize| format!("{:.1}%", n as f64 * 100.0 / total.max(1) as f64);
    let mut out = format!(
        "LazyVim leader mappings: {total}\n\
         On an Iridis action: {} ({})\n\
         \x20 the same command: {same} ({})\n\
         \x20 the nearest command (marked ≈ in the report): {near} ({})\n\
         Imported as keys Vim mode runs: {keys} ({})\n\
         Not imported: {} ({})\n\n\
         Not imported, by what Iridis lacks:\n",
        same + near,
        pct(same + near),
        pct(same),
        pct(near),
        pct(keys),
        total - same - near - keys,
        pct(total - same - near - keys),
    );
    let mut by: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for l in &lhs {
        let (rank, x) = best(l);
        if rank < 3 {
            continue;
        }
        let why = match &x.outcome {
            Outcome::Skipped(w) | Outcome::Same(w) => w.clone(),
            _ => String::new(),
        };
        by.entry(why)
            .or_default()
            .push(format!("{l} \"{}\"", x.desc.as_deref().unwrap_or("")));
    }
    let mut groups: Vec<_> = by.into_iter().collect();
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    for (why, keys) in groups {
        out.push_str(&format!("\n{} · {why}\n", keys.len()));
        for k in keys {
            out.push_str(&format!("  {k}\n"));
        }
    }
    out
}

/// Re-captures the dumps with a real Neovim (gated). `IRIDIS_NVIM`: the `nvim` executable;
/// `IRIDIS_NVIM_FIXTURE_HOMES`: a folder with `lazyvim/data`, `kickstart/data` (the plugins,
/// installed once with network) — the configs are the committed ones. With
/// `IRIDIS_BLESS=1` the dumps are rewritten; otherwise the new dump must translate to the
/// committed goldens.
#[test]
fn recapture() {
    let (Some(nvim), Some(homes)) = (
        std::env::var_os("IRIDIS_NVIM"),
        std::env::var_os("IRIDIS_NVIM_FIXTURE_HOMES"),
    ) else {
        eprintln!("recapture: IRIDIS_NVIM and IRIDIS_NVIM_FIXTURE_HOMES not set, skipped");
        return;
    };
    let homes = PathBuf::from(homes);
    let sup = ide_proc::Supervisor::new();
    for name in ["lazyvim", "kickstart", "initvim"] {
        let scratch =
            std::env::temp_dir().join(format!("ide-nvim-recapture-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        let config = scratch.join("config/nvim");
        copy_dir(&data().join(name).join("config"), &config);
        let data_home = homes.join(name).join("data");
        let mut req = ide_nvim::run::Request::new(PathBuf::from(&nvim), Some(config.clone()));
        for (k, v) in [
            ("XDG_CONFIG_HOME", scratch.join("config")),
            ("XDG_DATA_HOME", data_home),
            ("XDG_STATE_HOME", scratch.join("state")),
            ("XDG_CACHE_HOME", scratch.join("cache")),
        ] {
            req.env
                .push((k.to_owned(), v.to_string_lossy().into_owned()));
        }
        let run = ide_nvim::run::run(&sup, &req);
        let d = run
            .dump
            .unwrap_or_else(|| panic!("{name}: no dump: {:?} {:?}", run.error, run.stderr));
        assert!(!run.timed_out, "{name}: timed out");
        eprintln!(
            "recapture {name}: Neovim {}, {} mappings, {:?} elapsed, network {:?}, restored {:?}",
            d.nvim,
            d.maps.len(),
            run.elapsed,
            run.network,
            run.restored
        );
        if bless() {
            std::fs::write(data().join(name).join("dump.json"), d.to_fixture_json()).unwrap();
        } else {
            let r = translate(&d, &support::Replica::new());
            check(name, "", &r);
        }
        let _ = std::fs::remove_dir_all(&scratch);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &t);
        } else {
            std::fs::copy(&p, &t).unwrap();
        }
    }
}
