//! The Elixir parse the editor keeps, as the engine's [`Syntax`] (ADR 0675): `%` on
//! `do`/`end`, and `ie`/`ae` from the tree-sitter node.

use std::cell::Cell;
use std::ops::Range;

use ide_doc::Rope;
use ide_index::ParsedFile;

use super::textobj::{Block, Syntax};

/// A tab's parse. The editor's highlighter brings it up to date with the text when it next
/// lays out, so between two keys it can lag behind: with `text`, it is compared once (on
/// first use) and a stale parse answers nothing (the engine falls back to brackets and
/// keywords).
pub struct Parsed<'a> {
    file: &'a ParsedFile,
    text: Option<&'a Rope>,
    fresh: Cell<Option<bool>>,
}

impl<'a> Parsed<'a> {
    /// A parse known to be of the current text.
    #[cfg(test)]
    pub fn new(file: &'a ParsedFile) -> Self {
        Self {
            file,
            text: None,
            fresh: Cell::new(Some(true)),
        }
    }

    /// A parse to check against `text` before use.
    pub fn checked(file: &'a ParsedFile, text: &'a Rope) -> Self {
        Self {
            file,
            text: Some(text),
            fresh: Cell::new(None),
        }
    }

    fn fresh(&self) -> bool {
        if let Some(f) = self.fresh.get() {
            return f;
        }
        let f = self
            .text
            .is_none_or(|t| t.len() == self.file.text().len() && *t == self.file.text());
        self.fresh.set(Some(f));
        f
    }
}

impl Syntax for Parsed<'_> {
    fn matching_pair(&self, byte: usize) -> Option<(Range<usize>, Range<usize>)> {
        if !self.fresh() {
            return None;
        }
        self.file.matching_pair(byte)
    }

    fn blocks_at(&self, byte: usize) -> Vec<Block> {
        if !self.fresh() {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.file.do_blocks_at(byte, &mut out);
        out.into_iter()
            .map(|b| Block {
                outer: b.outer,
                inner: b.inner,
            })
            .collect()
    }
}
