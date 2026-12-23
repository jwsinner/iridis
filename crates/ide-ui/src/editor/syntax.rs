//! Elixir highlighting, folding and syntax context for the editor, from the document's one
//! `ide_index::ParsedFile` (ADR 0150).
//!
//! gpui-kit's editor asks an [`InputHighlighter`] for style runs and fold candidates and tells
//! it about every edit. For Elixir tabs this module's [`ElixirHighlighter`] is installed in
//! place of gpui-component's tree-sitter highlighter, so an open `.ex` file is parsed once:
//! the same incremental tree drives highlighting (ide-index's range highlighter, ADR 0009),
//! folds, bracket matching, the auto-pairing context, breadcrumbs and the Application view.
//! ide-index's highlighter compiles no tree-sitter query (ADR 0330: `highlights.scm` as Rust
//! rules over the tree), so the first Elixir tab is highlighted in its first frame with no
//! startup preparation; this removed gpui-component's ~90 ms per-tab query compile (A-13
//! finding 1) and then ide-index's own ~95 ms one (P-05).
//!
//! The parse is shared with the tab ([`SharedParse`]). Large files open with a parse of
//! their first screen ([`DocParse::partial`]) while the whole file parses in the
//! background (`Editors::install_full_parse`), so the first frame is highlighted.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope, SyntaxContext, SyntaxContextProvider,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use ide_index::{Fold, HighlightKind, HighlightSpan, Highlighter, ParsedFile, TextContext};

/// Files up to this size are parsed whole before their tab opens (a few ms); larger ones
/// open with a parse of their first screen and parse the rest in the background.
pub const FULL_PARSE_MAX_BYTES: usize = 48 * 1024;
/// Lines parsed for the first screen of a large file (beyond the target line): a tall
/// window's worth (~100 lines at 2160 px) with a margin; the whole file follows in the
/// background within ~50 ms (10k lines). 400 lines cost ~1.6 ms more on the open's critical
/// path (P-08, ADR 0430).
const PREFIX_LINES: usize = 160;

/// The parse of one open Elixir document.
///
/// Invariant: `file.text()` equals the document's first `file.text().len()` bytes; it is the
/// whole document unless `partial` (then edits past the prefix are not applied to it, which
/// keeps the invariant: a prefix is unchanged by edits after it).
pub struct DocParse {
    /// The parse (whole document, or its first screen while `partial`).
    pub file: ParsedFile,
    /// A first-screen parse; the full parse is running in the background.
    pub partial: bool,
    /// Bumped by every edit the editor reports (a background full parse started at another
    /// count is stale and is redone).
    pub edits: u64,
    /// The parse was compared with the editor's text once (first highlighter update).
    verified: bool,
    /// The editor's next edit as its changed regions (set just before a formatter's or a
    /// project replace's edit, ADR 0361): see [`Split`].
    pub split: Option<Split>,
    /// Recent bulk edits as regions, and their inverses, so their undo and redo reparse
    /// by regions too (ADR 0432). Newest last.
    recent: Vec<Split>,
    /// A reparse to run off the UI thread, left by the last bulk edit (ADR 0431); the tab
    /// takes it after the edit (`Editors::on_edits`) and installs the result.
    pub job: Option<ide_index::Reparse>,
}

/// One editor edit described as the smaller regions it changes.
///
/// A formatter's result reaches the editor as one edit from the first changed byte to the
/// last (one undo step), and reparsing that span costs as much as parsing it from scratch:
/// ~40-50 ms on a 10k-line file even when five lines changed. When the edit with exactly
/// this `start`, `old_end` and `new_end` arrives, the parse instead applies `pieces` (byte
/// ranges of the text before the edit, ascending and disjoint, with their replacements)
/// and reparses once, reusing the tree between them: ~0.5 ms for five lines, ~7 ms for
/// 300 (C-07 measurement). Any other edit clears it.
pub struct Split {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub pieces: Vec<(Range<usize>, String)>,
}

