//! The Elixir parse the editor keeps, as the engine's [`Syntax`] (ADR 0675): `%` on
//! `do`/`end`, and `ie`/`ae` from the tree-sitter node.

use std::ops::Range;

use ide_index::ParsedFile;

use super::textobj::{Block, Syntax};

/// A tab's parse.
pub struct Parsed<'a>(pub &'a ParsedFile);

impl Syntax for Parsed<'_> {
    fn matching_pair(&self, byte: usize) -> Option<(Range<usize>, Range<usize>)> {
        self.0.matching_pair(byte)
    }

    fn blocks_at(&self, byte: usize) -> Vec<Block> {
        let mut out = Vec::new();
        self.0.do_blocks_at(byte, &mut out);
        out.into_iter()
            .map(|b| Block {
                outer: b.outer,
                inner: b.inner,
            })
            .collect()
    }
}
