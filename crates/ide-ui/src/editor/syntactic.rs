//! Syntactic go to definition from the workspace index (P-06, ADR 0352): what F12 and
//! Ctrl+click answer when Expert is not ready, not trusted, or finds nothing.

use std::str::FromStr as _;

use gpui_kit::component::input::{Rope, RopeExt as _};
use ide_doc::DocId;
use ide_lsp::lsp_types as lsp;

use super::Editors;
use crate::windex;

impl Editors {
    /// Shares the workspace's index handle (once, at startup).
    pub fn set_index(&mut self, handle: windex::Handle) {
        self.index = handle;
    }

    /// The syntactic target of the name at byte `offset` of `doc`'s `text`, as a link whose
    /// URI carries [`windex::SYNTACTIC_FRAGMENT`]. Empty without an index or a match.
    pub fn syntactic_definition(
        &self,
        doc: DocId,
        text: &Rope,
        offset: usize,
    ) -> Vec<lsp::LocationLink> {
        let Some(p) = windex::current(&self.index) else {
            return Vec::new();
        };
        let Some(tab) = self.tabs.iter().find(|t| t.doc == doc) else {
            return Vec::new();
        };
        let offset = offset.min(text.len());
        let Some((token, range, call)) = windex::token_at(
            text.chars_at(offset).reversed(),
            text.chars_at(offset),
            offset,
        ) else {
            return Vec::new();
        };
        let line = text.offset_to_position(offset).line;
        let Some(t) = windex::resolve(&p, &tab.path, &token, line, call, || text.to_string())
        else {
            return Vec::new();
        };
        let mut uri = ide_lsp::uri::path_to_uri(&t.path);
        uri.push_str(windex::SYNTACTIC_FRAGMENT);
        let Ok(uri) = lsp::Uri::from_str(&uri) else {
            return Vec::new();
        };
        // Target positions are (line, UTF-8 byte column), as Expert's links (providers.rs);
        // the origin is in the editor's own units.
        let at = lsp::Position::new(t.line, t.col);
        vec![lsp::LocationLink {
            origin_selection_range: Some(lsp::Range::new(
                text.offset_to_position(range.start),
                text.offset_to_position(range.end),
            )),
            target_uri: uri,
            target_range: lsp::Range::new(at, at),
            target_selection_range: lsp::Range::new(at, at),
        }]
    }
}