impl Split {
    fn key(&self) -> (usize, usize, usize) {
        (self.start, self.old_end, self.new_end)
    }

    /// Bytes of replacement text held.
    fn bytes(&self) -> usize {
        self.pieces.iter().map(|(_, t)| t.len()).sum()
    }

    /// The edit that undoes this one, as regions: `old` is the text before it.
    fn inverse(&self, old: &str) -> Split {
        let mut shift = 0isize;
        let pieces = self
            .pieces
            .iter()
            .map(|(r, t)| {
                let at = r.start.saturating_add_signed(shift);
                shift += t.len() as isize - r.len() as isize;
                (at..at + t.len(), old[r.clone()].to_owned())
            })
            .collect();
        Split {
            start: self.start,
            old_end: self.new_end,
            new_end: self.old_end,
            pieces,
        }
    }

    /// Whether `after` (the editor's text after the edit) has this edit's replacement texts
    /// where it would put them (an undo and a redo of a same-length edit share a key).
    fn produced(&self, after: &Rope) -> bool {
        let mut shift = 0isize;
        self.pieces.iter().all(|(r, t)| {
            let at = r.start.saturating_add_signed(shift);
            shift += t.len() as isize - r.len() as isize;
            at + t.len() <= after.len()
                && after.is_char_boundary(at)
                && after.is_char_boundary(at + t.len())
                && after.slice(at..at + t.len()) == t.as_str()
        })
    }

    /// Whether the regions are sorted, disjoint and on character boundaries of `text`.
    fn fits(&self, text: &str) -> bool {
        self.pieces.windows(2).all(|w| w[0].0.end <= w[1].0.start)
            && self.pieces.iter().all(|(r, _)| {
                r.start <= r.end
                    && r.end <= text.len()
                    && text.is_char_boundary(r.start)
                    && text.is_char_boundary(r.end)
            })
    }
}

/// Recent bulk edits kept as regions (each with its inverse): about the undo steps a user
/// walks back through after a format or a replace.
const RECENT: usize = 8;
/// ... and at most this much replacement text among them.
const RECENT_BYTES: usize = 8 << 20;

/// An edit reparses off the UI thread (ADR 0431) when the file is larger than this ...
const DETACH_MIN_FILE: usize = FULL_PARSE_MAX_BYTES;
/// ... and it has more regions than this, or changes more bytes (old + new) than
/// [`DETACH_BYTES`]. Below both, the incremental reparse on the UI thread costs about a
/// keystroke's (~1-3 ms on a 10k-line file).
const DETACH_PIECES: usize = 16;
const DETACH_BYTES: usize = 16 * 1024;
/// Around the last highlighted range, the bytes a detached edit interpolates exactly.
const FOCUS_MARGIN: usize = 16 * 1024;

/// A tab's parse, shared between the tab, its highlighter and its syntax-context provider.
pub type SharedParse = Rc<RefCell<DocParse>>;

impl DocParse {
    /// Wraps a parse of the whole document (`partial = false`) or of its first screen.
    pub fn new(file: ParsedFile, partial: bool) -> SharedParse {
        Rc::new(RefCell::new(DocParse {
            file,
            partial,
            edits: 0,
            verified: false,
            split: None,
            recent: Vec::new(),
            job: None,
        }))
    }
}

/// Parses `text` for opening: whole if small, else the first screen (through `line` plus a
/// screen when the tab opens at a line). Runs on a background thread. Returns the parse and
/// whether it is partial.
pub fn parse_for_open(text: &str, line: Option<u32>) -> (ParsedFile, bool) {
    if text.len() <= FULL_PARSE_MAX_BYTES {
        return (ParsedFile::new(text), false);
    }
    let want = line.map_or(0, |l| l as usize) + PREFIX_LINES;
    let end = memchr_nth_newline(text.as_bytes(), want).unwrap_or(text.len());
    if end >= text.len() {
        return (ParsedFile::new(text), false);
    }
    (ParsedFile::new(&text[..end]), true)
}

