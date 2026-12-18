//! Instruction counts for project search's per-buffer engine over 2 MiB of Elixir-shaped
//! text in memory (budget `search.project`, CPU share; docs/perf/b-05-search.md). No I/O and
//! no threads, so the count is deterministic. Run with
//! `cargo xtask bench instr --package ide-search`.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/synth.rs"]
mod synth;

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_search::{CompiledQuery, SearchBatch, SearchCache, SearchQuery, Source, search_text};

/// ~2 MiB of Elixir-shaped lines.
fn text() -> Vec<u8> {
    let mut r = synth::Rng::new(9);
    let mut s = String::with_capacity(2 << 20);
    while s.len() < 2 << 20 {
        match r.below(6) {
            0 => {
                s.push_str("  def ");
                s.push_str(r.word());
                s.push_str("(conn, params) do\n");
            }
            1 => {
                s.push_str("    |> Enum.map(&");
                s.push_str(r.word());
                s.push_str("/1)\n");
            }
            2 => s.push_str("  end\n\n"),
            3 => {
                s.push_str("    # ");
                s.push_str(r.word());
                s.push(' ');
                s.push_str(r.word());
                s.push_str(" handles the result\n");
            }
            _ => {
                s.push_str("    ");
                s.push_str(r.word());
                s.push_str(" = Repo.get!(");
                s.push_str(r.word());
                s.push_str(", id)\n");
            }
        }
    }
    s.into_bytes()
}

type Input = (Vec<u8>, CompiledQuery, SearchCache, SearchBatch);

fn setup(q: SearchQuery) -> Input {
    let mut b = SearchBatch::default();
    let t = text();
    let cq = q.compile().unwrap();
    let mut cache = cq.search_cache();
    // Grow the batch buffers and warm the cache once, as a worker's would be after its
    // first files.
    search_text(
        &cq,
        &mut cache,
        &t,
        0,
        Source::Buffer { version: 1 },
        256,
        &mut b,
    );
    b = SearchBatch {
        files: Vec::with_capacity(b.files.capacity()),
        lines: Vec::with_capacity(b.lines.capacity()),
        submatches: Vec::with_capacity(b.submatches.capacity()),
        preview: Vec::with_capacity(b.preview.capacity()),
    };
    (t, cq, cache, b)
}

fn rare_literal() -> Input {
    setup(SearchQuery::literal("transfer_balance").case(ide_search::Case::Sensitive))
}

fn common_literal_ci() -> Input {
    setup(SearchQuery::literal("repo").case(ide_search::Case::Insensitive))
}

fn regex_word() -> Input {
    setup(SearchQuery::regex(r"def \w+_\w+\("))
}

#[library_benchmark]
#[bench::rare_literal(setup = rare_literal)]
#[bench::common_literal_ci(setup = common_literal_ci)]
#[bench::regex_word(setup = regex_word)]
fn search_2mib(input: Input) -> Input {
    let (t, cq, mut cache, mut b) = input;
    black_box(search_text(
        &cq,
        &mut cache,
        black_box(&t),
        0,
        Source::Buffer { version: 1 },
        256,
        &mut b,
    ));
    (t, cq, cache, b)
}

library_benchmark_group!(name = search, benchmarks = [search_2mib]);
main!(library_benchmark_groups = search);
