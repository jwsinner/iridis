//! C-07 formatting through the real, pinned Expert on the umbrella fixture (no external
//! dependencies, so nothing is fetched): the formatted text of an unsaved buffer in an
//! umbrella app matches what the `mix format` fallback produces for it (the app's own
//! `.formatter.exs`, `line_length: 100`), Expert's answer for a buffer that does not parse,
//! and the stale check when the buffer changes during the request.
//!
//! Gated: needs a supported toolchain on `PATH` and the Expert binary (downloaded on first
//! use into the test cache, as `tests/expert.rs`).
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_EXPERT_TESTS=1 cargo test -p ide-lsp --test format -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_lsp::{
    DownloadConsent, Event, FormatOptions, LspError, ProvisionOptions, Session, SessionConfig,
    Status, TextChange,
};
use ide_mix::toolchain::{MethodConfig, Request};
use ide_proc::Supervisor;

const LONG: Duration = Duration::from_secs(300);

fn enabled() -> bool {
    let on = ["IRIDIS_EXPERT_TESTS", "IRIDIS_ELIXIR_TESTS"]
        .iter()
        .any(|k| std::env::var(k).is_ok_and(|v| v == "1"));
    if !on {
        eprintln!("skipped: set IRIDIS_EXPERT_TESTS=1 with a supported toolchain on PATH");
    }
    on
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if matches!(name.to_str(), Some("_build" | "deps" | ".expert")) {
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

fn expert_cache() -> PathBuf {
    std::env::var_os("IRIDIS_EXPERT_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .unwrap();
            PathBuf::from(home).join(".cache/iridis-test/expert")
        })
}

#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

/// The `large-file-10k` fixture with every third line's indentation removed and the spaces
/// after commas doubled on every fifth: a buffer most of whose lines the formatter changes.
fn unformatted_10k() -> String {
    let g = elixir_gen::generate(&elixir_gen::LARGE_FILE_10K);
    let mut out = String::with_capacity(g.len() + g.len() / 8);
    for (i, line) in g.split_inclusive('\n').enumerate() {
        match i % 15 {
            0 | 3 | 6 | 9 | 12 => out.push_str(line.trim_start()),
            5 | 10 => out.push_str(&line.replace(", ", ",  ")),
            _ => out.push_str(line),
        }
    }
    out
}

const DIRTY: &str = "defmodule Notify.Extra do\n  def a(x), do: Enum.map([1111111111, 2222222222, 3333333333, 4444444444, 5555555555, 6666666666], &(&1 + x))\ndef b(  y ),do: y\nend\n";

#[test]
#[ignore = "needs Expert and a toolchain (IRIDIS_EXPERT_TESTS=1)"]
fn expert_formats_umbrella_app_buffers_like_the_fallback() {
    if !enabled() {
        return;
    }
    let base = std::env::temp_dir().join(format!("iridis-expert-format-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    copy_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/umbrella"),
        &base,
    );
    let root = base.canonicalize().unwrap();
    let sup = Supervisor::new();
    let mut store = ide_mix::TrustStore::in_memory();
    let token = store.trust(&root, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    let tc = ide_mix::resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    let expert = ProvisionOptions {
        cache_root: Some(expert_cache()),
        consent: DownloadConsent::Given,
        ..ProvisionOptions::default()
    };
    let t0 = Instant::now();
    let (s, rx) =
        Session::start(&sup, SessionConfig::new(root.clone(), tc.clone(), expert)).unwrap();
    let deadline = Instant::now() + LONG;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Event::Status(Status::Ready(c))) => {
                assert_eq!(
                    c.support(ide_lsp::Feature::Formatting),
                    ide_lsp::Support::Advertised
                );
                break;
            }
            Ok(Event::Status(Status::Failed(f))) => panic!("session failed: {f}"),
            Ok(_) => {}
            Err(_) => panic!("Expert not ready in time"),
        }
    }
    eprintln!("ready after {:?}", t0.elapsed());

    // An unsaved buffer (the file does not exist on disk).
    let file = ide_lsp::uri::normalize(&root.join("apps/notify/lib/notify/extra.ex"));
    s.open(&file, 1, DIRTY);
    let opts = FormatOptions::default();
    // Expert answers `null` until its engine has built the project.
    let (expert, waited) = {
        let start = Instant::now();
        loop {
            let t = Instant::now();
            match s.format(&file, 1, opts).wait(Duration::from_secs(60)) {
                Ok(Some(text)) => break (text, t.elapsed()),
                Ok(None) | Err(LspError::NotReady) => {
                    assert!(start.elapsed() < LONG, "Expert never formatted");
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(e) => panic!("format: {e}"),
            }
        }
    };
    eprintln!(
        "first answer after {:?} (that request {:?})",
        t0.elapsed(),
        waited
    );
    let fallback = ide_mix::format::mix_format(
        &sup,
        &token,
        &tc,
        &file,
        DIRTY.to_owned(),
        ide_mix::format::TIMEOUT,
    )
    .unwrap();
    assert_eq!(expert, fallback.text, "Expert and the fallback disagree");
    assert!(expert.contains("\n        [1_111_111_111, 2_222_222_222, 3_333_333_333, 4_444_444_444, 5_555_555_555, 6_666_666_666],\n"), "{expert}");

    // Warm request times.
    let mut times = Vec::new();
    for _ in 0..10 {
        let t = Instant::now();
        let r = s
            .format(&file, 1, opts)
            .wait(Duration::from_secs(30))
            .unwrap();
        times.push(t.elapsed());
        assert_eq!(r.as_deref(), Some(expert.as_str()));
    }
    times.sort();
    eprintln!(
        "Expert format, warm: p50 {:?}, max {:?}; fallback {:?}",
        times[times.len() / 2],
        times[times.len() - 1],
        fallback.elapsed
    );

    // Already formatted: the same text.
    s.change(&file, 2, vec![TextChange::full(expert.clone())]);
    let same = s
        .format(&file, 2, opts)
        .wait(Duration::from_secs(30))
        .unwrap();
    assert_eq!(same.as_deref(), Some(expert.as_str()));

    // A buffer that does not parse: what Expert answers (null or an error), and nothing to
    // apply either way.
    let broken = "defmodule Notify.Extra do\n  def a(x do\nend\n";
    s.change(&file, 3, vec![TextChange::full(broken.to_owned())]);
    let r = s.format(&file, 3, opts).wait(Duration::from_secs(30));
    eprintln!("syntax error answer: {r:?}");
    match r {
        Ok(None) | Err(LspError::Server { .. }) => {}
        Ok(Some(t)) => assert_eq!(t, broken, "Expert changed a buffer that does not parse"),
        Err(e) => panic!("unexpected: {e}"),
    }

    // The buffer changes while the request is in flight: stale, never applied.
    let pending = s.format(&file, 3, opts);
    s.change(&file, 4, vec![TextChange::insert(0, "# x\n")]);
    assert!(matches!(
        pending.wait(Duration::from_secs(30)),
        Err(LspError::Stale)
    ));

    // The 10k-line file (`format.time`'s fixture): Expert against the fallback.
    let large = ide_lsp::uri::normalize(&root.join("apps/notify/lib/notify/large.ex"));
    let dirty = unformatted_10k();
    s.open(&large, 1, dirty.clone());
    let mut times = Vec::new();
    let mut formatted = None;
    for v in 0..6 {
        if v > 0 {
            s.change(&large, v + 1, vec![TextChange::full(dirty.clone())]);
        }
        let t = Instant::now();
        let r = s
            .format(&large, v + 1, opts)
            .wait(Duration::from_secs(120))
            .unwrap()
            .expect("Expert formats the large file");
        times.push(t.elapsed());
        formatted = Some(r);
    }
    let formatted = formatted.unwrap();
    let mut fb = Vec::new();
    for _ in 0..3 {
        let f = ide_mix::format::mix_format(
            &sup,
            &token,
            &tc,
            &large,
            dirty.clone(),
            ide_mix::format::TIMEOUT,
        )
        .unwrap();
        assert_eq!(
            f.text, formatted,
            "large file: Expert and the fallback disagree"
        );
        fb.push(f.elapsed);
    }
    eprintln!(
        "large-file-10k, most lines reformatted ({} lines): Expert {:?} (first {:?}); fallback {:?}",
        dirty.lines().count(),
        &times[1..],
        times[0],
        fb
    );
    // The usual case: a formatted file with a few edited lines.
    let mut few = formatted.clone();
    // Before five top-level modules (anywhere else could be inside an expression).
    let starts: Vec<usize> = few
        .match_indices("\ndefmodule ")
        .map(|(i, _)| i + 1)
        .collect();
    for k in (1..=5).rev() {
        few.insert_str(starts[starts.len() * k / 6], "x =  1+2\n");
    }
    let mut times = Vec::new();
    for v in 10..16 {
        s.change(&large, v, vec![TextChange::full(few.clone())]);
        let t = Instant::now();
        let r = s
            .format(&large, v, opts)
            .wait(Duration::from_secs(120))
            .unwrap()
            .unwrap();
        times.push(t.elapsed());
        assert_eq!(r.matches("x = 1 + 2\n").count(), 5);
    }
    let f = ide_mix::format::mix_format(
        &sup,
        &token,
        &tc,
        &large,
        few.clone(),
        ide_mix::format::TIMEOUT,
    )
    .unwrap();
    eprintln!(
        "large-file-10k, 5 lines to format: Expert {:?}; fallback {:?}",
        times, f.elapsed
    );

    let mut s = s;
    s.stop_and_wait(Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&base);
}
