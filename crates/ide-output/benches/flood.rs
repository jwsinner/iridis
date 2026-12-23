//! Recogniser throughput over the committed flood sample, repeated to 50,000 lines
//! (`cargo bench -p ide-output --bench flood`): lines per second and the cost per line.

#![allow(missing_docs)]

use std::time::Instant;

fn main() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/elixir-1.20.5");
    let text = std::fs::read(format!("{dir}/log_flood_sample.log")).expect("corpus");
    let lines = ide_output::clean::lines(&text);
    let mut all = Vec::with_capacity(50_000);
    while all.len() < 50_000 {
        all.extend(lines.iter().cloned());
    }
    all.truncate(50_000);
    for round in 0..5 {
        let t = Instant::now();
        let mut out = ide_output::Output::new(ide_output::frames::Classifier::with_apps(&["shop"]));
        let mut rows = ide_output::Rows::default();
        let exp = ide_output::rows::Expansion::default();
        let f = ide_output::Filter::default();
        for chunk in all.chunks(256) {
            for l in chunk {
                out.push_line(l);
            }
            rows.update(&out, &exp, &f, &|_| false);
        }
        let el = t.elapsed();
        println!(
            "round {round}: 50,000 lines in {:.1} ms ({:.2} µs/line), {} entries, {} rows",
            el.as_secs_f64() * 1e3,
            el.as_secs_f64() * 1e6 / 50_000.0,
            out.len(),
            rows.len()
        );
    }
}