/// Byte offset just after the `n`-th newline (1-based count), if there are that many.
fn memchr_nth_newline(bytes: &[u8], n: usize) -> Option<usize> {
    let mut seen = 0usize;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' {
            seen += 1;
            if seen == n {
                return Some(i + 1);
            }
        }
    }
    None
}

/// The highlighter factory for one Elixir tab.
pub fn factory(parse: SharedParse) -> InputHighlighterFactory {
    Rc::new(move |_language: &str| {
        Some(Box::new(ElixirHighlighter::new(parse.clone())) as Box<dyn InputHighlighter>)
    })
}

/// The highlighter factory for another view of an Elixir tab (B-08; ADR 0771): it reads
/// the owner's parse and never edits it (the owner's highlighter applies every edit once;
/// the view receives the same edits right after).
pub fn follower_factory(parse: SharedParse) -> InputHighlighterFactory {
    Rc::new(move |_language: &str| {
        let mut h = ElixirHighlighter::new(parse.clone());
        h.follower = true;
        Some(Box::new(h) as Box<dyn InputHighlighter>)
    })
}

/// Highlight-theme names for ide-index's kinds: the capture names gpui-component's own
/// tree-sitter highlighter resolves for the same `highlights.scm` captures, so colors match
/// the theme exactly (modules use `type`, which highlights.scm's `@module` does not have).
fn theme_name(kind: HighlightKind) -> &'static str {
    match kind {
        HighlightKind::Plain => "",
        HighlightKind::Keyword => "keyword",
        HighlightKind::Function => "function",
        HighlightKind::Module => "type",
        HighlightKind::Atom => "string.special.symbol",
        HighlightKind::String => "string",
        HighlightKind::StringEscape => "string.escape",
        HighlightKind::Sigil => "string.special",
        HighlightKind::Regex => "string.regex",
        HighlightKind::Comment => "comment",
        HighlightKind::DocComment => "comment.doc",
        HighlightKind::Number => "number",
        HighlightKind::Constant => "constant",
        HighlightKind::Operator => "operator",
        HighlightKind::Variable => "variable",
        HighlightKind::UnusedVariable => "comment",
        HighlightKind::Attribute => "attribute",
        HighlightKind::Property => "property",
        HighlightKind::Punctuation => "punctuation.bracket",
        HighlightKind::Interpolation => "punctuation.special",
        HighlightKind::Tag => "tag",
    }
}

/// Styles of the last `styles` call, reused while the parse and range are unchanged (the
/// editor asks again every frame, e.g. for the cursor blink).
struct StyleCache {
    key: (u64, u64, Range<usize>, usize),
    runs: Vec<(Range<usize>, HighlightStyle)>,
}

/// [`InputHighlighter`] over a [`SharedParse`].
pub struct ElixirHighlighter {
    parse: SharedParse,
    highlighter: RefCell<Highlighter>,
    spans: RefCell<Vec<HighlightSpan>>,
    cache: RefCell<Option<StyleCache>>,
    folds: RefCell<Vec<Fold>>,
    scratch: String,
    /// Another view's: reads the parse, leaves edits to the owner's highlighter.
    follower: bool,
}

impl ElixirHighlighter {
    fn new(parse: SharedParse) -> Self {
        Self {
            parse,
            // No query compile (ADR 0330): buffers and a HEEx parser.
            highlighter: RefCell::new(Highlighter::new()),
            spans: RefCell::new(Vec::new()),
            cache: RefCell::new(None),
            folds: RefCell::new(Vec::new()),
            scratch: String::new(),
            follower: false,
        }
    }

