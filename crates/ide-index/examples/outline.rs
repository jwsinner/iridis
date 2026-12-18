//! Prints the extracted facts of an Elixir file in the golden-test format (development aid).
//!
//! Usage: `cargo run -p ide-index --example outline -- path/to/file.ex`

fn main() {
    let path = std::env::args().nth(1).expect("usage: outline <file.ex>");
    let text = std::fs::read_to_string(&path).expect("read file");
    let file = ide_index::ParsedFile::new(text);
    print!("{}", file.dump());
}
