//! Prints the tree-sitter syntax tree of an Elixir file (development aid).
//!
//! Usage: `cargo run -p ide-index --example dump_tree -- path/to/file.ex`

// HOT-OK: development tool output, not a hot path.
#![allow(clippy::disallowed_macros)]

use std::fmt::Write as _;

fn main() {
    let path = std::env::args().nth(1).expect("usage: dump_tree <file.ex>");
    let text = std::fs::read_to_string(&path).expect("read file");
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_elixir::LANGUAGE.into())
        .expect("load grammar");
    let tree = parser.parse(&text, None).expect("parse");
    let mut out = String::new();
    let mut cursor = tree.walk();
    let mut depth = 0usize;
    loop {
        let node = cursor.node();
        let field = cursor.field_name().unwrap_or("");
        if node.is_named() || node.is_missing() {
            let snippet: String = text[node.byte_range()].chars().take(40).collect();
            let _ = writeln!(
                out,
                "{:indent$}{}{}{} [{}..{}] {:?}",
                "",
                if field.is_empty() {
                    String::new()
                } else {
                    field.to_owned() + ": "
                },
                node.kind(),
                if node.is_missing() { " (MISSING)" } else { "" },
                node.start_byte(),
                node.end_byte(),
                snippet,
                indent = depth * 2
            );
        }
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                print!("{out}");
                return;
            }
            depth -= 1;
        }
    }
}
