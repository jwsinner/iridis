//! Profiling target: repeated extraction on a generated 50k-line file.
fn main() {
    let text = ide_index::testgen::large_file(50_000);
    let mut f = ide_index::ParsedFile::new(text);
    for _ in 0..200 {
        f.bench_reextract();
    }
}