    fn apply(&mut self, edit: InputEdit, text: &Rope) {
        let mut p = self.parse.borrow_mut();
        let split = p.split.take();
        let (start, old_end, new_end) = (edit.start_byte, edit.old_end_byte, edit.new_end_byte);
        if !p.verified {
            if verify(&mut p, text) {
                p.edits += 1;
            }
            return;
        }
        if start == old_end && start == new_end {
            return;
        }
        p.edits += 1;
        let len = p.file.text().len();
        if p.partial {
            if start >= len {
                // Past the parsed prefix: the prefix is unchanged.
                return;
            }
            if old_end > len {
                // The edit reaches past the prefix: keep only what is certainly unchanged.
                let keep = start;
                let head: String = p.file.text()[..floor_boundary(p.file.text(), keep)].into();
                p.file.set_text(&head);
                return;
            }
        } else {
            let expected_old = text.len() + (old_end - start);
            if expected_old < new_end || len != expected_old - (new_end - start) {
                log::warn!(
                    "highlighter: parse out of step (parse {len} bytes, edit {start}..{old_end} -> ..{new_end}, text {}); resyncing",
                    text.len()
                );
                resync(&mut p, text);
                return;
            }
        }
        if !p.file.text().is_char_boundary(start) || !p.file.text().is_char_boundary(old_end) {
            resync(&mut p, text);
            return;
        }
        // The edit as regions: the hint set for it, or a recent bulk edit it undoes or
        // redoes (ADR 0432).
        let key = (start, old_end, new_end);
        let hinted = split.filter(|s| s.key() == key);
        let regions = hinted.or_else(|| {
            let i = p
                .recent
                .iter()
                .rposition(|s| s.key() == key && s.produced(text))?;
            Some(p.recent.remove(i))
        });
        if let Some(split) = regions.filter(|s| !p.partial && s.fits(p.file.text())) {
            let edits: Vec<ide_index::TextEdit<'_>> = split
                .pieces
                .iter()
                .map(|(r, t)| ide_index::TextEdit {
                    start: r.start,
                    old_end: r.end,
                    new_text: t,
                })
                .collect();
            let changed: usize = split.pieces.iter().map(|(r, t)| r.len() + t.len()).sum();
            let inverse = split.inverse(p.file.text());
            if p.file.text().len() > DETACH_MIN_FILE
                && (edits.len() > DETACH_PIECES || changed > DETACH_BYTES)
            {
                // Exact interpolation where the editor last asked for highlights (the
                // visible lines), coarse elsewhere until the reparse lands.
                let focus = self.cache.borrow().as_ref().map(|c| {
                    let r = &c.key.2;
                    r.start.saturating_sub(FOCUS_MARGIN)..r.end.saturating_add(FOCUS_MARGIN)
                });
                p.job = Some(p.file.edit_disjoint_detached(&edits, focus));
            } else {
                p.file.edit_disjoint_deferred(&edits);
            }
            drop(edits);
            // The regions came from the formatter's plan or our own record, not the
            // editor: check (~30 µs on a 10k-line file) that they produced its text.
            if p.file.text().len() != text.len() || *text != p.file.text() {
                log::warn!("highlighter: split edit out of step with the editor; resyncing");
                resync_detached(&mut p, text);
                return;
            }
            // Keep both directions for undo and redo (a recent edit is put back).
            remember(&mut p.recent, split);
            remember(&mut p.recent, inverse);
            return;
        }
        if !p.partial
            && p.file.text().len() > DETACH_MIN_FILE
            && (old_end - start) + (new_end - start) > DETACH_BYTES
        {
            // One large span (a paste, a replace without regions): reparse off the thread.
            self.scratch.clear();
            for chunk in text.slice(start..new_end).chunks() {
                self.scratch.push_str(chunk);
            }
            p.job = Some(p.file.edit_disjoint_detached(
                &[ide_index::TextEdit {
                    start,
                    old_end,
                    new_text: &self.scratch,
                }],
                None,
            ));
            return;
        }
        self.scratch.clear();
        for chunk in text.slice(start..new_end).chunks() {
            self.scratch.push_str(chunk);
        }
        p.file.edit_deferred(start, old_end, &self.scratch);
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// First update of a highlighter (a new tab, or the editor rebuilt it after `set_value`):
/// make sure the parse is the editor's text (a whole parse) or its start (a first-screen
/// parse, whose background full parse is under way), else reparse.
fn verify(p: &mut DocParse, text: &Rope) -> bool {
    p.verified = true;
    let ok = if p.partial {
        prefix_matches(text, p.file.text())
    } else {
        p.file.text().len() == text.len() && *text == p.file.text()
    };
    if !ok {
        log::warn!("highlighter: parse differs from the editor's text; reparsing");
        resync(p, text);
    }
    !ok
}

/// Whether `prefix` is the start of `text`.
fn prefix_matches(text: &Rope, prefix: &str) -> bool {
    prefix.len() <= text.len() && text.slice(..prefix.len()) == prefix
}

/// Keeps `split` among the recent bulk edits, dropping the oldest past [`RECENT`] edits or
/// [`RECENT_BYTES`] of text.
fn remember(recent: &mut Vec<Split>, split: Split) {
    recent.retain(|s| s.key() != split.key() || s.pieces != split.pieces);
    recent.push(split);
    while recent.len() > RECENT
        || (recent.len() > 1 && recent.iter().map(Split::bytes).sum::<usize>() > RECENT_BYTES)
    {
        recent.remove(0);
    }
}

/// [`resync`] for an edit path: a large text is reparsed off the UI thread (the tab runs
/// `p.job`), a small one here.
fn resync_detached(p: &mut DocParse, text: &Rope) {
    if text.len() <= DETACH_MIN_FILE {
        resync(p, text);
        return;
    }
    let mut s = String::with_capacity(text.len());
    for chunk in text.chunks() {
        s.push_str(chunk);
    }
    let len = p.file.text().len();
    p.job = Some(p.file.edit_disjoint_detached(
        &[ide_index::TextEdit {
            start: 0,
            old_end: len,
            new_text: &s,
        }],
        None,
    ));
    p.partial = false;
}

/// Replaces the parse with the editor's whole text (a full parse on this thread: only after
/// a bug or for a file reloaded under the view).
fn resync(p: &mut DocParse, text: &Rope) {
    let mut s = String::with_capacity(text.len());
    for chunk in text.chunks() {
        s.push_str(chunk);
    }
    p.file.set_text(&s);
    p.partial = false;
}

impl InputHighlighter for ElixirHighlighter {
    fn language(&self) -> SharedString {
        SharedString::new_static("elixir")
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        if self.follower {
            return;
        }
        match edit {
            Some(e) => {
                let t0 = crate::perf_edit::active().then(std::time::Instant::now);
                self.apply(e, text);
                if let Some(t0) = t0 {
                    crate::perf_edit::part(crate::perf_edit::Part::Highlight, t0.elapsed());
                }
            }
            // A full refresh (first layout, or after `set_value`).
            None => {
                let mut p = self.parse.borrow_mut();
                p.split = None;
                if verify(&mut p, text) {
                    // A background full parse of the old text is stale.
                    p.edits += 1;
                }
            }
        }
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        // Multi-cursor typing: each edit against the text after the previous one. Reparsing
        // per edit is cheap (incremental, deferred extraction); a batch is a handful.
        for (edit, after) in edits {
            self.update(Some(*edit), after, folding, window, cx);
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let p = self.parse.borrow();
        let resolver_key = resolver as *const dyn HighlightStyleResolver as *const () as usize;
        let key = (p.file.id(), p.file.version(), range.clone(), resolver_key);
        if let Some(c) = self.cache.borrow().as_ref()
            && c.key == key
        {
            return c.runs.clone();
        }
        let mut spans = self.spans.borrow_mut();
        let covered = range.start.min(p.file.text().len())..range.end.min(p.file.text().len());
        self.highlighter
            .borrow_mut()
            .highlight(&p.file, covered, &mut spans);
        let mut runs = Vec::with_capacity(spans.len() * 2 + 1);
        let mut at = range.start;
        // Resolve each kind once per call.
        let mut resolved: [Option<Option<HighlightStyle>>; HighlightKind::ALL.len()] =
            [None; HighlightKind::ALL.len()];
        for s in spans.iter() {
            let (s0, s1) = (s.start as usize, s.end as usize);
            if s0 > at {
                runs.push((at..s0, HighlightStyle::default()));
            }
            let style = *resolved[s.kind as usize].get_or_insert_with(|| {
                let name = theme_name(s.kind);
                if name.is_empty() {
                    None
                } else {
                    resolver.style(name)
                }
            });
            runs.push((s0.max(at)..s1, style.unwrap_or_default()));
            at = s1;
        }
        if at < range.end {
            runs.push((at..range.end, HighlightStyle::default()));
        }
        *self.cache.borrow_mut() = Some(StyleCache {
            key,
            runs: runs.clone(),
        });
        runs
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        self.folds_in(0..=u32::MAX)
    }

    fn fold_ranges_for_edit(&self, range: Range<usize>, _text: &Rope) -> Vec<FoldRange> {
        let p = self.parse.borrow();
        let len = p.file.text().len();
        let a = p.file.pos(range.start.min(len)).line;
        let b = p.file.pos(range.end.min(len)).line;
        drop(p);
        self.folds_in(a..=b)
    }
}

impl ElixirHighlighter {
    fn folds_in(&self, lines: std::ops::RangeInclusive<u32>) -> Vec<FoldRange> {
        let p = self.parse.borrow();
        let mut folds = self.folds.borrow_mut();
        p.file.folds_into(lines, &mut folds);
        folds
            .iter()
            .map(|f| FoldRange::new(f.start_line as usize, f.end_line as usize))
            .collect()
    }
}

/// All fold candidates of a parse (to refresh the editor once a background parse lands).
pub fn fold_candidates(parse: &DocParse) -> Vec<FoldRange> {
    let mut folds = Vec::new();
    parse.file.folds_into(0..=u32::MAX, &mut folds);
    fold_ranges(&folds)
}

/// ide-index's folds as the editor's (any thread).
pub fn fold_ranges(folds: &[Fold]) -> Vec<FoldRange> {
    folds
        .iter()
        .map(|f| FoldRange::new(f.start_line as usize, f.end_line as usize))
        .collect()
}

thread_local! {
    /// The focused Elixir tab's parse, for [`ElixirContext`] (gpui-kit creates the syntax
    /// context provider per language, not per editor; only the focused editor is typed in).
    static FOCUSED: RefCell<Option<SharedParse>> = const { RefCell::new(None) };
    static CONTEXT_MISSES: Cell<u32> = const { Cell::new(0) };
}

/// Makes `parse` the one [`ElixirContext`] answers from (the focused tab's), or none.
pub fn set_focused(parse: Option<SharedParse>) {
    FOCUSED.with(|f| *f.borrow_mut() = parse);
}

/// Auto-pairing context (string/comment/code) for Elixir editors from the focused tab's
/// parse: no extra parse per keystroke (gpui-component's provider reparses the whole
/// file, up to 5 ms, whenever the text changed). Answers `Code` when the parse is not the
/// editor's text (it then lags by nothing but a bug, or covers only a prefix).
pub struct ElixirContext;

impl SyntaxContextProvider for ElixirContext {
    fn context_at(&self, text: &Rope, offset: usize) -> SyntaxContext {
        FOCUSED.with(|f| {
            let f = f.borrow();
            let Some(parse) = f.as_ref() else {
                return SyntaxContext::Code;
            };
            let p = parse.borrow();
            if p.file.text().len() != text.len() && !(p.partial && offset < p.file.text().len()) {
                CONTEXT_MISSES.with(|m| m.set(m.get() + 1));
                return SyntaxContext::Code;
            }
            match p.file.context_at(offset) {
                TextContext::Code => SyntaxContext::Code,
                TextContext::String => SyntaxContext::String,
                TextContext::Comment => SyntaxContext::Comment,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::Point;

    fn edit(start: usize, old_end: usize, new_end: usize) -> InputEdit {
        let p = Point::new(0, 0);
        InputEdit {
            start_byte: start,
            old_end_byte: old_end,
            new_end_byte: new_end,
            start_position: p,
            old_end_position: p,
            new_end_position: p,
        }
    }

    /// Applies `replace(range, with)` to `rope` and reports it to `h` like the editor does.
    fn type_into(h: &mut ElixirHighlighter, rope: &mut Rope, range: Range<usize>, with: &str) {
        rope.remove(range.clone());
        rope.insert(range.start, with);
        h.apply(edit(range.start, range.end, range.start + with.len()), rope);
    }

    #[test]
    fn edits_keep_the_parse_in_step() {
        let src = "defmodule A do\n  def f(x), do: x\nend\n";
        let parse = DocParse::new(ParsedFile::new(src), false);
        let mut h = ElixirHighlighter::new(parse.clone());
        let mut rope = Rope::from(src);
        h.apply(edit(0, 0, 0), &rope); // first update: verification
        type_into(&mut h, &mut rope, 33..33, "\n  def g(y), do: y");
        type_into(&mut h, &mut rope, 10..11, "B");
        type_into(&mut h, &mut rope, 0..0, "# é\n");
        let p = parse.borrow();
        assert_eq!(rope, p.file.text());
        assert_eq!(p.edits, 3);
        assert!(!p.partial);
    }

    #[test]
    fn a_parse_out_of_step_resyncs() {
        let parse = DocParse::new(ParsedFile::new("defmodule A do\nend\n"), false);
        let mut h = ElixirHighlighter::new(parse.clone());
        // The editor's text differs from the parse on the first update (a reload).
        let rope = Rope::from("defmodule Other do\nend\n");
        h.apply(edit(0, 0, 0), &rope);
        assert_eq!(rope, parse.borrow().file.text());
        // An edit whose lengths don't add up.
        let mut rope2 = rope.clone();
        rope2.insert(0, "xyz");
        h.apply(edit(0, 0, 1), &rope2);
        assert_eq!(rope2, parse.borrow().file.text());
    }

    #[test]
    fn a_partial_parse_keeps_its_prefix() {
        let big: String = (0..2000)
            .map(|i| format!("defmodule M{i} do\n  def f, do: {i}\nend\n"))
            .collect();
        let (file, partial) = parse_for_open(&big, None);
        assert!(partial);
        let prefix_len = file.text().len();
        assert_eq!(&big[..prefix_len], file.text());
        let parse = DocParse::new(file, true);
        let mut h = ElixirHighlighter::new(parse.clone());
        let mut rope = Rope::from(big.as_str());
        h.apply(edit(0, 0, 0), &rope);
        assert!(
            parse.borrow().partial,
            "verification keeps a matching prefix"
        );
        // Past the prefix: unchanged.
        let at = big.len() - 4;
        type_into(&mut h, &mut rope, at..at, "x");
        assert_eq!(parse.borrow().file.text().len(), prefix_len);
        // Inside the prefix: applied.
        type_into(&mut h, &mut rope, 10..11, "N");
        {
            let p = parse.borrow();
            assert_eq!(p.file.text(), rope.slice(..prefix_len).to_string());
        }
        // Across the prefix end: truncated to what is unchanged.
        type_into(&mut h, &mut rope, prefix_len - 5..prefix_len + 5, "");
        let p = parse.borrow();
        assert_eq!(p.file.text().len(), prefix_len - 5);
        assert_eq!(p.file.text(), rope.slice(..prefix_len - 5).to_string());
    }
}
