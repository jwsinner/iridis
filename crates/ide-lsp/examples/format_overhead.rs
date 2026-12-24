//! `format.time` IDE overhead (ADR 0364): the work Iridis adds to one Format Document beyond
//! the formatter itself, on `large-file-10k` (elixir_gen v1, seed 10000, 10,051 lines).
//!
//! Usage: `cargo run --release -p ide-lsp --example format_overhead`
//!
//! The formatter's answer is simulated, deterministically and without a toolchain: the
//! generated file is the "formatted" text and the buffer is that file with a third of its
//! lines disturbed (leading indentation removed on five lines in fifteen, `", "` doubled on
//! two). The answer is what Expert sends for such a buffer: one whole-line `TextEdit` per
//! changed line, in reverse order (Engine.CodeMod.Diff). Timed, as the GUI does it off
//! the UI thread and then on it:
//! 1. the buffer's rope copied into a `String` (the text sent to the formatter is the
//!    session's copy; this one is what the plan compares against);
//! 2. `apply_formatting`: the JSON answer decoded, checked (ADR 1083: the edits keep the
//!    words and the bracket balance) and spliced into the formatted text;
//! 3. `with_line_ending` (LF here: a check) and `Reformat::plan`: the one minimal edit;
//! 4. `Reformat::map` for the cursor, and `Reformat::apply` standing in for the editor's
//!    replace of the planned range (the editor's own reshaping is measured in the app, by
//!    the `format …: … (IDE n ms)` log line).
//!
//! A second scenario, 5 changed lines in the same file, is reported but not budgeted.

// HOT-OK: measurement tool output.
#![allow(clippy::disallowed_macros)]

#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use std::time::{Duration, Instant};

use ide_doc::reformat::{Reformat, with_line_ending};
use ide_doc::{LineEnding, Rope};
use ide_lsp::{LineIndex, PositionEncoding, apply_formatting};

const RUNS: usize = 200;

fn pct(mut v: Vec<Duration>, p: f64) -> Duration {
    v.sort();
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn report(name: &str, v: &[Duration]) {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    println!(
        "{name:<34} p50 {:>7.3} ms   p95 {:>7.3} ms   max {:>7.3} ms",
        ms(pct(v.to_vec(), 0.5)),
        ms(pct(v.to_vec(), 0.95)),
        ms(pct(v.to_vec(), 1.0))
    );
}

/// The buffer: `formatted` with the lines `disturb` picks changed.
fn disturbed(formatted: &str, disturb: impl Fn(usize, &str) -> Option<String>) -> String {
    let mut out = String::with_capacity(formatted.len() + formatted.len() / 8);
    for (i, line) in formatted.split_inclusive('\n').enumerate() {
        match disturb(i, line) {
            Some(l) => out.push_str(&l),
            None => out.push_str(line),
        }
    }
    out
}

/// Expert's answer for `buffer` → `formatted` when lines correspond one to one: a
/// whole-line replacement per differing line, last line first.
fn expert_answer(buffer: &str, formatted: &str) -> (String, usize) {
    let mut edits = Vec::new();
    for (i, (b, f)) in buffer
        .split_inclusive('\n')
        .zip(formatted.split_inclusive('\n'))
        .enumerate()
    {
        if b != f {
            edits.push(serde_json::json!({
                "range": {
                    "start": {"line": i, "character": 0},
                    "end": {"line": i + 1, "character": 0}
                },
                "newText": f
            }));
        }
    }
    edits.reverse();
    (serde_json::to_string(&edits).expect("encode"), edits.len())
}

struct Times {
    copy: Vec<Duration>,
    decode: Vec<Duration>,
    plan: Vec<Duration>,
    apply: Vec<Duration>,
    total: Vec<Duration>,
}

fn measure(name: &str, buffer: &str, formatted: &str) -> Times {
    let (answer, edits) = expert_answer(buffer, formatted);
    let rope = Rope::from_str(buffer);
    // The session's document copy and its line index exist before the answer arrives.
    let index = LineIndex::new(buffer);
    let cursor = buffer.len() / 2;
    let mut t = Times {
        copy: Vec::new(),
        decode: Vec::new(),
        plan: Vec::new(),
        apply: Vec::new(),
        total: Vec::new(),
    };
    let mut hunks = 0;
    for _ in 0..RUNS {
        let t0 = Instant::now();
        let mut old = String::with_capacity(rope.len());
        for c in rope.chunks() {
            old.push_str(c);
        }
        let t1 = Instant::now();
        let text = apply_formatting(buffer, &index, &answer, PositionEncoding::Utf16)
            .expect("decode")
            .expect("edits");
        let t2 = Instant::now();
        let text = with_line_ending(&text, LineEnding::Lf).unwrap_or(text);
        let plan = Reformat::plan(&old, &text, None).expect("a change");
        let t3 = Instant::now();
        let at = plan.map(&old, cursor);
        let new = plan.apply(&old);
        let t4 = Instant::now();
        assert!(at <= new.len());
        assert_eq!(
            new, formatted,
            "{name}: the plan reaches the formatter's text"
        );
        hunks = plan.hunks();
        t.copy.push(t1 - t0);
        t.decode.push(t2 - t1);
        t.plan.push(t3 - t2);
        t.apply.push(t4 - t3);
        t.total.push(t4 - t0);
    }
    println!(
        "{name}: {} lines, {} KB, answer {} KB ({edits} edits), {hunks} hunk(s), {RUNS} runs",
        buffer.lines().count(),
        buffer.len() / 1024,
        answer.len() / 1024
    );
    t
}

fn main() {
    let formatted = elixir_gen::generate(&elixir_gen::LARGE_FILE_10K);
    let most = disturbed(&formatted, |i, line| match i % 15 {
        0 | 3 | 6 | 9 | 12 if line.starts_with(' ') => Some(line.trim_start().to_owned()),
        5 | 10 if line.contains(", ") => Some(line.replace(", ", ",  ")),
        _ => None,
    });
    let n = formatted.lines().count();
    let few = disturbed(&formatted, |i, line| {
        (i % (n / 5) == n / 10 && line.starts_with(' ')).then(|| line.trim_start().to_owned())
    });

    let t = measure("large-file-10k, a third of the lines", &most, &formatted);
    report("  rope -> String", &t.copy);
    report("  answer decode + check + splice", &t.decode);
    report("  plan (line diff, one edit)", &t.plan);
    report("  map cursor + apply", &t.apply);
    report("  format.time (IDE overhead)", &t.total);
    let t = measure("large-file-10k, 5 lines", &few, &formatted);
    report("  format.time (IDE overhead)", &t.total);
}
