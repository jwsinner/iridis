//! Dumps extraction of every file under a directory into one text stream (diffing aid).

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]
fn main() {
    let root = std::env::args().nth(1).expect("usage: dump_all <dir>");
    for (p, _) in ide_index::list_sources(std::path::Path::new(&root), true).unwrap() {
        let text = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
        println!("=== {}", p.display());
        print!("{}", ide_index::ParsedFile::new(text).dump());
    }
}
